# 34 - Recorder + sample store

Specifies the recorder (record slots, trigger window, roll, deep memory, run / hold / stop) and the sample store (16
BRAM32K with time-multiplexed reader ports).

- **Code:** `fpga/hds307s/recorder.py`, `fpga/hds307s/store.py`.
- **Verification:** `fpga/verify/recorder/verify.sh` (recorder + store).
- **Stock behaviour it is modelled on:** ../docs/14 "Sample memory", "Trigger and read-out window" (stop = trigger +
  0x17 + 29, self re-arm into the other half), ../docs/10 (registers 0x03, 0x10, 0x15-0x1A, 0x26, 0x2D, 0x3E/0x3F,
  read-out sequences); recovered `../fpga/rtl/human/cap_ctl_glue_h.v` only for the RTL-IF row (0x2D pending flag).
- MCU registers: docs/46 §4 window 0x10-0x1F; register numbers below are stock word addresses (docs/31).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| run / hold | 0x03 bit 1 = run (3 run, 1 hold); hold abandons the FILLING record and starts none; while 0x2D = 1 the stop rules alone govern the FILLING record (the firmware writes 0x2D = 1, then hold) | 0x03 | stock firmware (../docs/10) |
| record start | a record starts on arm (0x10), on run 0 -> 1 and on the stop release (0x2D 1 -> 0); these are also the only moments the acquisition settings change (APPLY, docs/46 §0). Arm always restarts the record, also a filling roll record; in hold it starts nothing. Arm also releases the host claim. A deep / FFT mode change restarts too | 0x10, 0x03, 0x2D | stock firmware (../docs/10) for arm; the hold and roll rules are OWN |
| pre-trigger | arm only with >= {0x16,0x15} + 16 + ARM_MARGIN elements in the ring, or the ring full (HYPOTHESIS: + 16) | 0x15/0x16 | RTL-IF |
| record end | last element = trigger idx + {0x18,0x17}[15:0] + 7 (POST_ADD; 0x18 != 0 saturates to 0xFFFF + 7; ../docs/14 "+ 29" counts at the BRAM write) | 0x17/0x18 | stock simulation |
| sample counting | SINGLE (0x14 bit 1) or PEAK (0x2B = 1): 0x15-0x18 count samples per channel, an element holds 2 -> pre/post elements = value / 2 (packed SINGLE at a divider too: 2 consecutive samples per element, docs/32) (in PEAK the firmware writes the plain-mode values; the screen equals stock) | 0x14, 0x2B | stock simulation |
| scan / roll | 0x26 = 1: never armed, never DONE (the host read-out takes the FILLING record, docs/35); 0x3E = 0 (stock, both timebases, also a full roll; 1 only on a 0x2D stop request); no 0x3F scan group count (stock: one count per 0x1E elements, clamp 500; no interface v3 row: the MCU reads the roll record's length as take_len 0x5A, docs/46) | 0x26, R 0x3E | stock simulation + unit |
| deep memory | 0x1A >= 16384 (PEAK >= 8192), or 0x1A = 0 in SINGLE / PEAK (= 65536 samples, the whole store), = one record over the whole store (slot 0, 32K/ch dual, 64K single), latched at the record start; the switch happens only with every slot unclaimed. The PEAK threshold is 8192 samples (deep_next: depth[13] with peak): the shadow depth S8K (8192) goes deep in PEAK, harmless (4096 pairs fit either ring); the MCU's PEAK depths are K4..K32 (64K capped to 32K with Peak, PEAK-FABLE D8/D9) | 0x1A | OWN (../docs/14 'Deep-memory image') |
| v3 status / events | `done_any` (registered) = a DONE slot exists (docs/46 status [1]); `record_done` = one clock per finished record (= the `done` broadcast, event [0]); facade inputs (top.py, full image) | v3 0x0E [1], 0x0F [0] | OWN |
| window | the read-out window (trigger + 0x17 + 7 - 0x1A + 0x1C, depth 0x1A back from the last element mod depth) is the read-out's (docs/35), from `trig_elem` / `start_elem` / `length` | 0x1A | stock simulation |
| segments | 0x1B = n >= 1 (own row, v3 only; not in roll, not for a deep record): a record start fills 2^n segments in order, then holds (status [0] stopped = 1); 0x1C = finished segments (0..16), kept by a stop; segment geometry, table and timestamp: §2 "Segments" | v3 0x1B, 0x1C (docs/46), host 0x53-0x56 (docs/35) | OWN (S4-6) |

## 2. New inside
- Delay line: the rec stream passes a 32-element LUT-RAM line (docs/31 §2) before the store, so `trig.event`
  (LATENCY <= 32) always precedes its element. After every record start the first SKIP = 35 delayed elements are
  dropped (they may hold old settings: line + the element in flight in the front end + the registered idx-match stage).
- Ring: a record starts at byte 0 of its slot and writes elements as a ring (DUAL/SINGLE 2 bytes, PEAK 4); the trigger
  element is found by **equality** of the delayed `idx` with the event's `idx` (sticky), the end by equality with
  `idx + post`. At the end: `length` = elements in the ring (capacity if wrapped), `start_elem` = oldest, `trig_elem`;
  DONE, `record_no` + 1, `done` broadcast; GRACE = 8 clocks before the next start so a reader can take it.
  `trig_lane` (NEXT-IMAGE D3b, `recorder.py`): with `trig_elem` the recorder latches the trigger's pair sample (`TriggerPort.lane`, SINGLE: 0 or 1)
  at the event; 0 through IDLE and for a record without a trigger (forced). `RecordInfo.trig_lane` carries it to the read-out, whose SINGLE
  window start takes it as a carry-in (docs/35 'window'); no register shows it, map_rev 11.
- Parameters: `Recorder(slots)`, slots = power of two <= `iface.SLOTS_MAX` (default 2; SlotPort.slot = SLOT_BITS
  wide); `iface.READERS` names the reader ports (`slot_<n>` here, `rd_<n>` on the store; a new reader, e.g. a decoder,
  = one more name). **Deep mode = slots 1**: one record over the whole 64K store (DUAL/SINGLE 32K elements, PEAK 16K);
  a claimed slot is never started into, so a held record stops acquisition until its release (docs/31 §3).
- Slots (docs/31 §3): order by age = records finished since the slot's record (`next_no - record_no`, registered the
  clock after FINISH, i.e. with `done`). Start into the lowest FREE unclaimed slot, else the oldest unclaimed DONE (so
  the newest only if nothing else is startable); a slot a take aims at in the same clock is not startable. Takes answer
  the youngest DONE slot, never one that restarted FILLING. The age compare is a linear fold of 17-bit carry compares
  (S - 1 deep): fine for S <= 4, a larger S needs a pipelined order. Takes: NEWEST_DONE, NEWER_THAN (host: newest
  DONE != its last released record_no; a take also counts as a release), FILLING (live `write_pos`), DONE_ELSE_FILLING
  (newest DONE, else FILLING + live info: host read in hold before the first done; stock reads the live record). The
  host claim also drops on arm and run/hold writes. Claims are per-reader bits; the recorder never writes them.
- Store: 16 BRAM32K (4 rows x 4 columns of 4096 x 8, docs/31 §4 layout); write port registered twice (port, then per
  column enable / address / byte); reads time-multiplexed by a turn counter (reader n accepted when turn = n, >= 1
  word per 2 clocks with the 2 readers of `iface.READERS`); T1 read address registered, T2 the RAM's read latch, T3
  the RAM's own output register (BRAM32K OUTREG, REGMODE_B: no fabric register between a RAM and the row mux;
  `eg4.bram32k_x8_outreg`), T4 the row mux registered -> **STORE_READ_LAT = 4**.
- Stop request 0x2D `stop_req` / 0x3E `stop_ack`: the RUN/STOP key writes 0x2D = 1 (stop request) and 0x2D = 0
  (release, the firmware restarts); the firmware reads 0x3E every frame as the stopped flag. Stopped: no record starts,
  an untriggered NORMAL/SINGLE record is abandoned, a triggered one and an AUTO one finish (the last record stays
  readable, also with hold written after the request, so one-slot modes keep a record); scan: the FILLING record takes
  no more elements (roll trace frozen); a deep record (one store, docs/46 0x1A) in flight ends at the request as DONE
  as far as written (take_short 0x5C = elements missing to its nominal end; none written: no record), 0x3E <= 16 clocks
  later (STOP-DEEP D1, map_rev 5). 0x3E = request & halted (idle or frozen scan), 0 whenever 0x2D = 0; the
  release restarts like a run edge. Testbench rows H a-e.
- SINGLE sweep hold (stock: in SINGLE the firmware keeps 0x03 = 3 and writes no 0x2D; stock reads 0x3E = 1 once the
  triggered record is done): 0x31 W[13:12] = 2 (1 = NORMAL, 0 = AUTO). A record finished in that mode holds as a stop
  (no start, 0x3E = 1, record readable); arm, a 0x2D release or another sweep mode end it. Testbench rows S1-S5.

- Segments (S4-6 D1/D2, `recorder.py`; slots build only, a deep build has none): `seg_log2` n = v3 0x1B (> 4 = 4; read
  at the record start like every setting; 0 in roll and for a deep record) turns a record start into a **sequence**
  of 2^n records of 65536 >> n store bytes each: segment k = byte base k x (65536 >> n) (n = 1: 2 x 32 KB, n = 4: 16 x
  4 KB), each filled as a normal triggered ring record (same SKIP, pre-fill / arm, trigger and post rules; a segment
  whose pre + post exceeds its ring wraps and keeps the ring, as a slot record). The sequence lives in slot 0 (slot 1
  stays FREE, as in deep mode) and starts only with every slot unclaimed (`mode_ok`, the slot / deep rule), so
  nothing a reader holds is overwritten. Between segments the next one starts without the start rule: there is no
  age logic and no per-segment state or claim flip-flop. After the last segment slot 0 is DONE and `single_hold`
  holds (status [0] stopped = 1, as a SINGLE sweep; arm, a 0x2D release or run 0 -> 1 start the next sequence).
  `seg_count` (0x1C, 5 bits) = finished segments: 0 at every record start, +1 at each segment's FINISH.
  A stop request (0x14) abandons the segment in flight (triggered or not; no cut record, unlike deep), ends the
  sequence, sets `single_hold` and **keeps `seg_count`**, so the finished segments stay readable; run 0 without a
  stop request ends it without the hold. n = 0 is today's slot / deep behaviour (every existing row unchanged).
- Segment table: one 16-deep LUT RAM (`eg4.lut_ram` `seg_table`; no BRAM9K, no MCU RAM) of 92 bits per segment (91 before NEXT-IMAGE D3b),
  written at the segment's FINISH at index `seg_count`:

  | bits | field |
  |---|---|
  | [15:0] | `trig_elem` (segment relative element index of the trigger) |
  | [31:16] | `start_elem` (oldest element, 0 unless the ring wrapped) |
  | [48:32] | `length` (elements in the ring, the capacity if wrapped) |
  | [50:49] | `fmt` (DUAL / SINGLE / PEAK of the record) |
  | [90:51] | 40-bit trigger timestamp |
  | [91] | `trig_lane` (the trigger's pair sample, NEXT-IMAGE D3b; `SEG_W` = 2 x ELEM_BITS + (ELEM_BITS + 1) + 2 + 40 + 1) |

  One read port at `seg_sel` (0x53, registered); the answer is registered as the host hold take's record info
  (`sel_info`, incl. `trig_lane`; `none` while `seg_sel` >= `seg_count`, docs/35) and as `seg_time` (0x54-0x56). Takes by kind: a hold
  take (DONE_ELSE_FILLING) = segment `seg_sel`, no live fallback; NEWEST_DONE / NEWER_THAN (run, xy) = the newest
  finished segment (`seg_count` - 1; none while `seg_count` = 0); FILLING = the segment in flight. Positions in the
  answer are segment relative; the readers derive ring size and byte base from n and the segment index
  (`iface.record_words`).
- Timestamp: an own 40-bit core-clock counter (125 MHz, 8 ns per tick), built as 20 + 20 bits with the low half's
  carry registered (`ts_c`; no 40-bit carry chain). It is held at 0 from the sequence start until segment 0's trigger
  event, then runs freely, and is **latched at each segment's trigger** (`trig_rise`, the clock after the trigger
  event was got), not at FINISH. So ts[0] = 0 and ts[k] = core clocks from trigger 0 to trigger k, exactly, in 8 ns
  steps (the effective resolution is one element period). The table entry is written at the FINISH, >= 32 elements
  after the trigger (`ts_hi_fix` completes the registered carry in time). 2^40 ticks = 2 h 26 min, then it wraps.
  The MCU reads one value per `seg_sel` (docs/46 0x54-0x56) and keeps no reference copy.
- Re-arm time: a segment's trigger can be armed only after the new segment has dropped SKIP = 35 elements and
  buffered its pre-trigger part, so the dead time from a segment's last element to the earliest next trigger is
  about (`pre_len` + `PRE_ADD` 16 + `ARM_MARGIN` 8 + SKIP 35) elements + GRACE 8 + 2 clocks (WAIT, IDLE -> FILL), and
  the minimum trigger-to-trigger gap is that plus `post_len` + 7 (POST_ADD) elements. The dead time is roughly half a
  record at a centred trigger; a smaller pre-trigger share (h_pos later) shortens it. A trigger inside the dead
  time is missed (nothing is armed), not queued.
- History mode (run forever, keep the last N segments, round-robin overwrite) is **not built**: skipping claimed
  segments breaks "index = age" and needs the age order that §2 "Slots" says does not scale past 4 slots.

## 3. Not kept
- Stock ping-pong halves of 8K with self re-arm after 13.2 us: replaced by the slot table (re-arm after GRACE).
- Stock wrap of the read pointer mod 8192 (0x1A > depth): a read-out concern (docs/35), not stored state.
- Clock-beat stop counter (stock counts samples after the trigger): replaced by idx equality.
- Stock restart command 0x11 and the acq_done flag 0x4A: no firmware user, not built.

## 4. Verification: `fpga/verify/recorder/verify.sh`
Testbench on the emitted recorder + store (front end with random gaps, trigger model with 4-clock idx lag, the
readers): DUAL records checked element by element through the read port (read latency counted), host claim held over
3 records (contents intact, other slot used), NEWER_THAN, FILLING take, PEAK with pre beyond the ring (len 8192),
hold, scan (0x3E, store writes), stop (writes frozen, release = a new record) and SINGLE-hold rows, V rows (done_any 0 from power-up until the first done, 1 one
clock after it, after the G start 0 where it empties the DONE slots (one-slot geometry), else 1; record_done = one clock
per record); the same testbench again on the deep-mode emit (`slots=1`,
testbench parameter SLOTS = 1: a held slot blocks new records); rows Z (S4-6 D5, slots emit): n = 1..4 in DUAL,
SINGLE and PEAK, every segment element by element at its byte base, timestamp deltas = the testbench's trigger spacing in
clocks, run / xy takes = the newest segment, `seg_sel` >= `seg_count` = none, a stop at segment 3 keeps `seg_count` 3,
no start with a claimed slot. Damage: post + 28 -> must FAIL; segment damages: base off by one slot, timestamp taken at
FINISH instead of at the trigger. Quick synthesis
estimate: recorder LUT ~400 FF ~350, store LUT ~120 FF ~200, BRAM32K 16.
