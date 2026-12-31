# 31 - Shared interfaces of the FPGA

The interfaces every FPGA block uses: sample streams, the trigger hand-over, the recorder parts and the take port, the
sample store ports, the zip stage, settings / commands / write streams from the facade, the read path, the resource budget and
register ownership. Mechanisms A-D are introduced in docs/developer/30-amaranth-fpga §1.

- **Code:** `fpga/scope/iface.py` (each interface is a `lib.wiring.Signature`, records are `lib.data.StructLayout`;
  constants such as `IDX_BITS`, `STORE_READ_LAT`, `SEG_LOG2_MAX`, `WRITE_GAP_MIN`, `READERS`), wired in
  `fpga/scope/top.py`.
- **Verification:** through the block testbenches that use the interfaces (`fpga/*/verify/<blk>/`) and the chip testbench
  (`fpga/scope/verify/chip/verify.sh`, which also checks the §8 budget).
- **Register addresses** are not repeated in the block documents. The registers the MCU writes and reads are the rows of
  docs/46 (generated from `fpga/scope/regmap_v3.py`, the one register table): one facade register per settings row at its
  own address. This document and the block documents name a row by its name only.

Clock domains: `core` (125 MHz: capture, processing, generator and DAC), `lcd` (6.49 MHz); `iface.DOMAINS` lists these two.
Two more clocks serve small parts only: `ps` (125 MHz, the phase stepper of the ADC clock) and the write strobe `nwe` of the
reload trigger; the clock tree is in docs/43 §2. A one-clock block uses `m.d.sync` (the top renames it); a two-clock block
names its second domain by these names.

## 1. Sample streams (mechanism A) - front end -> trigger, recorder, streaming stats (`core`)
Positions are **element indices**, not clock beats: `idx` (17 bit, `IDX_BITS`) = running number of the `rec` stream element,
+1 per valid `rec` element, wraps mod 2^17. One element = what the recorder stores per write:
| `fmt` | element lanes | bytes |
|---|---|---|
| DUAL (0) | lane0 = CH1, lane1 = CH2 | 2 |
| SINGLE (1) | lane0, lane1 = CH1 samples n, n+1 (250 MSa/s: group a, group b of one clock; packed, at a divider: group a of two intervals) | 2 |
| PEAK (2) | lane0..3 = CH1 min, CH1 max, CH2 min, CH2 max of the decimation interval | 4 |
- `rec` stream (`RecStream`): `valid`, `idx`, `lane` 4 x 8, `fmt` 2. Decimation (`sample_div`, `acq_mode`) = `valid` low.
- `raw` stream (`RawStream`): valid every clock, no decimation (trigger, streaming stats): `idx` = index of the `rec` element
  that covers this raw beat (the one being formed: the trigger point = the first recorded element whose last raw beat >= the
  crossing beat), `lane` 2 x 8 (DUAL: CH1, CH2; SINGLE: CH1 n, n+1), `single` 1, `packed` 1 (packed SINGLE:
  only lane 0, group a, is recorded), `second` 1 (packed: the beat lies in the second interval of its element).
- Compare rule: `idx` is compared by **equality** or by the difference mod 2^17: `a` is at or past `b` if
  `(a - b) mod 2^17 < 2^16`; never by a plain `<` or `>`. This holds because a record is shorter than 2^16 elements (a ring
  has at most 32768).
- Any stage may add registers on both streams; only equal `idx` values are related.

## 2. Trigger (mechanism A) - trigger <-> recorder (`core`)
- recorder -> trigger: `arm` (level, `TriggerPort`). The record writer raises it only when the ring holds at least `pre` +
  `TRIG_LATENCY` elements of the current record (or is full), so any reported `idx` has `pre` elements before it.
- trigger -> recorder: `event` (1-clock pulse), `idx` (17), `lane` (1: which SINGLE sample of the element
  holds the crossing, in packed SINGLE the interval n or n + 1 of group a; 0 for a forced event). At most one event per `arm` rise. `TriggerDebug.forced` (1: auto timeout or force command, no edge) is for the
  testbenches only.
- Timing constants of the trigger block: `Trigger.LATENCY` = 6 clocks from a raw beat to `event`, `Trigger.AHEAD` = 1. The
  event names an element between `LATENCY` elements behind and `AHEAD` elements ahead of the newest element delivered. The
  recorder has no delay line: it writes an element when it arrives and covers the late event by the margin of `LATENCY`
  elements (docs/47 sections 1 and 3).
- Record end: the writer counts the elements still missing (`missing`). The event loads the count with the elements to be
  written up to `trig.idx + post`; with the last one the record is ended (docs/47 section 3).

## 3. Recorder parts and take port (mechanism B) - recorder, readers (`core`)
The store is split into `2^n` rings, n = 0 .. `SEG_LOG2_MAX` (4): at most 16 rings. A record lies in one ring; ring `k`
starts at byte `k * (65536 >> n)`. The recorder is three blocks, wired by `record_capture.py` (`RecordCapturePorts`):
| Block | Task | Ports (iface.py) |
|---|---|---|
| slot manager (`slot_manager.py`) | decides which ring is written and who owns it; answers the readers | `SlotManagerPorts`, `TakePort` per reader, `WriterControl`, `TableAccess` |
| record writer (`record_writer.py`) | writes one record into one ring; finds its end | `RecordWriterPorts`, `RecordProgress`, `StoreWrite` |
| segment table (`segment_table.py`) | keeps the `RecordExtent` of each finished ring and the segment time | `SegmentTablePorts` |
- **Record information.** `RecordExtent` = `start` (15 bit), `length` (16 bit, 1 .. 32768), `ref` (15 bit), `triggered`,
  `lane`, `fmt` (50 bit). `RecordDesc` = extent + `n` (3 bit) + `ring` (4 bit): all a reader gets to know about its record.
- **Mode and lengths.** `RecordMode` = `n`, `sequence` (fill the rings once, then hold), `roll` (one endless record without a
  trigger); `RecordLengths` = `pre`, `post` in elements (15 bit each), exact. Both are copied at the start of a record.
- **Take port** (`TakePort`, one per reader of `iface.READERS` = xy, host): the reader raises `want` with a `kind`
  (`TakeKind`: NEXT, NEWEST, LIVE) and keeps it up for as long as it reads; its fall is the release. The manager answers once
  with `done` and the `record` (`RecordDesc`, valid in the clock of `done` only). A ring is owned from `done` until `want`
  falls; the recorder never takes a ring back. No answer "nothing available": an unanswered request waits.
- **Start rule** (summary; docs/47 section 4): a record starts when `run` is 1, no stop request is set, the sequence is not
  held and the writer is idle, into a ring no reader owns; the newest finished record is not overwritten while another ring
  can be started; a deep record (`n` = 0) waits until a reader has been given the last one.
- **Release of the host's ring:** by the release command and also by an arm and by a run/hold command (docs/47 section 7.1).
- **Roll:** a LIVE take gives a snapshot of the record in flight; the ring keeps filling while the reader reads.
- Every output of these blocks is a register or logic behind registers of the same block, except `TableAccess.rd_extent`
  (a table read in the clock of its address).
- Command timing (restart, run, stop request reach the writer one clock later), port rules and the clock-by-clock timing are in
  docs/47 sections 4.2 and 5.1; the number of clocks from a request to its grant is not part of the contract (docs/47 section 8).

## 4. Sample store - recorder write, reader read ports (`core`)
- Layout: byte address `b` (16 bit, `STORE_ADDR_BITS`); RAM column = `b[1:0]`, RAM row = `b[15:14]`, RAM address = `b[13:2]`
  (4096 x 8 per BRAM32K, 4 rows x 4 columns = 16 BRAM32K = 64K bytes). A record's byte address = ring base + (element
  position in its ring) * element bytes + lane. Bytes of one element sit in different columns, so there is one write per RAM
  per clock; `iface.ring_geometry` is the one definition of the ring's mask and base.
- Write port (record writer, `StoreWrite`): `we`, `addr` (byte address of lane 0), `data` 4 x 8, `wide` (0: 2 bytes, 1: 4 bytes);
  registered twice before the RAMs (address / data / we per column, for routing delay). Port A of each BRAM32K.
- Read port per reader (`StoreRead`): request `valid` / `ready` (a reader's turn), `addr` (16-bit byte address, word-aligned),
  response `rvalid` + `rdata` (4 bytes at `addr[15:2]`) exactly `STORE_READ_LAT` (4) clocks after the accepted request, in order
  (docs/47 section 2.1). Port B of each BRAM32K, time-multiplexed by a turn counter that goes round the readers whether they
  ask or not; output registered before any logic.
- Throughput per reader: one request per `n_readers` clocks at most (2 readers: every second clock); each reader states its
  need (host read-out: at least one word per 8 clocks, docs/47 section 8).

## 5. Zip stage - used by the host read-out
Stage between a store read port and its consumer: zip (max then min over `zip_ratio` elements). In: element stream +
`fmt`; out: `valid` + value(s) per output point. It is a part of `fpga/scope/prefetch.py` (docs/47 section 7.3), PASS and ZIP
only: the MCU interpolates.

## 6. Settings, commands, write streams (mechanism C) - facade -> blocks
- **Write capture:** EXMC strobes are 2-FF synchronised into `core` and filtered (two equal samples); address/data are
  sampled 32-40 ns after NWE falls, on the edge that raises the write event `wr` (addr 8, data 16). Two events are at least
  `iface.WRITE_GAP_MIN` = 10 clocks apart (docs/41 §2); the firmware's writes are 16 clocks apart, the fastest the console
  can select 12. The reload trigger (docs/18) is made of flip-flops in the pad layer clocked by the rising edge of NWE
  (`multiboot.py`), so it works while every PLL is down.
- **Registers:** the facade keeps one register per settings row (docs/46 W row, its stored width). A value wider than
  one word has one row per word, written low word first (docs/46 §0 "Wide values").
- **Block port:** `settings: In(<Blk>Settings)` (the block's settings record, declared in the block's own module); no
  `stable` port. A block takes a wide value with its apply command (generator, screenshot start) or at the record start
  (recorder, frontend), so it may stand half-written until then. The trigger uses its two 32-bit times all the time: the
  facade holds their low word and changes both words with the write of the high word. It also compares with the serial
  pattern and mask all the time; their words change one by one, and between the writes a mix of the old and the new
  pattern is compared. Each of these writes drops the running frame (docs/33 §2.2), and the MCU writes them before it
  starts a record.
- **Shared timebase:** `timebase: In(n)` = free-running count of the block's clock since power-up, the low n bits of
  Top's core counter (`Top.timebase`, Out, `TIME_BITS` = 28 bit, core clock; the unit test bank reads it as its `core` row):
  trigger (mean period), stats (tick). No block keeps its own free-running counter.
  A block keeps an applied copy only of fields with a boundary; immediate fields are read from the facade register.
- **Apply boundary per group:**

    | Group | Boundary |
    |---|---|
    | acquisition (the APPLY rows of docs/46 §0) | record start |
    | trigger (every settings row of the trigger, docs/46) | the write itself: all its settings act from one beat on, armed or not. It restarts the qualifier, but for a write of a threshold (docs/33 §2) |
    | read-out window (`win_offset`, `win_words`, `zip_m1`) | at `cmd_take` and at `cmd_rewindow` (docs/47 section 7.2) |
    | display | frame start (lcd) / render start (core) |
    | generator settings | `cmd_gen_apply`: all rows are taken in one clock (gen.py) |
    | front end, board, generator levels | immediate in the facade, hand-over to the domain (slow controls) |

  An arm forces one record-start boundary (`record_start`).
- **Commands:** `cmd: In(Commands)`: 1-clock events, one per docs/46 S row (`regmap_v3.COMMANDS`), in this order:
  `cmd_arm`, `cmd_run_hold`, `cmd_force` (one forced trigger per write outside auto mode), `cmd_take`, `cmd_release`,
  `cmd_rewindow` (the claimed record again through the current window), `cmd_span_swap`, `cmd_gen_restart` (point 0 of the
  table next), `cmd_gen_apply` (load the generator settings), `cmd_gen_burst` (start one burst, docs/42), `shot_strobe`,
  `cmd_cap_phase` (start the PLL0 phase steps to `cap_phase`, docs/43), `cmd_stats_snap` (stats latches its rows,
  docs/37). The last field, `record_start`, has no row: one clock per record-start bus write = the facade's apply event
  registered (any `cmd_arm` write, `run` 0 -> 1, stop request 1 -> 0); the slot manager restarts on it. The register table
  (`regmap_v3.check`) refuses the emit when these fields are not its commands, in the same order.
- **Write streams:** `wstream` (`WStream`): `valid` + `addr` 8 + `data` 16, one event per stream write at the row's own docs/46
  address (`regmap_v3.WSTREAM`: overlay, span and REF data, generator table, their pointers; kinds T and P, and the W
  event `gen_jump`). `data` is the word of the last bus write to any row and stands still until the next write
  (>= `WRITE_GAP_MIN` clocks): in the clock of a command it is the command's word (the restart bit of `cmd_gen_apply`).
  A sink recognises its word with `iface.stream_word(ws, addr)`. Sinks write a RAM whose write port is in `core`. Phase clear
  etc. are events, never level hand-overs.
- **Other domains:** the facade hands every block its settings in `core`; the generator, the DAC and the recorder run in
  `core`, so no stream crosses a domain. Compose has a second clock (`lcd`) and runs the hand-over inside:
  `cdc.handover_words` is a toggle hand-over of one 16-bit word: the sender puts the word on a held bus and flips `req`; the
  receiver writes its copy and flips `ack`. The bus has no synchroniser; it must arrive within 2 periods of the receiving
  clock after the request (308 ns for `lcd`), checked on the routed design by `fpga/common/flow/cross_bound.py`. A single
  event crosses with `cdc.pulse_to` (`ps`: the phase stepper, docs/43).
- **Generator table upload:** the table (1024 points, each with its jump word) is written through the write stream, point 0
  first after `cmd_gen_restart`. The upload has no busy state and no second buffer: each point replaces its table entry at
  once, also while the generator plays, so the output plays a mix of old and new points until the last point has been written.
  The output stays at mid code until point 1023 has been written once since power-up (`Points.complete`). A table that is
  replaced while playing therefore shows the change as it arrives.
- **Sleep:** the `sleep` setting (top settings) holds the converter clock pads low; the internal clocks keep running, so no
  hand-over waits on a sleep.
- **Power-up:** every facade settings register is 0; the generator output starts disconnected (`gen_off` = 1); the
  `fpga_ready` row reads 1 once both PLLs are locked and the core reset is released (the start sequence is in docs/43).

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
  a FIFO read every >= 15 clocks, but only the NOE-high time (>= 3 clocks) between a `pop` and the next read's start. A
  source must show the next element on `data` within that time: the record FIFO (`prefetch.HeadFifo`) one clock after the
  `pop`, the screenshot source three clocks after it (docs/41 §2).
- Read side effects (pop / clear) are listed in the owning block's contract table.

## 8. Resource budget - checked by `fpga/scope/verify/chip/verify.sh` on the whole core (VERDICT FAIL-budget)
| Use | Owner | BRAM9K | BRAM32K | MULT18 |
|---|---|---|---|---|
| sample store 64K x 8 | recorder / store | | 16 | |
| overlay 320 x 240 x 4 bit (core write, lcd read) | compose | 38 | | |
| live spans, 3 lanes x 1024 x 16 bit, double buffer | compose | 6 | | |
| XY bit plane 200 rows x 100 x 1 bit (2 px per bit column), two planes (docs/38 xy) | xy / compose | 5 | | |
| REF spans, 4 slots x 512 x 16 bit | compose | 4 | | |
| generator table 1024 + jump; multipliers: step inside the table, gain | gen | 2 | | 2 |
| screenshot, 2 x 1024 x 5 bit | compose | 2 | | |
| read-out FIFOs | readout | 2 | | |
| channel gain | front end | | | 2 |
| XY plot scale | xy | | | 1 |
| **sum** | | **59** of 64 | **16** of 16 | **5** of 32 |

LUT / FF: each block VERDICT records them; the sum must stay <= 70 % of the device. The chip VERDICT reports the
measured totals.

Measured on the product image after packing, with one XY plane (3 BRAM9K): LUT4 3536 of 19600 (18 %), flip-flops 5555 of 19600 (28 %),
slices 2009 of 9800 (20 %), BRAM9K 57 of 64 (89 %), BRAM32K 16 of 16, MULT18 5 of 32, PLL 2 of 4.
The block RAM is the tight resource: the sample store takes every BRAM32K, the 320 x 240 overlay 38 BRAM9K.

Per block, from a synthesis run that keeps the block hierarchy:

| block | LUT4 | LUT5+ | DFF | carry | BRAM9K | BRAM32K | MULT18 | dist-RAM 16x4 |
|---|---|---|---|---|---|---|---|---|
| compose | 575 | 98 | 310 | 825 | 53 | 0 | 0 | 16 |
| trigger | 560 | 109 | 749 | 512 | 0 | 0 | 0 | 0 |
| facade | 403 | 26 | 1271 | 0 | 0 | 0 | 0 | 0 |
| frontend | 354 | 183 | 824 | 482 | 0 | 0 | 2 | 24 |
| recorder | 319 | 48 | 353 | 203 | 0 | 0 | 0 | 23 |
| gen | 272 | 9 | 657 | 282 | 2 | 0 | 2 | 0 |
| stats | 245 | 10 | 566 | 327 | 0 | 0 | 0 | 0 |
| readout | 231 | 67 | 379 | 169 | 2 | 0 | 0 | 0 |
| xy | 215 | 19 | 442 | 219 | 0 | 0 | 1 | 0 |
| fectl | 89 | 14 | 78 | 138 | 0 | 0 | 0 | 0 |
| clocks | 52 | 4 | 61 | 51 | 0 | 0 | 0 | 0 |
| pads + chip level | 38 | 6 | 18 | 11 | 0 | 0 | 0 | 0 |
| store | 34 | 40 | 160 | 0 | 0 | 16 | 0 | 0 |
| core glue (top) | 1 | 0 | 37 | 27 | 0 | 0 | 0 | 0 |
| **design total** | 3388 | 633 | 5905 | 3246 | 57 | 16 | 5 | 63 |

- Cells after mapping, before packing. LUT5+ = functions of 5 or 6 inputs, each needs more than one LUT4;
  carry = adder cells; dist-RAM = 16 x 4 bit LUT RAM.
- The kept hierarchy stops optimisation across blocks. Use the rows for the shares and the packed totals above for the chip.

## 9. Register ownership (data table `fpga/scope/regmap_v3.py`, docs/46)
One owner block per address window (`regmap_v3.WINDOWS`, docs/46 §2). Every written row has exactly one path and every
read row one source, checked by `regmap_v3.check()` at every facade elaboration: a W row = one facade register at its
own address, read by block settings fields (`NATIVE`); an S row = a one-clock command (`COMMANDS`, `iface.Commands`); a
T / P row and the W event `gen_jump` = a write-stream word at the row's own address (`WSTREAM`); an R row = a block status
field (`STATUS_FIELDS`) or the facade's / pad layer's own word (`own_read`); a Q row = a FIFO port (`FifoRead`).
Packed rows are declared once, as a struct in `iface.py`: `FeRow` is read by two blocks (front end and `fectl`), `PeakRow` by the front end alone. The owner and the readers of
each row are listed in docs/46.

## 10. Firmware-visible timing invariants
Numbers the MCU relies on and the benches check. Window and record rules are specified in docs/47.

| invariant | value | owner | checked by |
|---|---|---|---|
| record end | last element = trigger element + `post` (exact lengths, no hidden constant) | record writer | `fpga/scope/verify/record_writer` |
| pre-trigger | the writer arms only with `pre` + `TRIG_LATENCY` elements in the ring, or a full ring | record writer | `fpga/scope/verify/record_writer`, `fpga/scope/verify/trig_align` |
| window | first sample = trigger sample + `win_offset` (docs/47 section 7.3) | host read-out | `fpga/scope/verify/readout` |
| FIFO read | read k returns element k; no dummy read | host read-out | `fpga/scope/verify/readout`, `fpga/scope/verify/prefetch` |
| ready | 1 when the FIFO holds min(`win_words`, 1000) words; 0 after a command | host read-out | `fpga/scope/verify/readout` |
| next record | starts in the clock after the manager has handled the end of the last one; no waiting time for readers | slot manager | `fpga/scope/verify/slot_manager`, `fpga/scope/verify/record_capture` |
