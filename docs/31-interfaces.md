# 31 - Shared interfaces of the FPGA

The interfaces every FPGA block uses: sample streams, the trigger hand-over, record slots, the sample store ports, the
resampler, settings / commands / write streams from the facade, the read path, the resource budget and register
ownership. Mechanisms A-D are introduced in docs/30-amaranth-fpga §1.

- **Code:** `fpga/hds307s/iface.py` (each interface is a `lib.wiring.Signature`, records are `lib.data.StructLayout`;
  constants `ARM_MARGIN`, `TRIG_LATENCY_MAX`, `STORE_READ_LAT`, `READERS`, `SLOTS_MAX`), wired in
  `fpga/hds307s/top.py`.
- **Verification:** through the block testbenches that use the interfaces (`fpga/verify/<blk>/`) and the chip testbench
  (`fpga/verify/chip/verify.sh`, which also checks the §8 budget).
- **Register numbers in this document** (and in the block documents docs/32 .. docs/45) are mostly stock register
  addresses, kept as behaviour references. The registers the MCU writes and reads are those of docs/46
  (`fpga/hds307s/regmap_v3.py`, the one register table): one facade register per settings row at its own address.

Clock domains: `core` (125 MHz capture clock), `dac` (125 MHz DAC clock), `lcd` (6.49 MHz); the clock tree is in docs/43 §2. A one-clock
block uses `m.d.sync` (the top renames it); a two-clock block names its second domain by these names.

## 1. Sample streams (mechanism A) - front end -> trigger, recorder, streaming stats (`core`)
Positions are **element indices**, not clock beats: `idx` (17 bit) = running number of the `rec` stream element, +1 per
valid `rec` element, wraps mod 2^17. One element = what the recorder stores per write:
| `fmt` | element lanes | bytes |
|---|---|---|
| DUAL (0) | lane0 = CH1, lane1 = CH2 | 2 |
| SINGLE (1) | lane0, lane1 = CH1 samples n, n+1 (250 MSa/s) | 2 |
| PEAK (2) | lane0..3 = CH1 min, CH1 max, CH2 min, CH2 max of the decimation interval | 4 |
- `rec` stream: `valid`, `idx`, `lane` 4 x 8, `fmt` 2. Decimation (`sample_div`, `acq_mode`) = `valid` low.
- `raw` stream: valid every clock, no decimation (trigger, streaming stats): `idx` = index of the `rec` element that
  covers this raw beat (the one being formed: the trigger point = the first recorded element whose last raw beat >= the
  crossing beat), `lane` 2 x 8 (DUAL: CH1, CH2; SINGLE: CH1 n, n+1), `single` 1. HYPOTHESIS: stock rounds the same way
  at a sample divider > 1 (system-level scenario).
- Compare rule: `idx` is only compared within one record (window < 2^16 elements, one slot <= 32K elements) and by
  **equality** or sticky flags: a "reached" flag is set when `idx == target` (idx steps by 0 or 1 per clock, so equality
  is never skipped; asserted in every testbench) and stays set. No ordering compare on `idx`, hence no 17 s limit in
  normal mode.
- Any stage may add registers on both streams; only equal `idx` values are related.
- HYPOTHESIS: PEAK with SINGLE (CH1 halves min/max) - decided in the front-end doc from the stock simulation + firmware use.

## 2. Trigger (mechanism A) - trigger <-> recorder (`core`)
- recorder -> trigger: `arm` (level). The recorder raises it only when the ring holds >= `pre` + `ARM_MARGIN` (8)
  elements of the current record, so any reported `idx` has `pre` elements before it: an event right after the arm names
  a beat at most `LATENCY` clocks old (assert `LATENCY <= ARM_MARGIN` in `Trigger.__init__`).
- trigger -> recorder: `event` (1-clock pulse), `idx` (17), `lane` (1: which SINGLE sample crossed; 0 for a forced
  event). At most one event per `arm` rise. `TriggerDebug.forced` (1: auto timeout or force command, no edge) is for the
  testbenches only.
- Latency: the trigger declares `LATENCY` (clocks from the raw beat to `event`); the recorder delays its store write
  path by `TRIG_LATENCY_MAX` = 32 elements (LUT-RAM delay line), so `event` always arrives before the trigger element is
  written, even with a full-depth pre-trigger ring. Elaboration assert `trigger.LATENCY <= TRIG_LATENCY_MAX`. The delay
  line moves `write_pos` (roll) 32 elements behind the ADC; roll readers see this as latency only (invisible to the
  firmware: HYPOTHESIS, roll scenario).
- Record end: `end_idx = idx + post` (one 17-bit carry add at the event); "post reached" = sticky equality flag.

## 3. Record slots (mechanism B) - recorder, readers (`core`)
Store = 16 BRAM32K = 64K bytes, 2 slots of 32K bytes (1 slot at 32K/ch DUAL or 64K SINGLE = deep memory; slot count =
parameter, at most `SLOTS_MAX` = 2). Per slot: `state` FREE | FILLING | DONE, `claims` (reader mask), `record_no` (16,
+1 per done record), `trig_elem`, `start_elem`, `length` (elements), `fmt`, `write_pos` (FILLING only).
- Readers: `iface.READERS` = xy, host (one bit each in `claims`). Each reader holds at most one claim.
- Reader port: `take` (pulse, `kind`: NEWEST_DONE | NEWER_THAN (host: newest DONE with `record_no` newer than its last
  released one) | FILLING (roll) | DONE_ELSE_FILLING (host in hold: newest DONE, else FILLING with live info)), answer 1+ clocks later: `ack` + `none` +
  `slot` + record info. A take releases the reader's previous claim in the same step (a reader may re-take the same
  record). `release` (pulse). `done` (pulse + slot + `record_no`) to all readers.
- Start rule: the recorder starts into a FREE slot; else into a DONE slot with `claims == 0`, preferring an older
  record; the newest DONE is protected only while another slot is startable. One slot (deep): waits while
  `claims != 0`.
- Host claim release: `release` from the release command, and also on arm (0x10) and run/hold (0x03); a calibration
  read (0x3C path without release) is released by the next arm. No timeout.
- Roll: a FILLING take gives `write_pos`; a reader reads only behind it.

## 4. Sample store - recorder write, reader read ports (`core`)
- Layout (one rule for all fmt): byte address `b = elem * bytes(fmt) + lane` (slot-relative + slot base); RAM column =
  `b[1:0]`, RAM row = `b[15:14]`, RAM address = `b[13:2]` (4096 x 8 per BRAM32K). Bytes of one element sit in
  different columns, so there is one write per RAM per clock. Slot 0 = rows 0-1, slot 1 = rows 2-3.
- Write port (recorder): `we`, `b`, `data` 4 x 8, `lanes` 2/4; registered twice before the RAMs (address / data / we
  per column, for routing delay). Port A of each BRAM32K.
- Read port per reader: request `valid`/`ready`, `addr` (16-bit byte address, word-aligned), response `rvalid` + `data`
  32 (4 bytes at `addr[15:2]`) a fixed `STORE_READ_LAT` (4) clocks after the accepted request, in order (docs/34 §2).
  Port B of each BRAM32K, time-multiplexed round-robin among the readers by the store; output registered before any
  logic.
- Throughput per reader: >= 1 word per `n_readers` clocks; each reader doc states its need (host: 1 word per 16 clocks).

## 5. Resampler - used by the host read-out
Stage between a store read port and its consumer: zip (max then min over `zip_ratio` elements). In: element stream +
`fmt`; out: `valid` + value(s) per output point. One component (`fpga/hds307s/resample.py`, docs/35 §2), PASS and ZIP only: the MCU
interpolates (the unused interpolation mode is removed).

## 6. Settings, commands, write streams (mechanism C) - facade -> blocks
- **Write capture:** EXMC strobes are 2-FF synchronised into `core` and filtered (two equal samples); address/data are
  sampled 32-40 ns after NWE falls, on the edge that raises the write event `wr` (addr 8, data 16). Two events are at least
  `iface.WRITE_GAP_MIN` = 10 clocks apart (docs/41 §2). 0xBE (reload trigger) is made of flip-flops in the pad layer
  clocked by the rising edge of NWE (`multiboot.py`), so it works while every PLL is down.
- **Registers:** the facade keeps one register per settings row (docs/46 W row, its stored width). A value wider than
  one word has one row per word, written low word first (docs/46 §0 "Wide values").
- **Block port:** `settings: In(<Blk>Settings)` (the block's settings record); no `stable` port. A block takes a
  wide value with its apply command (generator, screenshot start) or at the record start (recorder, frontend), so it may
  stand half-written until then. The trigger uses its two 32-bit times all the time: the facade holds their low word and
  changes both words with the write of the high word. It also compares with the serial pattern and mask all the time;
  their words change one by one, and between the writes a mix of the old and the new pattern is compared. Each of these
  writes drops the running frame (docs/33 §2.2), and the MCU writes them before it starts a record.
- **Shared timebase:** `timebase: In(n)` = free-running count of the block's clock since power-up, the low n bits of
  Top's core counter (`Top.timebase`, Out, 28 bit, core clock; the unit test bank reads it as its `core` row): trigger
  (mean period), stats (tick).
  No block keeps its own free-running counter.
  A block keeps an applied copy only of fields with a boundary; immediate fields are read from the facade register.
- **Apply boundary per group** (stock word addresses):
  | Group | Boundary |
  |---|---|
  | acquisition (0x12-0x1A, 0x26, 0x2B, 0x27) | record start (the APPLY rows of docs/46 §0) |
  | trigger (every settings row of the trigger, docs/46) | the write itself: it restarts the qualifier, and all its settings act from one beat on, armed or not (docs/33 §2) |
  | read-out window (0x1C-0x25) | at the take command (0x3A) |
  | display (0x60-0x76, 0x2C, 0x37/0x38) | frame start (lcd) / render start (core) |
  | front end, board, generator levels | immediate in the facade, hand-over to the domain (slow controls) |
  Arm (0x10) forces one record-start boundary.
- **Commands:** `cmd: In(Commands)`: 1-clock events, one per docs/46 S row (`regmap_v3.COMMANDS`): `arm` (0x10),
  `run_hold` (0x15), `trig_force` (0x30), `readout_req` (0x58 cmd_take), `readout_release` (0x59 cmd_release),
  `span_swap` (0x6A), `shot_strobe` (0xA0), `ps_start` (0xE1 cmd_cap_phase), `stats_snap` (0xEF).
- **Write streams:** `wstream`: `valid` + `addr` 8 + `data` 16, one event per stream write at the row's own docs/46
  address (`regmap_v3.WSTREAM`: overlay, span and REF data, generator table, their pointers; kinds T and P, and the W
  event gen_jump). Sinks write a dual-clock RAM whose write port is in `core`;
  no stream crosses a domain as data. Phase clear etc. are events, never level hand-overs.
- **Other domains (`dac`, `lcd`):** toggle hand-over (`cdc.handover`): `hold` (stable while sampled), `req`
  toggle, `ack` toggle; the facade hands every block its settings in `core`, a two-clock block (compose, gen, fectl)
  runs the hand-over to its own domain inside. The sender copies the settings into `hold` and flips `req` on a change;
  it does not rewrite `hold` until `ack == req`, then re-sends if the settings changed meanwhile (change detect = 2
  registered stages, shorter than the round trip). No blocking on a missing ack (stopped clock).
  The word-serial form (`cdc.handover_words`) holds the bus without a synchroniser; it must arrive within 2 periods of
  the receiving clock after the request (16 ns for `dac`, 308 ns for `lcd`), checked on the routed design by
  `fpga/verify/chip/cross_bound.py`.
- **Sleep:** 0xB9 holds the converter clock pads low; the internal clocks, `dac` included, keep running, so no hand-over
  waits on a sleep.
- **Power-up:** every facade settings register is 0 (HYPOTHESIS: the stock power-up values are not observable before the boot writes); the generator output starts disconnected (`gen_off` = 1); 0x49 reads 1 once both PLLs are locked (PLL0 starts 0.52 ms after the PLL3 lock, or 8.4 ms after configuration at the latest, docs/43).

## 7. Read path (mechanism D) - blocks -> facade read mux (`core`)
- Register reads: each block exposes `status: Out(<Blk>Status)` (views, not copies); the facade muxes by address and
  **freezes** the mux output for the whole read strobe; no facade snapshot: cmd_stats_snap latches in stats (the stats
  rows are the only 32-bit pairs; both words read the block's last snapshot, in any order).
- Register formats: a status record holds plain typed values (full width, signed where signed; one field per
  `regmap_v3.STATUS_FIELDS` entry, written as the block's `<Block>Status` struct in its own module and checked against the table: block, v3 rows low word first, lsb, width, signed). The facade alone packs them
  (`regrecords.pack_words`: fields at lsb, topmost sign-/zero-extended to the group, split into 16-bit words, MCU bit
  order); block emits are wrapped with the same packing (`emit.Packed`), so block testbenches check the read words.
- FIFO reads `FifoRead` (sample FIFOs, screenshot pixels): the source gives `data` 16 + `valid` (prefetched element)
  and takes `pop` (1-clock pulse at the synchronised end of the read strobe). Read k returns element k (no dummy read).
  `valid` is judged with the data: the facade latches it per FIFO on the edge that takes the data word of this read
  (`valid_q`, docs/41 §2); `pop` and the `fifo_underrun` event follow `valid_q`, not the live `valid` at the strobe end.
  An element arriving after the data was taken is not popped (the read is an underrun).
- Timing: `d_out` loaded 40-48 ns after NOE falls (two registered mux levels), the MCU takes it 100 ns after (docs/41 §2);
  a FIFO read every >= 15 clocks, but only the NOE-high time (>= 3 clocks) between a `pop` and the next read's start: the
  next element is on `data` at the third clock edge after the `pop` edge (prefetch depth 2 in the source).
- Read side effects (pop / clear) are listed in the owning block's contract table.

## 8. Resource budget - checked by `fpga/verify/chip/verify.sh` on the whole core (VERDICT FAIL-budget)
| Use | Owner | BRAM9K | BRAM32K | MULT18 |
|---|---|---|---|---|
| sample store 64K x 8 | recorder / store | | 16 | |
| overlay 320 x 240 x 4 bit (core write, lcd read) | compose | 38 | | |
| live spans, 3 lanes x 1024 x 16 bit, double buffer | compose | 6 | | |
| XY bit plane 200 rows x 100 x 1 bit (2 px per bit column), single buffer (docs/38 xy) | xy / compose | 3 | | |
| REF spans, 4 slots x 512 x 16 bit | compose | 4 | | |
| generator table 1024 + jump | gen | 2 | | 1 |
| screenshot, 2 x 1024 x 5 bit | compose | 2 | | |
| read-out FIFOs | readout | 2 | | |
| channel gain | front end | | | 2 |
| XY plot scale | xy | | | 1 |
| **sum** | | **57** of 64 | **16** of 16 | **4** of 32 |
LUT / FF: each block VERDICT records them; the sum must stay <= 70 % of the device. The chip VERDICT reports the
measured totals.

Measured on the product image after packing: LUT4 4061 of 19600 (20 %), flip-flops 6371 of 19600 (32 %),
slices 2328 of 9800 (23 %), BRAM9K 57 of 64 (89 %), BRAM32K 16 of 16, MULT18 4 of 32, PLL 2 of 4.
The block RAM is the tight resource: the sample store takes every BRAM32K, the 320 x 240 overlay 38 BRAM9K.

Per block, from a synthesis run that keeps the block hierarchy:

| block | LUT4 | LUT5+ | DFF | carry | BRAM9K | BRAM32K | MULT18 | dist-RAM 16x4 |
|---|---|---|---|---|---|---|---|---|
| recorder | 663 | 235 | 1153 | 271 | 0 | 0 | 0 | 49 |
| trigger | 578 | 78 | 936 | 568 | 0 | 0 | 0 | 0 |
| compose | 518 | 116 | 312 | 826 | 53 | 0 | 0 | 16 |
| readout | 468 | 88 | 721 | 385 | 2 | 0 | 0 | 0 |
| facade | 401 | 35 | 1418 | 0 | 0 | 0 | 0 | 0 |
| gen | 401 | 52 | 813 | 387 | 2 | 0 | 1 | 0 |
| frontend | 370 | 181 | 826 | 482 | 0 | 0 | 2 | 24 |
| stats | 225 | 13 | 575 | 336 | 0 | 0 | 0 | 0 |
| xy | 204 | 14 | 447 | 215 | 0 | 0 | 1 | 0 |
| fectl | 77 | 1 | 78 | 138 | 0 | 0 | 0 | 0 |
| clocks | 64 | 4 | 75 | 77 | 0 | 0 | 0 | 0 |
| pads + chip level | 40 | 4 | 23 | 11 | 0 | 0 | 0 | 0 |
| store | 33 | 40 | 160 | 0 | 0 | 16 | 0 | 0 |
| core glue (top) | 0 | 0 | 22 | 23 | 0 | 0 | 0 | 0 |
| **design total** | 4042 | 861 | 7559 | 3719 | 57 | 16 | 4 | 89 |

- Cells after mapping, before packing. LUT5+ = functions of 5 or 6 inputs, each needs more than one LUT4;
  carry = adder cells; dist-RAM = 16 x 4 bit LUT RAM.
- The kept hierarchy stops optimisation across blocks. Use the rows for the shares and the packed totals above for the chip.

## 9. Register ownership (interface v3; data table `fpga/hds307s/regmap_v3.py`, docs/46)
One owner block per address window (`regmap_v3.WINDOWS`, docs/46 §2). Every written row has exactly one path and every
read row one source, checked by `regmap_v3.check()` at every facade elaboration: a W row = one facade register at its
own address, read by block settings fields (`NATIVE`); an S row = a one-clock command (`COMMANDS`, `iface.Commands`); a
T / P row and the W event gen_jump = a write-stream word at the row's own address (`WSTREAM`); an R row = a block status
field (`STATUS_FIELDS`) or the facade's / pad layer's own word (`own_read`); a Q row = a FIFO port (`FifoRead`).

Stock ownership (history; the stock word addresses the block documents still quote as behaviour references):
| Block | Registers |
|---|---|
| front end | W 0x12/0x13, 0x14, 0x27, 0x2B, 0x59/0x5A (gain, docs/32), 0xB2-0xB7 (adc_trim; R 0xB2/0xB3 -> trigger), S 0xB4; reads 0x29, 0x37/0x38 |
| trigger | W 0x2F, 0x30, 0x31/0x32, 0x33-0x36; R 0x3C (trig_state) |
| recorder | W 0x03, 0x10, 0x11, 0x15-0x18, 0x1A, 0x26, 0x2D (stop_req); R 0x3E (stop_ack), 0x3F, 0x4A (stock; in v3 0x4A is `pll_lock_lost`, docs/46) |
| host read-out | W 0x1C, 0x1E, 0x20, 0x22, 0x24, 0x25, 0x39, 0x3A, 0x4D; R 0x3B, 0x4B, 0x4C (FIFO), 0x4E |
| measurement | W 0xD6-0xD9, 0xF2/0xF3; R 0x68-0x6B (sums), 0xB0/0xB1, 0xD4-0xF7 (minus freq) |
| streaming stats | R 0x41-0x48 (frequency counter), 0x62/0x63/0x65/0x66 (lvl_a/b), 0xDA-0xDD |
| renderer | W 0x2C, 0x37/0x38, 0x60/0x61, 0x6C-0x71, 0x76; S 0x6E |
| compositor | W 0x01, 0x02, 0x72-0x7E, 0xC0-0xCF, 0xA1/0xA2, 0xA5; R 0xA3/0xA4; S 0xA0 |
| generator | W 0x54, 0x56, 0x5B, 0x80-0x82, 0x84, 0x85-0x8B, 0x8C-0x8E (amp_coef), 0x90, 0xB8; S 0x83 |
| front-end control + board | W 0x29, 0x2A, 0x2E, 0x50/0x51, 0x58, 0x7F, 0xAE, 0xA6, 0xAA, 0xAB, 0xAD, 0xF9/0xFA, 0xFC/0xFD, 0xFE |
| facade | W 0x00; R 0x49 (fpga_ready), own 0xBD; S 0xF8 (run) |
| top | W 0xB9, 0xBE (latches), 0xD0/0xD1 (ADC clock phase via PLL0 phase step; v3: 0xE0/0xE1), own 0xAF (BW-2 DAC clock phase), 0x28 / 0x8F (BW-2 out38 toggler); S 0xF8 -> lcd_18 (v3: lcd_18 is a power-up delay, no register) |
Shared rows: 0xB0/0xB1 = measurement, 0xB2/0xB3 = front end (W; the trigger reads the mean), 0x7F/0xAE = front-end
control (no pin, read by the trigger), 0x62-0x66 = stats, 0x68-0x6B = measurement, 0xA0-0xA5 = compositor, 0x83 =
generator, 0xD0/0xD1 = top (PLL phase step), 0xF8 = facade strobe + top lcd_18.
Strobes 0x6E / 0xB4: in the stock design these "strobes" are only the latch clocks of their own register bits (stock
netlist), not events.

## 10. Firmware-visible timing invariants - numbers the system-level comparison checks
Exact = the FPGA reproduces the number (the testbench checks it); replaced = a different mechanism the firmware cannot
tell apart (the firmware polls a flag, no fixed wait); dropped = stock effect not reproduced (a scenario decides).
Allowed difference class per row: `fpga/verify/cosim/EXPECT.md`.

| invariant | stock number | source | owner | this FPGA | checked by |
|---|---|---|---|---|---|
| capture stop | last element = trigger + 0x17 + 7 in elements (at the write: + 29); 0x17 never written: as 500 (window) / 504 (stop) | stock simulation (capture stop) | recorder | exact | tb_recorder `post = POST + 7` |
| pre-trigger | arm only with >= {0x16,0x15} + 16 elements in the ring (or ring full) | RTL-IF HYPOTHESIS (docs/34) | recorder | exact + ARM_MARGIN 8 | tb_recorder `need = PRE + 16 + 8` |
| window | first = last - 0x1A + 0x1C (mod the slot ring); = trigger + 0x17 + 7 - 0x1A + 0x1C; CSV path 4 earlier | stock simulation (-1/+1/+1 per 0x1A/0x1C/0x17 step) | read-out | exact: first = end - depth + win_start (docs/46 §4); the stock display offsets are a firmware table | tb_readout |
| dummy read | stock: read k returns element k-1: 1 dummy per read-out, 2 per CSV chunk (stock loses 2 samples per chunk) | stock firmware listing, stock simulation | read-out | dropped: read k returns element k (§7) | tb_readout |
| FIFO fill | 0x20 + 94 words written before ready | stock simulation | read-out | replaced: streaming FIFO, any read count | tb_readout ready rule |
| ready 0x3B | ~12 us after 0x3A | stock simulation | read-out | replaced: 1 when both FIFOs hold min(0x20 + 1, 1000) | tb_readout |
| self re-arm | 13.2 us (~1670 samples) after a stop, next 8K half | stock simulation | recorder | replaced: slot table, next start after GRACE 8 clocks | tb_recorder A (8 records) |

## 11. (removed)

## 12. Stock-compatibility behaviour still in the code
Two `STOCK-COMPAT` sections remain in `fpga/hds307s/facade.py` (wired in `top.py`). They are active only in an image
that contains the measurement block, which no interface-v3 image does (docs/46 §3); they go with that block.
| quirk | location | removal |
|---|---|---|
| measure: one channel per record, alternating, CH2 first after power-up (stock simulation of a boot record: CH2 only) | facade STOCK-COMPAT (turn flop -> Measure.commit_en; strobe Measure.committed) | tie commit_en = 3, delete the section |
| stats extremes 0x62/0x63 (0x65/0x66) follow each measured record (raw record extremes); roll: own tick | facade STOCK-COMPAT (stats_load one clock after Measure.committed, per channel = commit_en; data = measure raw max/min) -> Stats.load | tie Stats.load = 0, delete the section |
