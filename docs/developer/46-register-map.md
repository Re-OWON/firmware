# 46 - FPGA register map (interface v3)

The register interface between the MCU firmware and the FPGA: every address the MCU writes or reads over the EXMC bus,
its kind, width and meaning. The current interface is called **interface v3** (image ID 0x53C4, `map_rev` 4.5 = 0x0405). Earlier
map generations existed during development; they are not described here.

Every change of the map is a new `map_rev` (section Revision history): the firmware supports the current value and the older ones named in the image check (section Base ABI).

- **Data source:** `fpga/scope/regmap_v3.py` defines the map (addresses, names, kinds, widths, windows, image kinds, status /
  event bits, wide values, APPLY rows). The tables of the sections Base ABI to Block windows are generated from it (row notes = its `DOC_*` data,
  image kinds = `IMAGE_KINDS`; the base rows every image answers are in `fpga/common/rows_base.py`): `python3 -I fpga/scope/regmap_v3.py --write-docs` rewrites them, and the plain run
  (`check()` + docs compare) fails when they are stale; edit the notes there, not here. The prose is hand-written.
- **Implemented by:** `fpga/scope/facade.py` (bus decode, commands, write streams, read mux),
  `fpga/scope/pads.py` (0x49 ready, 0x4A lock lost, 0xBE image ID), `fpga/scope/testbank.py` (unit test bank, test and unit
  images), the owner blocks per window.
  MCU side: crate `regs` (`fpgamap::regs`), generated from `regmap_v3.py` at build time (`mcu/regs/build.rs` -> `gen_regs.py`).
- **Verified by:** `fpga/scope/verify/facade/` (`tb_v3.py` per-row testbench + `damages.tsv` injected faults),
  `fpga/scope/verify/v3stim/` (register-stimulus replay on the whole design), `fpga/scope/verify/chip/` (chip testbench writes by v3
  name, `mk_map_vh.py`).
- MCU register table: generated at every build by `mcu/regs/build.rs` (runs `gen_regs.py` on `regmap_v3.py` into OUT_DIR);
  no committed copy.

## 0. Bus and write rules

- **Bus:** the MCU's EXMC external memory controller, `strh` / `ldrh` at 0x60000000 + (reg << 17): 8-bit register
  address, 16-bit data, no burst, no interrupt line. The board swaps bus bits 13/14 between the MCU and FPGA pad names
  (docs/18); the facade decodes in MCU order. Bus timing: docs/41.
- **Unused addresses:** writes are ignored, reads return 0x0000. A read of a write-only register also returns 0x0000
  (`facade.py`, read mux).
- **Commands** are write-only strobe registers (kind S), one per command; the data is ignored unless stated. No command
  hides in a settings write.
- **Wide values** (`regmap_v3.WIDE`): a settings value wider than 16 bits has one row per word, at adjacent addresses,
  and is written low word first. The words change one by one; the block takes them together, with its apply command (0xA8:
  0x84-0x86, 0x8B/0x8C; 0x60: 0x61/0x62) or at the record start (APPLY rows: 0x20/0x21), so a half-written
  value has no effect until then. Two values are used all the time and change in one clock: the trigger times 0x39/0x3A
  and 0x3B/0x3C (`apply="high"`). Their low word waits in the facade for as long as it takes, the write of the high word
  changes both; rows of other values may be written in between.
- **APPLY rows** (`regmap_v3.APPLY`: 0x13, 0x16, 0x18, 0x1A, 0x1B, 0x20-0x23): acquisition settings land in a facade pending copy and
  reach the blocks only at an apply event = a record-start bus write (`regmap_v3.APPLY_EVENTS`: any write to 0x10, 0x12
  run 0 -> 1, 0x14 stop release 1 -> 0). The pending copies land on the same clock edge as the facade's record-start
  command (`cmd.record_start`, one clock per such write; the recorder restarts on it) and as the new run / stop value,
  so no record starts with half-old settings.
- **Image check:** the firmware enables scope features only when 0xBE reads 0x53C4 (`mcu/fpgamap/src/image.rs`
  `scope_image`); later compatible revisions change `map_rev` (0x04) only. The firmware runs on `map_rev` 4.1 to 4.5
  (`OLDEST_MAP_REV`); on any other value it uses the base ABI only. On 4.1 and 4.2 it runs without the display setup: they have no
  row 0xFC (section Block windows). An image before 4.4 has no extremes rows 0xFA and 0xFB; they read 0 there, one before 4.5 has no count of latched pairs in ticks_hi. A row that no firmware code reads does not change `map_rev`: row
  0x4A `pll_lock_lost` was added to `map_rev` 12 that way, and an image without it reads 0 there.

Kinds used in the tables: **W** settings word, **S** strobe (command), **R** read without side effect, **T** write-stream
data (stored at its pointer, then pointer + 1), **P** stream pointer, **Q** read stream (FIFO pop), **E** events (read;
writing 1 clears that bit).

## 1. Base ABI

Answered by every v3 image (product, test and reduced images alike) and frozen: a later map revision keeps these rows.
Every image with this image ID and `map_rev` has every row of the tables below and every product function. Only the unit
test rows (`regmap_v3.TEST_ROWS`) depend on the image: each names the image kinds that have it (`images=`, section image_kind). In an image
of another kind it reads 0 and ignores writes, and its logic is not built. The debug rows (page 1 0x91-0x9F)
are in the debug and unit images only, never in the product image.
<!-- regmap_v3 table base (generated from fpga/scope/regmap_v3.py: python3 -I fpga/scope/regmap_v3.py --write-docs; do not edit) -->
| addr | name | kind | note |
|---|---|---|---|
| 0x01 | overlay_data | T | next overlay word at overlay_ptr, then pointer + 1 (wraps 19199 -> 0) |
| 0x03 | overlay_ptr | P | word address 0..19199 of the next overlay_data word, so the MCU can upload a changed band of the screen alone; a value > 19199 (bit 15 included) sets the event stream_overrun |
| 0x04 | map_rev | R | 0x0405 = the revision of this table, [15:8] major, [7:0] minor; the history of the revisions is in the section Revision history |
| 0x05 | image_kind | R | which image is loaded: [7:0] one value per kind, [15:8] the code of the board it was built for (section image_kind (0x05), status (0x0E), events (0x0F)); the firmware refuses an image with another kind value or another board code |
| 0x06 | build | R | first 4 hex digits of the git commit the image was built from |
| 0x49 | fpga_ready | R | bit 0 = 1 when the core has left its reset and both PLLs are locked, else 0 (0 at once when a lock is lost); answered on the strobe path (the firmware polls it at boot and after a reload, with a time limit) |
| 0x4A | pll_lock_lost | R | bit 0 = a PLL lock was lost after the release of the clock domains from reset (both PLLs had locked, clocks.py); stays 1 until the FPGA is loaded again. PLLs that never lock together do not set it (fpga_ready stays 0). Bits 1 to 4 = the clocks at the moment of the read: bit 1 = PLL3 is locked, bit 2 = PLL0 is locked, bit 3 = the core has left its reset (stays 1), bit 4 = the reference clock has run since the FPGA was loaded (stays 1). They say why fpga_ready reads 0 after its time limit. Bit 3 = 0 (never ready): bit 4 = 0: no reference clock; bit 1 = 0: PLL3 does not lock; bit 2 = 0: PLL0 does not lock; none of these: no core clock, or the locks are not steady; the first one that fits counts. Bit 3 = 1 (was ready) and bit 1 or 2 = 0: that PLL has no lock; with bit 0 = 0 the reference clock has stopped (table: docs/developer/43-top.md, section New inside). Answered on the strobe path; an image without this row reads 0, an image without bits 1 to 4 reads 0 there also while fpga_ready reads 1 |
| 0xAD | backlight | W | backlight PWM duty: high for this many of the 1001 ticks of a period (10.4 kHz); 0 = off, 1000 = the most the firmware writes, 1001 or more = always on |
| 0xBE | image_id | R | reads 0x53C4; writing key 0xD007 twice, then 0, reboots the FPGA into slot A, key 0xD00B -> slot B (console `RELOAD B`): a key selects its slot, the key of the selected slot fires, any other value releases; while the trigger runs, a key of the other slot only releases it (multiboot, docs/43, docs/18) |
| 0xC0, 0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCB, 0xCC, 0xCD | palette_0, palette_1, palette_2, palette_3, palette_4, palette_5, palette_6, palette_7, palette_8, palette_9, palette_11, palette_12, palette_13 | W | overlay palette |
| 0xCA | palette_10 | W | overlay palette (frame code 13); the same register is the colour of trace span lane 2 |
<!-- regmap_v3 table base end -->
0xB9 is the sleep row (a settings row the pad layer takes); the screenshot read-back 0x60-0x64 is the screenshot function (section Windows), in every image, not base ABI. 0x49, 0x4A and
0xBE answer in every image of this map, also without the unit test bank (checked by the chip testbench).

**Restore image** (FPGA slot B, `fpga/restore/chip.py`, docs/43 section Restore image). It has the image ID of this map but none of its
other functions. It answers four addresses and reads 0 at every other one, 0x05 and 0x4A included:

| addr | name | read |
|---|---|---|
| 0x04 | map_rev | 0x0001 = `RESTORE_MAP_REV` (`fpga/common/regtypes.py`): major 0 = no rows of the facade |
| 0x06 | build | build word of the restore image |
| 0x49 | fpga_ready | bit 0 = 1 while PLL3 is locked, else 0 |
| 0xBE | image_id | 0x53C4 |

The only write it takes is the reload trigger at 0xBE, with the keys and the sequence of the table above; every other write is ignored.
With this image ID, major 0 belongs to no revision of the map: the image check refuses the image, and the firmware names it `restore`
(`fpgamap::image::Loaded::restore_build`). It has not run on a scope yet.

## 2. Windows

One owner block per window, contiguous (`regmap_v3.WINDOWS`).
<!-- regmap_v3 table windows (generated from fpga/scope/regmap_v3.py: python3 -I fpga/scope/regmap_v3.py --write-docs; do not edit) -->
| window | owner | content |
|---|---|---|
| 0x00-0x0F | facade | base ABI rows above + 0x0E status, 0x0F events |
| 0x10-0x1F | recorder | arm, run, roll, stop, run/hold, lengths before and after the trigger, sequence, ring layout, segment count |
| 0x20-0x2F | frontend | sample rate, interleave, peak, front-end arithmetic per ADC lane |
| 0x30-0x4F | trigger | force, source, slope, sweep, level mode, levels, running means; serial pattern trigger 0x40-0x48 (the base rows 0x49 / 0x4A between them are answered by pads.py) |
| 0x50-0x5F | readout | take window, take / release, FIFOs |
| 0x60-0x7F | compose | screenshot read-back 0x60-0x64; trace span layers 0x68-0x6F; REF layers, grid, progress 0x70-0x7F; palette 0xC0-0xCD (base rows) |
| 0x80-0x8F | gen |  |
| 0x90-0x9F | unit_page1 | unit test bank: layout revision 0x90 (unit image), page 1 0x91-0x9F (debug and unit images, docs/44) |
| 0xA0-0xA7 | fectl | channel enables, relays and gain, offset PWMs, DMM aux lines, buzzer; base row 0xAD backlight; display setup word 0xFC |
| 0xA8-0xAF | gen |  |
| 0xB0-0xBF | pads | capture phase (clocks.py), sleep, base row 0xBE image ID |
| 0xC0-0xCF | compose | screenshot read-back 0x60-0x64; trace span layers 0x68-0x6F; REF layers, grid, progress 0x70-0x7F; palette 0xC0-0xCD (base rows) |
| 0xD0-0xD7 | xy | XY plot |
| 0xD8-0xDF | unit_tdc | unit test TDC rows (docs/44, `regmap_v3.TEST_ROWS`, unit image) |
| 0xE0-0xEF | link | only on a board with a serial link to the ADC: docs/developer/50-lvds-board.md, section 5 |
| 0xF0-0xFB | stats | snapshot strobe + per-channel rows |
| 0xFC-0xFF | fectl | channel enables, relays and gain, offset PWMs, DMM aux lines, buzzer; base row 0xAD backlight; display setup word 0xFC |
<!-- regmap_v3 table windows end -->
Free inside their windows: 0x4C-0x4F, 0x66, 0x67, 0xA7, 0xAF, 0xB2-0xB8, 0xBA-0xBD, 0xBF, 0xCE, 0xCF, 0xD7,
0xF1, 0xFD-0xFF. In an image for a board without a link no window owns 0xE0-0xEF.
The tables show the rows of every board. 0xB0 / 0xB1 exist only on a board whose core clock can be moved in phase
(HDS307S); on the LVDS boards the two addresses are free.

**Row 0xE2 `lane_pick`** is the one link row whose bits depend on the board:

| bits | 4 samples a word (HDS2102) | 8 samples a word (HDS2202) |
|---|---|---|
| [1:0] | the sample of a word that goes to the core | no function |
| [2] | 1 = the two lane groups swapped | the same |
| [3] | no function | the half of the snapshot word that 0xE9 to 0xEC show, 0 = the earlier 4 samples |
| [6:4] | the word of the snapshot, 0 = the first in time | the same |

## 3. image_kind (0x05), status (0x0E), events (0x0F)

**image_kind:** two fields. [7:0] is one value per kind of image (`regmap_v3.IMAGE_KINDS`). It tells which unit test rows are there, nothing
else: what a product function needs is told by `map_rev` alone. 0 is no kind (an absent row reads 0). [15:8] is the code of the
board the image was built for (`code` of the board package `fpga/boards/<board>/`, chosen by `HDS_BOARD`): 0 = HDS307S, so every
image built before the field existed reads the code of that board.
<!-- regmap_v3 table images (generated from fpga/scope/regmap_v3.py: python3 -I fpga/scope/regmap_v3.py --write-docs; do not edit) -->
| image kind | value | build | rows beyond the always-present ones |
|---|---|---|---|
| product | 1 | default | none |
| debug | 2 | `HDS_IMAGE=debug` | unit test page 1 0x91-0x9F |
| unit | 3 | `HDS_IMAGE=unit` | unit test rows 0x90-0x9F, TDC (docs/44) |
<!-- regmap_v3 table images end -->
The MCU reads the word once per image load, after image ID and `map_rev` match. An image with a kind value that is not in the
table, or with another board code than the one the firmware was built for, is refused like one with another `map_rev`
(`fpgamap::image::Loaded::state`): the pins of another board differ.

**Known limits:** (a) the `map_rev` refusal (firmware boots on an image whose ID/`map_rev` differ from the one it supports
and keeps the FPGA paths off) is proven by host tests only (`fpgamap` image tests), not on a unit. (b) the reference-slot
note 'No waveform saved' is proven by host tests only: on the unit used for the tests every slot R1-R4 holds a stored wave,
and neither the firmware nor Factory reset clears one.

**status** (R, no side effect): [0] stopped, [1] done_any = a finished record exists, [2] trig_seen, the trigger wait state (= the source channel's enable while a
qualified trigger event came within the auto timeout; the qualified event of the trigger type, row
0x3F, restarts that timeout and the auto tick, not the raw edge; type 0 unchanged), [3] reads 0, [4] take
ready, [5] removed in map_rev 7 (read 0; was the generator table complete flag, which had no MCU reader: the
generator still gates its output on it internally, the mid code until point 1023 was written, docs/42, section Contract), [6] span swap requested (0x6A), not yet taken at a frame start.

**events** (R; write 1 clears the bit): [0] record done, [1] record ready = take_ready rose after a take or a re-window (the FIFO
holds the window, or its first 1000 words: win_words, 0x52), one event per take, [2] span swap taken (frame start), [3] FIFO
underrun (a read that returns no valid element: an empty FIFO, or its valid dropped during the read), [4] stream overrun = a pointer row written with a value beyond its stream
(overlay_ptr > 19199, span_ptr column > 299 or lane 7); wraps by data words never set it; the generator sets
none (its 10-bit pointer = the table size). [5] to [15] read 0.

## 4. Block windows

<!-- regmap_v3 table blocks (generated from fpga/scope/regmap_v3.py: python3 -I fpga/scope/regmap_v3.py --write-docs; do not edit) -->
| addr | name | kind | meaning |
|---|---|---|---|
| 0x10 | cmd_arm | S | restart (a record-start event: the settings that wait with apply row take effect in its clock): a record in flight is dropped, also a roll record; with run 0 no new one starts. Ends the read-out: take_ready 0, a waiting take is withdrawn |
| 0x12 | run | W | [0] 1 run, 0 hold (level only; the rising edge 0 -> 1 is a record-start event) |
| 0x13 | roll | W | [0] 1 = roll: one endless record without a trigger; a take then gets a snapshot of it (APPLY row) |
| 0x14 | stop_req | W | [0] 1 = stop request (RUN/STOP key), 0 = release (APPLY event on 1 -> 0). What happens to the record in flight: docs/developer/47-record-contract.md, section Slot manager |
| 0x15 | cmd_run_hold | S | run / hold event; the firmware writes `run`, then this strobe. Ends the read-out: take_ready 0, a waiting take is withdrawn; read on after a new take |
| 0x16 | pre | W | elements wanted before the trigger element, exact (SINGLE and PEAK: elements, not samples) |
| 0x18 | post | W | elements after the trigger element, exact; from the trigger latency up to elements of a ring - 1 |
| 0x1A | sequence | W | [0] 1 = fill the 2^n rings once, then hold; 0 = go round. With n = 1 .. 4 |
| 0x1B | ring_log2 | W | n = 0 .. 4: the store is 2^n rings of 65536 >> n bytes. 0 = deep, 1 = normal, 1 .. 4 with sequence, roll 0 or 1 |
| 0x1C | seg_count | R | finished rings of the sequence, 0 .. 16; a stop request keeps it |
| 0x20/0x21 | sample_reload_lo, sample_reload_hi | W | sample interval - 1 in 125 MHz clocks, 30 bits (the low word and bits 13:0 of the high word; the bits above are dropped): the MCU writes 2 x div - 1 for dual-channel PEAK, else max(div, 1) - 1 (`mcu/fpgamap/src/acq.rs`); the frontend only reloads its counter with it |
| 0x22 | interleave | W | [0] single channel: at reload 0 (250 MSa/s) an element = (group a, group b) of one clock; at reload != 0 (map_rev 3) = group a at two consecutive interval ends (lane 0 = n, lane 1 = n + 1), one element per 2 intervals |
| 0x23 | peak | W | [0] PEAK (min/max) acquisition; [4:1] hires_log2 = k: outside PEAK each stored sample = (sum of the last 2^k corrected samples of its interval + 2^(k-1)) >> k (the window ends at the element's sample instant; interval < 2^k: the whole interval, same shift); packed SINGLE: lanes = group-a means of intervals n, n + 1; k is ignored in PEAK; trigger and stats see the plain samples for every k; the MCU writes k = min(floor(log2(interval in clocks)), 15) in HiRes and 0 otherwise: 2^k > interval is never written; write-only, reads 0; [7:5] acq_lp = k 0..4 (5..7 act as 4): k != 0 passes the corrected samples through two cascaded 2^k-sample boxcars, rounded, before the trigger tap and the element former (SINGLE: over the 250 MSa/s a/b sequence, DUAL: per channel), so trigger, stats and record see the filtered samples and shift by the same 8 clocks + 2^k - 1 samples; k = 0 = off (the unfiltered path) |
| 0x24/0x25 | adc_ofs_a, adc_ofs_b | W | ADC offset per lane |
| 0x26-0x29 | over_thr_a, over_thr_b, under_thr_a, under_thr_b | W | signed 10-bit clamp thresholds in the pad domain, precomputed by the MCU: over_thr = min(hi, 127) - ofs, under_thr = max(lo, -128) - ofs |
| 0x2A/0x2B | clamp_vals_a, clamp_vals_b | W | {clip8(hi) [15:8], clip8(lo) [7:0]}: the FPGA outputs over_val when pad > over_thr, under_val when pad < under_thr, else pad + ofs (two compares per sample; `fpga/scope/frontend.py`) |
| 0x2C/0x2D | gain_a, gain_b | W | gain per lane |
| 0x2E/0x2F | gnd_pos_a, gnd_pos_b | W | GND value per lane |
| 0x30 | cmd_force | S | force a trigger; ignored in auto sweep |
| 0x31, 0x35, 0x36, 0x37, 0x38 | trig_source, trig_hi_ch1, trig_lo_ch1, trig_hi_ch2, trig_lo_ch2 | W | trigger source: 0 = CH1, 1 = CH2 (docs/33) |
| 0x32 | trig_slope | W | trigger slope: 0 = rising, 1 = falling; for the types with a zone (runt, slope, window, pulse width) a rising slope has the high zone as active, a falling slope the low zone |
| 0x33 | trig_sweep | W | sweep: 0 = auto (a record starts after the auto timeout without an event), 1 = normal, 2 = single (the recorder holds after one record); 3 acts as normal |
| 0x34 | trig_level_mode | W | level mode: 0 = absolute levels, 1 = levels relative to the running mean of the source (trig_mean_ch1 / trig_mean_ch2); 2 and 3 act as 0 |
| 0x39/0x3A | trig_time_lo, trig_time_hi | W | 32-bit time of types 1 / 2 / 4 (trig_type) in clocks of 8 ns (COMMIT: the write of trig_time_hi changes both words; trig_time_lo waits in the facade); type 6: the bit period in clocks (async, 16 .. 2^20 - 1); I2C and SPI do not use it |
| 0x3B/0x3C | trig_holdoff_lo, trig_holdoff_hi | W | 32-bit holdoff in clocks of 8 ns (COMMIT: the write of trig_holdoff_hi changes both words; trig_holdoff_lo waits in the facade): a real (not forced) event fires H + 2 clocks after the last real event or later (H = this value); 0 = off (2 clocks are the shortest re-arm) |
| 0x3D/0x3E | trig_mean_ch1, trig_mean_ch2 | R | running mean per channel over 2^25 clocks, over 2^22 clocks for 0.4 s after a change of the front end (docs/developer/33-trigger.md), signed 16 bit = ADC codes * 256 (8 integer + 8 fractional bits; the high byte = the floor of the mean in codes) |
| 0x3F | trig_type | W | [2:0] trigger type: 0 edge, 1 pulse width (ends at the edge back to idle), 2 timeout (idle longer than the time), 3 runt (mid zone entered from idle returns to idle, depth >= 4 codes past the idle-side threshold, mid >= 2 clocks; shallower runts do not fire), 4 slope (idle -> active through mid), 5 window (rising: enters high or low; falling: enters mid), 6 serial pattern (rows ser_pattern_0, ser_mask_0 and ser_cfg), 7 reserved: no signal event; [3] condition of types 1 / 4: 0 = longer than the time, 1 = shorter (docs/33); [4] type 0 only: the edge fires only while the other channel has the level of [5] (0 = high, 1 = low; its own hi / lo rows; no effect in SINGLE); levels hi / lo of the source; relative levels saturate to -128..127 for every type; runt depth limits: thr_lo + 4 / thr_hi - 4; the qualified event restarts the auto timeout (status bit 2, trig_seen). Write time / holdoff first, type last |
| 0x40-0x43 | ser_pattern_0..3 | W | serial trigger (type 6) pattern, 64 bits, low word first: sample i of a frame of N lands at bit N - 1 - i (docs/developer/33-trigger.md, section Serial pattern trigger). Live, not staged: each word reaches the trigger with its own write, so a frame that ends between two words compares with a mix; write all four words before trig_type selects type 6 |
| 0x44-0x47 | ser_mask_0..3 | W | serial trigger compare mask, 64 bits, low word first: a frame hits iff (samples ^ ser_pattern) & ser_mask == 0. Live like ser_pattern. The mask must be 0 above bit N - 1 (the firmware keeps this): else samples of older frames take part in the compare |
| 0x48 | ser_cfg | W | serial trigger config: [5:0] N - 1 samples (N = 2 .. 64), [7:6] mode 0 async / 1 I2C / 2 SPI (modes 1 / 2: the other channel is the clock, DUAL only), [8] SPI clock edge (1 = falling), [12:9] idle count K (bit cells unchanged before a start, mode 0; SPI starts after a pause of the clock: more than 4 measured clock periods, or 8.4 ms since its last edge or the write), [14:13] framing (async only): 0 plain, 1 CAN (stuff bits skipped, a stuff error drops the frame, every start edge restarts the bit grid, idle count K = 6 instead of [12:9]), 2 UART byte pair (N = 2 F: waits for a start edge after each byte of F bits, compares the latest two bytes at each byte end); trig_time >= 16 for every async frame (plain, CAN, UART pair), not used by I2C and SPI; a write drops a running frame (docs/developer/33-trigger.md, section Serial pattern trigger) |
| 0x50 | win_offset | W | first window sample minus trigger sample, in samples per channel, two's complement, modulo the ring. Trigger sample = take_ref (DUAL), 2 x take_ref + lane (SINGLE), 2 x take_ref (PEAK). The rows win_offset, zip_m1 and win_words are copied at a take and at a re-window (docs/developer/47-record-contract.md, section Window and FIFO) |
| 0x51 | zip_m1 | W | 0: samples as they are; else each group of zip_m1 + 1 samples gives its maximum, then its minimum |
| 0x52 | win_words | W | window length in FIFO words, 1 .. 32768. Used for take_ready only, which waits for min(win_words, 1000) words; the fetch goes on round the ring |
| 0x53 | seg_sel | W | ring of a held sequence: the ring that a take gets (it waits while seg_sel >= seg_count), and the ring of the time in seg_time_lo, seg_time_mid and seg_time_hi |
| 0x54-0x56 | seg_time_lo, seg_time_mid, seg_time_hi | R | 40 bits in core clocks (8 ns): trigger of ring 0 to trigger of ring seg_sel; 0 while seg_sel >= seg_count. All three rows show the moment of the last write of seg_sel: write seg_sel (the same value, too), then read. No take is needed |
| 0x58 | cmd_take | S | give the ring back, if one is taken, and take a record: with roll the one in flight, else the next or the unread one, in a hold the newest (sequence: ring seg_sel). It waits until there is one; take_ready then rises |
| 0x59 | cmd_release | S | give the ring back or withdraw the take; take_ready 0, FIFO empty |
| 0x5A | take_len | R | elements of the taken record, 1 .. 32768. take_len, take_start and take_ref are valid from take_ready on and keep their values until the next record is granted; for a roll record they are the snapshot of the grant |
| 0x5B | cmd_rewindow | S | place the window again on the taken record with win_offset, zip_m1 and win_words as they are now: take_ready falls, the FIFO is emptied, take_ready rises. Without a taken record: nothing |
| 0x5C | take_start | R | position of the oldest element in the ring |
| 0x5D | take_ref | R | [14:0] position of the trigger element in the ring; without a trigger the position after the newest element. [15] take_triggered |
| 0x5E | record_fifo | Q | window words, oldest first, low byte first: (CH1, CH2), SINGLE (sample n, sample n + 1); with zip (maximum CH1, maximum CH2), then (minimum CH1, minimum CH2), SINGLE (maximum, minimum). A read of the empty FIFO sets the event fifo_underrun |
| 0x60-0x64 | shot_strobe, shot_addr_lo, shot_addr_hi, shot_fifo, shot_ready | S, W, W, Q, R | screenshot read-back (a product function): strobe, pixel address lo/hi (17 bits: lo word, hi bit 0), FIFO, ready |
| 0x68 | span_ptr | P | {lane [11:9], column [8:0]}, columns 0..299: lanes 0..2 = live traces (back buffer), lanes 3..6 = REF slots 0..3 (one buffer, no swap); each data word then column + 1, column 299 -> column 0 of the next lane (0 -> 1 -> 2 -> 0, 3 -> 4 -> 5 -> 6 -> 3); a column > 299, lane 7 or any of the bits [15:12] sets the event stream_overrun. Lane 2 is empty at power-up and drawn under CH2 and over REF in the colour of palette_10 |
| 0x69 | span_data | T | {top, bottom} signed bytes, y = +up from the centre row, all lanes alike; empty = (top -128, bottom 127) (`mcu/fpgamap/src/span_port.rs`), the power-up content of every lane. Lanes 0..2: the back buffer holds the frame before last: write all 300 columns of all three lanes per frame; words written while span_pending = 1 land in the buffer waiting to be shown. Lanes 3..6: a word shows at once, clear the slot's ref_show bit first |
| 0x6A | cmd_span_swap | S | back buffer of the live lanes 0..2 shown from the next frame start, one swap for all three (status span_pending until then); sets the event span_swap; ignored while span_pending = 1 |
| 0x73, 0x7D | ref_show, progress | W | REF slots shown (bit n = slot n), progress bar |
| 0x80-0x83 | gen_on, gen_output, gen_band_word, gen_band_ref | W | generator on, output relay (1 = connected, power-up 0 = off), band PWMs (docs/42) |
| 0x84-0x86 | gen_phase_lo, gen_phase_mid, gen_phase_hi | W | 40-bit phase step per DAC clock, hi = [7:0]; the apply command takes the three words together; the MCU writes f x 2^40 / 125 MHz (step 114 uHz); table index = top 13 bits (`fpga/scope/gen_core.py` PHASE_BITS) |
| 0x87 | gen_mode | W | generator mode (power-up 0 = plain playback): [0] burst, [1] manual trigger (0 = a burst every gen_burst_period), [4:2] noise_lvl (0 = off; level k adds a pseudo-random noise of about +-510 x 2^(k-7) DAC codes: the 4 bytes of each new 32-bit word of one 65-bit LFSR summed, centred and shifted right by 7 - k (a bell, sigma 148 x 2^(k-7) codes, no saturation of its own; the DAC code clamps at 0 / 16383)). Burst: idle holds the phase at 0 (table point 0), a start plays gen_burst_count full cycles, then phase 0 and idle; a start while running is ignored; the apply command returns to idle (`fpga/scope/gen_core.py` Timebase). [5] ramp: 1 = phase step and gain follow the slope table (gen_slope), 0 = they stay at gen_phase and gen_gain |
| 0x88, 0x8F | gen_gain, gen_offset | W | gain: unsigned 16 bit, 65536 = 1.0 (gen_gain); gen_offset: signed 14 bit, in DAC codes. Output code = clamp(((wave - 8192) x gen_gain) >> 16 + 8192 + gen_offset, 0, 16383), wave = the table sample (0..16383); the noise of gen_mode is added before the clamp |
| 0x89 | gen_jump | W | [3] clean jump, [2:0] step position 0..7 in the segment; one-shot: applies to the next gen_data write only, then 0 |
| 0x8A | gen_burst_count | W | burst length in full table cycles 1..65535 (0 = no burst: the gate stays idle) |
| 0x8B/0x8C | gen_burst_period_lo, gen_burst_period_hi | W | burst repeat reload value = period in DAC clocks - 1 (a burst starts every value + 1 clocks, 8 ns .. 34 s; 0 = every clock), the high word is gen_burst_period_hi; the apply command takes both words together; with gen_mode bit 1 (manual) = 0 a burst starts every period |
| 0x8D | cmd_gen_restart | S | table restart: the next gen_data word is point 0, the next gen_slope word is word 0 of segment 0 |
| 0x8E | gen_data | T | point code 0..16383 at the point address, then address + 1 (wraps at 1024). The generator only plays this table: the MCU uploads every waveform shape as 1024 points plus jump information; before the first upload the output is the mid code |
| 0xA0 | ch_enable | W | [0] CH1, [1] CH2 |
| 0xA1/0xA2 | fe_ch1, fe_ch2 | W | [1:0] coupling (2 = GND, 1 = DC, 0 = AC: the firmware maps the channel setting 0/1/2 = DC/AC/Ground to code 1/0/2; DC and AC confirmed on the unit by the read-back of `:CH1:COUPling?` and the measured offset), [2] attenuator relay, [3] bandwidth limit, [6:4] gain code; packed because the firmware always writes a channel's front end at once and all fields apply immediately (docs/40). HYPOTHESIS: each row reaches the relays of its own channel (docs/reverse-engineering/09-fpga-pinout.md, section Control outputs); a change of one row that moves the signal of that channel alone would prove it |
| 0xA3/0xA4 | offset_ch1, offset_ch2 | W | offset DAC PWM high count |
| 0xA5 | dmm_aux | W | [0] DMM power, [1] DMM pattern line (docs/developer/40-fectl.md, section Contract) |
| 0xA6 | buzzer | W | [0] 2 kHz tone |
| 0xA8 | cmd_gen_apply | S | generator apply: gen_on, phase step, mode, gain, offset, burst count and period and the gen_ramp rows take effect together in one DAC clock; the burst gate goes idle, the ramp starts at segment 0. Word bit 0: 1 = the phase restarts, 0 = it runs on. The MCU writes the rows first, then this command (gen_output and the band PWM rows act at once, without it) |
| 0xA9 | cmd_gen_burst | S | burst trigger: starts one burst with gen_mode [1:0] = 3; ignored while a burst runs and in every other mode |
| 0xAA | gen_slope | T | slope table of the ramp: 4 words per segment, up to 128 segments, address + 1 after each word: step slope [15:0], step slope [31:16], gain slope [7:0] in the high and step slope [39:32] in the low byte, gain slope [23:8]. Step slope = signed, 1/256 of a gen_phase unit per tick; gain slope = signed, 1/4096 of a gen_gain unit per tick. Written only while the applied ramp bit is 0 |
| 0xAB | gen_ramp_clocks | W | ramp: DAC clocks per tick - 1. The firmware writes 7..65535; the FPGA takes any value and does not check it: with 1 to 5 the tick comes before the next phase step and gain are ready, with 0 it comes after 65537 clocks. At a tick phase step and gain change in one clock by the slopes of the segment. One pass of the table = clocks per tick x ticks per segment x segments; then phase step and gain are gen_phase and gen_gain again and the table starts over, the phase runs on |
| 0xAC | gen_ramp_ticks | W | ramp: ticks per segment - 1 |
| 0xAE | gen_ramp_last | W | ramp: number of the last segment (segments - 1) |
| 0xB0/0xB1 | cap_phase, cmd_cap_phase | W, S | absolute PLL capture phase and the strobe that moves it there (docs/43); the fw stores the settled phase keyed on image_id + build + image_kind, a key mismatch or an old record scans (mcu/settings) |
| 0xB9 | sleep | W | sleep: bit 0 holds the ADC clock pads (adc_clk0 / adc_clk1) low, bit 1 the DAC clock pad low; a write of 0 restores both. A settings register like the others (taken by the pad layer pads.py): the core clock never stops, so the write that wakes is taken like any other write (none is while a PLL is unlocked); bit 2 (core clock stop) is not built (no global-buffer CE timing / sim model in the toolchain); write-only, reads 0 |
| 0xD0 | xy_on | W | [0] XY display; xy has its own reader on the record (both channels, whole record), no window registers |
| 0xD1-0xD6 | xy_off_ch1, xy_scale_ch1, xy_pos_ch1, xy_off_ch2, xy_scale_ch2, xy_pos_ch2 | W | XY mapping, same y model as the trace render (docs/38) |
| 0xF0 | cmd_stats_snap | S | latches all stats rows of both channels at once (one counter window for both); the reads themselves have no side effect |
| 0xF2-0xF5 | events_lo_ch1, events_hi_ch1, ticks_lo_ch1, ticks_hi_ch1 | R | stats rows (docs/37); ticks_hi [10:0] = ticks, [14:11] = latches, the count of latched pairs modulo 16; rows read the last snapshot, 0 before the first strobe |
| 0xF6-0xF9 | events_lo_ch2, events_hi_ch2, ticks_lo_ch2, ticks_hi_ch2 | R | as the rows of CH1; rows read the last snapshot, 0 before the first strobe |
| 0xFA/0xFB | extremes_ch1, extremes_ch2 | R | signal extremes of the last finished level block of 268 ms (docs/37): [15:8] maximum, [7:0] minimum, signed codes; a block without a sample reads 0. Rows read the last snapshot, 0 before the first strobe |
| 0xFC | display_word | W | one frame on the serial bus of the display controller: [14:8] address, [7:0] value; 55 us per frame. Nothing is sent for a word with [15] = 1 or an address 0x60 to 0x7F, or while a frame runs (docs/developer/40-fectl.md) |
<!-- regmap_v3 table blocks end -->

Generator modulation rows: 0x87 gen_mode, 0x8A gen_burst_count, 0x8B / 0x8C gen_burst_period lo / hi are
plain W rows (no APPLY, no strobe); power-up 0 = plain playback bit for bit. The MCU writes
them in any order; cmd_gen_apply takes them all in one DAC clock, with the 40-bit phase step 0x84-0x86 (docs/42, section Settings;
docs/developer/29-generator-design.md, section Phase step). The generator window 0x80-0x8F is fully used (no free address).

Display setup bus: 0xFC display_word is a stream row, each write is one frame to the display controller (docs/40, section Display setup
bus). It has no read row and no busy bit: a write during a frame is lost, so the MCU leaves at least 5 ms between two words. It writes the row
only at the start, and only with `map_rev` 4.3 or later.

Trace render, measure and FFT are MCU work (section image_kind); their FPGA modules, testbenches and store / recorder / compose
plumbing are gone.

## 5. (removed)

## 6. (removed)

## 7. Revision history

`map_rev` (row 0x04) = [15:8] major (an address or a meaning changed), [7:0] minor (rows added). The revisions 2 to 12 below are
from before this split, on image ID 0x53C3, a plain count with the addresses of their time; the image check (section Base ABI) says which values the firmware supports. Revision 1 is the first
v3 table (no history kept). The current value is `MAP_REV` in `fpga/common/regtypes.py`; the last revision below must equal
it.

| map_rev | change |
|---|---|
| 2 | row 0x5A take_len added |
| 3 | 0x1A = 0 in the sample domain means 65536 samples; packed SINGLE at a divider |
| 4 | row 0x5B cmd_rewindow added: one record per shadow run |
| 5 | row 0x5C take_short added; a stop request ends a deep record as far as it was written |
| 6 | a record is deep only when it does not fit one slot (row 0x1A: DUAL 16384, SINGLE 32768 and PEAK 16384 are slot records) |
| 7 | stats extremes rows 0xF0-0xF3 / 0xF8-0xFB and status [5] gen_complete removed (no reader) |
| 8 | segmented memory: rows 0x1B seg_log2, 0x1C seg_count, 0x53 seg_sel, 0x54-0x56 seg_time; caps [7] segments |
| 9 | hi-res: row 0x23 [4:1] hires_log2; caps [13] hires |
| 10 | serial pattern trigger: row 0x3F type 6, rows 0xAE ser_pattern, 0xAF ser_mask, 0xCE ser_cfg; caps [14] trig_serial |
| 11 | third trace span lane: row 0x68 span_ptr {lane [10:9], column [8:0]}, lane 2 drawn under CH2 and over REF in the colour of palette_10 (0xCA); caps [0] span3. The same image puts the SINGLE trigger sample at one read-out window index for both pair samples (no register, no caps bit): an image of `map_rev` <= 10 has the lane-blind window; trig_lane rides the record info and the segment table entry (docs/47 sections 3 and 7.3) |
| 12 | serial engine row 0x90 ser_cfg2: [9] resync, [10] slide; no caps bit was free, the MCU gates both on `map_rev` >= 12 |
| 1.0 | image ID 0x53C4: address [7:4] names the owner of a row (section Windows), every wide value low word first. Serial trigger rows to 0x40-0x48 / 0x4B, front-end control to 0xA0-0xA6, screenshot read-back to 0x60-0x65, XY to 0xD0-0xD6, capture phase to 0xB0 / 0xB1, statistics to 0xF0 and 0xF2-0xF9; unit test rows: layout revision to 0x90, TDC to 0xD8-0xDF, a pin experiment to 0xE0-0xE9 (removed later). The base rows (section Base ABI) stay. Row 0x05 is image_kind instead of the caps word with one bit per feature: every image has every product function |
| 2.0 | meanings of rows changed. Trace spans: row 0x68 span_ptr lane [11:9] (lanes 4..7 = REF slots 0..3, y + 128), the separate REF pointer, data and window rows 0x70, 0x72 and 0x74-0x7B are gone. Serial trigger: row 0x4B ser_cfg2 = [1:0] N - 1 bits [5:4] and [3:2] framing (0 plain, 1 CAN, 2 UART byte pair; destuff, seg, resync and slide are gone, N = 2 .. 64). Generator: row 0x87 gen_mode = [0] burst, [1] manual trigger, [2] reserved, [5:3] noise_lvl (keep-phase and trigger-toggle bits gone); a changed setting no longer restarts the phase or a burst by itself: commands 0xA8 cmd_gen_apply (word bit 0 = restart the phase) and 0xA9 cmd_gen_burst added |
| 3.0 | addresses and meanings changed. Serial trigger: one config row, 0x48 ser_cfg = [5:0] N - 1, [7:6] mode, [8] SPI clock edge, [12:9] idle count K, [14:13] framing; row 0x4B is gone. Pattern and mask are one 64-bit value each: the rows are named ser_pattern_0..3 and ser_mask_0..3, the addresses 0x40-0x47 stay. Generator: 0x87 gen_mode [4:2] = noise_lvl (the reserved bit is gone); 0x8D is the command cmd_gen_restart. Status 0x0E: trig_seen = [2] only, [3] reads 0. Row 0x7C grid_solid is gone: the graticule is always dots. Screenshot: shot_start is 17 bits (0x61 low word, 0x62 bit 0 = start bit 16), the row 0x65 shot_enable is gone: a strobe always captures. Trace port: one signed span format in every lane (the REF byte bias of 128 is gone), lanes 0..2 live, 3..6 REF slots 0..3, lane 7 is an overrun. Records (47-record-contract.md): 0x13 roll, 0x16 pre, 0x18 post (exact, 15 bits), 0x1A sequence, 0x1B ring_log2; 0x50 win_offset, 0x51 zip_m1, 0x52 win_words, 0x5C take_start, 0x5D take_ref / take_triggered, one FIFO row 0x5E record_fifo, event [1] record_ready; 0x17, 0x19 and 0x5F are gone |
| 4.0 | a meaning changed. Serial trigger, SPI mode: a frame starts at the first selected clock edge after a pause of more than 4 measured clock periods, also inside a frame; ser_cfg [12:9] (idle count K) and trig_time (0x39 / 0x3A) have no effect in this mode |
| 4.1 | rows added: the generator's ramp, 0xAA gen_slope, 0xAB gen_ramp_clocks, 0xAC gen_ramp_ticks, 0xAE gen_ramp_last, and gen_mode [5] ramp (docs/42, section Ramp) |
| 4.2 | bits added: level qualifier of the edge trigger, 0x3F trig_type [4] on, [5] wanted level of the other channel (docs/33, section Level qualifier) |
| 4.3 | row added: 0xFC display_word, one frame on the serial bus of the display controller (docs/40) |
| 4.4 | rows added: 0xFA extremes_ch1, 0xFB extremes_ch2, signal extremes of the last finished level block (docs/37) |
| 4.5 | bits added: 0xF5 ticks_hi_ch1 and 0xF9 ticks_hi_ch2 [14:11] latches, the count of latched counter pairs modulo 16 (docs/37) |
