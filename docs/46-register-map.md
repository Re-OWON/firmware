# 46 - FPGA register map (interface v3)

The register interface between the MCU firmware and the FPGA: every address the MCU writes or reads over the EXMC bus,
its kind, width and meaning. The current interface is called **interface v3** (image ID 0x53C4, `map_rev` 1.0 = 0x0100). Earlier
map generations existed during development; they are described in
[history/46-register-map-v1-v2.md](history/46-register-map-v1-v2.md) only.

**Frozen (P1, S3 exit 2026-12-14, S3-IMPL-g D47):** interface v3 `map_rev` 10 as flashed in the product image d8prod
(build 1a7c, caps 0x68F0). A change after this point is a new `map_rev` with its own Fable review (map_rev 11: NEXT-IMAGE D2, third span lane, caps 0x68F1).

- **Data source:** `fpga/hds307s/regmap_v3.py` defines the map (addresses, names, kinds, widths, windows, caps / status /
  event bits, COMMIT groups, APPLY rows). The tables of §1-§4 are generated from it (row notes = its `DOC_*` data,
  caps words = `IMAGE_CAPS`): `python3 -I fpga/hds307s/regmap_v3.py --write-docs` rewrites them, and the plain run
  (`check()` + docs compare) fails when they are stale; edit the notes there, not here. The prose is hand-written.
- **Implemented by:** `fpga/hds307s/facade.py` (bus decode, commands, write streams, read mux),
  `fpga/hds307s/pads.py` (0x49 ready, 0x4A lock lost, 0xBE image ID), `fpga/hds307s/testbank.py` (unit test bank, test and unit
  images), the owner blocks per window.
  MCU side: crate `regs` (`fpgamap::regs`), generated from `regmap_v3.py` at build time (`mcu/regs/build.rs` -> `gen_regs.py`).
- **Verified by:** `fpga/verify/facade/` (`tb_v3.py` per-row testbench + `v3_damage.py` injected faults),
  `fpga/verify/v3stim/` (register-stimulus replay on the whole design), `fpga/verify/chip/` (chip testbench writes by v3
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
- **COMMIT groups** (`regmap_v3.COMMIT`: 0x16/0x17, 0x18/0x19, 0x20/0x21, 0x84/0x85/0x86): a quantity wider than 16 bits
  is written low word first; the low words are staged, and the write of the highest word commits all words in one clock,
  so the block never sees a half-written value. A low word waits in the facade for as long as it takes; words of other
  rows may be written in between.
- **APPLY rows** (`regmap_v3.APPLY`: 0x13, 0x16-0x1A, 0x20-0x23): acquisition settings land in a facade pending copy and
  reach the blocks only at an apply event = a record-start bus write (`regmap_v3.APPLY_EVENTS`: any write to 0x10, 0x12
  run 0 -> 1, 0x14 stop release 1 -> 0). The pending copies land on the same clock edge as the facade's record-start
  command (`cmd.record_start`, one clock per such write; the recorder restarts on it) and as the new run / stop value,
  so no record starts with half-old settings. A COMMIT group inside APPLY waits like every APPLY row: both words are
  written before the record start.
- **Image check:** the firmware enables scope features only when 0xBE reads 0x53C4 (`mcu/fpgamap/src/image.rs`
  `scope_image`); later compatible revisions change `map_rev` (0x04) only. The firmware supports exactly one `map_rev`;
  on any other value it uses the base ABI (§1) only. A row that no firmware code reads does not change `map_rev`: row
  0x4A `pll_lock_lost` was added to `map_rev` 12 that way, and an image without it reads 0 there.

Kinds used in the tables: **W** settings word, **S** strobe (command), **R** read without side effect, **T** write-stream
data (stored at its pointer, then pointer + 1), **P** stream pointer, **Q** read stream (FIFO pop), **E** events (read;
writing 1 clears that bit).

## 1. Base ABI

Answered by every v3 image (product, test and reduced images alike) and frozen: a later map revision keeps these rows.
Every other row follows one rule (`regmap_v3` CAPS, X9-TESTFLAG, RULES Q-D6 / P10): a row with a caps name
(`regmap_v3.ROW_CAPS` / `TEST_ROWS`) exists only in an image whose caps word (0x05) has that bit; an absent row reads 0
and ignores writes, and its logic is not built. The debug rows (page 1 0x91-0x9F)
are therefore in the test and unit images only, never in the product image.
<!-- regmap_v3 table base (generated from fpga/hds307s/regmap_v3.py: python3 -I fpga/hds307s/regmap_v3.py --write-docs; do not edit) -->
| addr | name | kind | note |
|---|---|---|---|
| 0x01 | overlay_data | T | next overlay word at overlay_ptr, then pointer + 1 (wraps 19199 -> 0) |
| 0x03 | overlay_ptr | P | word address 0..19199 of the next 0x01 word, so the MCU can upload a changed band of the screen alone; values > 19199 are outside the contract |
| 0x04 | map_rev | R | 0x0100 = the revision of this table, [15:8] major, [7:0] minor; the history of the revisions is in the section Revision history |
| 0x05 | caps | R | one bit per optional block / row group (§3) + [15] test flag; the image values are in the §3 table (computed from IMAGE_CAPS + TEST_FLAG_CAPS) |
| 0x06 | build | R | first 4 hex digits of the git commit the image was built from |
| 0x49 | fpga_ready | R | bit 0 = both PLLs are locked, else 0; answered on the strobe path (the firmware polls it at boot and after a reload, with a time limit) |
| 0x4A | pll_lock_lost | R | bit 0 = a PLL lock was lost since the start of PLL0 (clocks.py); stays 1 until the FPGA is loaded again; also 1 when PLL0 was started by the time limit because PLL3 never reported lock. A PLL0 that never locks does not set it (0x49 stays 0). Answered on the strobe path; an image without this row reads 0 |
| 0xAD | backlight | W | backlight PWM duty |
| 0xBE | image_id | R | reads 0x53C4; writing key 0xD007 twice, then 0, reboots the FPGA into slot A, key 0xD00B -> slot B (console `RELOAD B`): a key selects its slot, the key of the selected slot fires, any other value releases; while the trigger runs, a key of the other slot only releases it (multiboot, docs/43, docs/18) |
| 0xC0, 0xC1, 0xC2, 0xC3, 0xC4, 0xC5, 0xC6, 0xC7, 0xC8, 0xC9, 0xCB, 0xCC, 0xCD | palette_0, palette_1, palette_2, palette_3, palette_4, palette_5, palette_6, palette_7, palette_8, palette_9, palette_11, palette_12, palette_13 | W | overlay palette |
| 0xCA | palette_10 | W | overlay palette (frame code 13); the same register is the colour of trace span lane 2 (caps [0] span3, map_rev 11) |
<!-- regmap_v3 table base end -->
0xB9 is the sleep row (caps bit 1, a settings row the pad layer takes); the screenshot read-back 0x60-0x65 is a debug row (§2, caps bit 11), not base ABI. 0x49, 0x4A and
0xBE answer in every image, also without the unit test bank (Q-D6; chip tb product rows).

## 2. Windows

One owner block per window, contiguous (`regmap_v3.WINDOWS`).
<!-- regmap_v3 table windows (generated from fpga/hds307s/regmap_v3.py: python3 -I fpga/hds307s/regmap_v3.py --write-docs; do not edit) -->
| window | owner | content |
|---|---|---|
| 0x00-0x0F | facade | base ABI rows above + 0x0E status, 0x0F events |
| 0x10-0x1F | recorder | arm, run, scan, stop, run/hold, pre/post trigger lengths, depth |
| 0x20-0x2F | frontend | sample rate, interleave, peak, front-end arithmetic per ADC lane |
| 0x30-0x4F | trigger | force, source, slope, sweep, level mode, levels, running means; serial pattern trigger 0x40-0x48, 0x4B (the base rows 0x49 / 0x4A between them are answered by pads.py) |
| 0x50-0x5F | readout | take window, take / release, FIFOs |
| 0x60-0x7F | compose | screenshot read-back 0x60-0x65 (caps [11]); trace span layers 0x68-0x6F; REF layers, grid, progress 0x70-0x7F; palette 0xC0-0xCD (base rows) |
| 0x80-0x8F | gen |  |
| 0x90-0x9F | unit_page1 | unit test bank: layout revision 0x90 (caps [8]), page 1 0x91-0x9F (test-flag and unit images, docs/44, caps [12]) |
| 0xA0-0xAF | fectl | channel enables, relays and gain, offset PWMs, DMM aux lines, buzzer; base row 0xAD backlight |
| 0xB0-0xBF | pads | capture phase (clocks.py), sleep, base row 0xBE image ID |
| 0xC0-0xCF | compose | screenshot read-back 0x60-0x65 (caps [11]); trace span layers 0x68-0x6F; REF layers, grid, progress 0x70-0x7F; palette 0xC0-0xCD (base rows) |
| 0xD0-0xD7 | xy | XY plot |
| 0xD8-0xDF | unit_tdc | unit test TDC rows (docs/44, `regmap_v3.TEST_ROWS`, caps [8]) |
| 0xE0-0xEF | unit_probe | unit test pull probe rows 0xE0-0xE9 (docs/44, caps [9]) |
| 0xF0-0xFF | stats | snapshot strobe + per-channel rows |
<!-- regmap_v3 table windows end -->
Free inside their windows: 0x4C-0x4F, 0x66, 0x67, 0xA7-0xAC, 0xAE, 0xAF, 0xB2-0xB8, 0xBA-0xBD, 0xBF, 0xCE, 0xCF, 0xD7,
0xEA-0xEF, 0xF1, 0xFA-0xFF.

## 3. caps (0x05), status (0x0E), events (0x0F)

**caps:** [0] span3 (NEXT-IMAGE D2, map_rev 11: third trace span lane, row 0x68 lane [10:9], palette_10 colour), [1] sleep (NI10-F1: sleep row 0xB9, pads.py), [2] acq_lp (NI10 D5: row 0x23 [7:5] acquire low-pass k), [3] trig_serial2 (NI10-F4: serial engine v2 rows 0x4B / 0x41-0x43 / 0x45-0x47, docs/33 §2.2), [4] xy, [5] trigger types (rows 0x39-0x3C, 0x3F act; S4-4), [6] gen_mod
(S4-5: generator burst gate and keep phase, rows 0x87 gen_mode, 0x8A gen_burst_count, 0x8B / 0x8C gen_burst_period lo / hi;
docs/42 §3), [7] segments (S4-6: rows 0x1B / 0x1C / 0x53-0x56), [8] unit test TDC rows 0x90, 0xD8-0xDF, [9] pull probe rows
0xE0-0xE9, [10] free, [11] screenshot buffer 0x60-0x65, [12] unit test bank page 1 0x91-0x9F
(clock counters, PLL locks, phase-step counts, BRAM probe; the core timebase counters behind it stay in every image,
docs/44), [13] hires (S4-7: row 0x23 [4:1] hires_log2, docs/32 §2), [14] trig_serial (S4-8: serial pattern trigger rows
0x40 / 0x44 / 0x48), [15] test flag (`regmap_v3.CAPS`). A row with a caps name exists only with its bit (§1).
<!-- regmap_v3 table images (generated from fpga/hds307s/regmap_v3.py: python3 -I fpga/hds307s/regmap_v3.py --write-docs; do not edit) -->
| image | build | caps | rows beyond the always-present ones |
|---|---|---|---|
| product | default | 0x68FF = [14] [13] [11] [7] [6] [5] [4] [3] [2] [1] [0] | screenshot read-back 0x60-0x65 (no other debug row) |
| test flag | `HDS_TEST_FLAG=1` | 0xF8FF = [15] [14] [13] [12] [11] [7] [6] [5] [4] [3] [2] [1] [0] | page 1, screenshot read-back |
| unit test (docs/44) | `HDS_REDUCED=1` | 0x7BFF = [14] [13] [12] [11] [9] [8] [7] [6] [5] [4] [3] [2] [1] [0] | product + page 1, TDC, pull probe |
<!-- regmap_v3 table images end -->
The caps word is read once per image load. A firmware that needs a row group whose caps bit is missing refuses cleanly:
for generator modulation (rows 0x87, 0x8A-0x8C, bit [6]) the Mod row shows "Needs image" and SCPI answers -241
(`fpgamap::image::has_row`); the rows read 0 and ignore writes, so an older image stays plain playback. A caps bit added
with its rows does not change `map_rev`. Segmented memory (bit [7], `map_rev` 8) is the exception: its rows 0x1B, 0x1C and
0x53-0x56 carry no caps name (an APPLY row is never caps-gated), so `map_rev` 8 is the compatibility gate, and the
firmware supports exactly one `map_rev`. The caps words of the three images are in the table above (computed from
`IMAGE_CAPS` and `TEST_FLAG_CAPS`); the test flag [15] is in the test-flag image only, the unit test image has none. The
MCU reads the word once per image load and refuses the screenshot read-back paths without [11]
(`fpgamap::image::has_row`). Every bit named above is set by at least one image; bit [10] is free.

**Known limits (NEXT-STAGE D5, 2026-12-14):** (a) the `map_rev` refusal (firmware boots on an image whose ID/`map_rev` differ
from the one it supports and keeps the FPGA paths off) is proven host-only (`fpgamap` image tests); no non-v3 image is loaded
into slot B on the unit, so it has no unit observation (S3F-UNIT). (b) the reference-slot note 'No waveform saved' is proven
host-only (V2165): every unit slot R1-R4 holds a stored wave and the firmware has no clear, and Factory reset keeps them (B32,
run work/main/s3_exit_run_1214_1239.log: REF? still lists R2), so an empty slot is not reachable on the unit (8.5-GATE B33).

**status** (R, no side effect): [0] stopped, [1] done_any = a finished record exists, [3:2] trigger wait state (= the source channel's enable while a
qualified trigger event came within the auto timeout; CHANGE S4-4 D4: the qualified event of the trigger type, row
0x3F, restarts that timeout and the auto tick, not the raw edge; type 0 unchanged), [4] take
ready, [5] removed in map_rev 7 (read 0; was the generator table complete flag, which had no MCU reader: the
generator still gates its output on it internally, the mid code until point 1023 was written, docs/42 §1), [6] span swap requested (0x6A), not yet taken at a frame start.

**events** (R; write 1 clears the bit): [0] record done, [2] span swap taken (frame start), [3] FIFO
underrun (a read that returns no valid element: an empty FIFO, or its valid dropped during the read), [4] stream overrun = a pointer row written with a value beyond its stream
(overlay_ptr > 19199, ref_ptr > 1199, span_ptr column > 299); wraps by data words never set it; the generator sets
none (its 10-bit pointer = the table size). [1] and [5] to [15] read 0.

## 4. Block windows

<!-- regmap_v3 table blocks (generated from fpga/hds307s/regmap_v3.py: python3 -I fpga/hds307s/regmap_v3.py --write-docs; do not edit) -->
| addr | name | kind | meaning |
|---|---|---|---|
| 0x10 | cmd_arm | S | start a record (APPLY event, §0). Always restarts the record, also a filling roll record; in hold (run 0) it starts nothing. No record start in the restart clock nor while a deep-memory mode change is pending. Ends the read-out: take_ready 0, a waiting take cancelled; read on after a new take |
| 0x12 | run | W | [0] 1 run, 0 hold (level only; APPLY event on 0 -> 1) |
| 0x13 | scan | W | [0] roll / scan mode (APPLY row); a take then gets the FILLING record, whose window points before take_len (0x5A) are not record data |
| 0x14 | stop_req | W | [0] 1 = stop request (RUN/STOP key), 0 = release (APPLY event on 1 -> 0). A deep record (one store) in flight ends at the request as DONE as far as written (take_short 0x5C; none written yet: no record), status [0] stopped <= 16 clocks later (map_rev 5); a slot record without its trigger is dropped (AUTO: ends), a triggered one finishes; a scan record freezes |
| 0x15 | cmd_run_hold | S | run / hold event; the firmware writes `run`, then this strobe. The readout holds while run = 0 or a finished SINGLE record is held. Ends the read-out: take_ready 0, a waiting take cancelled; read on after a new take |
| 0x16/0x17 | pre_len_lo, pre_len_hi | W | 32-bit pre-trigger length (COMMIT group). MCU: N/2 + 15 + split (`Acq::split`: 0 inside the window's pan range, the h-pos excess beyond it) |
| 0x18/0x19 | post_len_lo, post_len_hi | W | 32-bit post-trigger length (COMMIT group). MCU: N/2 + 17 - split; pre_len + post_len = N + 32 always, post_len >= 0 (split within `Acq::split_bounds`) |
| 0x1A | depth | W | record depth (elements; SINGLE / PEAK: samples). The record is deep (one record over the whole store) only when it does not fit one 32 KB slot: DUAL > 16384 elements, SINGLE > 32768 samples, PEAK > 16384 samples (map_rev 6; an exact fit is a slot record). 0 in SINGLE or PEAK = 65536 samples = deep (map_rev 3); 0 in DUAL is not deep |
| 0x1B | seg_log2 | W | segments n (2^n records, values > 4 = 4; 0 = off): with n >= 1 and neither roll (0x13) nor a deep record (0x1A), a record start fills segments 0 .. 2^n - 1 in order, each a normal triggered record of 65536 >> n store bytes at byte k x (65536 >> n); after the last, status [0] stopped = 1 until the next record start. A stop request (0x14) abandons the segment in flight, the finished ones stay (0x1C keeps its count). Latched at the record start like the other record settings (APPLY); the MCU writes the effective n (`mcu/scope-core/src/acq.rs` `seg_log2_of`: the segment must hold the whole record; 0 for deep, 64K and roll) |
| 0x1C | seg_count | R | finished segments of the current sequence (0..16); 0 after a record start and outside segment mode; a stop request keeps it (the abandoned segment in flight does not count); the entries 0 .. 0x1C - 1 of the 16-deep segment table are valid, the hold take and 0x54-0x56 refuse seg_sel >= 0x1C |
| 0x20/0x21 | sample_reload_lo, sample_reload_hi | W | sample interval - 1 in 125 MHz clocks, 30 bits (the low word and bits 13:0 of the high word; the frontend reads `INTERVAL_BITS` = 30 bits, the top two stay unused): the MCU writes 2 x div - 1 for dual-channel PEAK, else max(div, 1) - 1 (`mcu/fpgamap/src/acq.rs`); the frontend only reloads its counter with it |
| 0x22 | interleave | W | [0] single channel: at reload 0 (250 MSa/s) an element = (group a, group b) of one clock; at reload != 0 (map_rev 3) = group a at two consecutive interval ends (lane 0 = n, lane 1 = n + 1), one element per 2 intervals |
| 0x23 | peak | W | [0] PEAK (min/max) acquisition; [4:1] hires_log2 = k (map_rev 9, caps [13] hires): outside PEAK each stored sample = (sum of the last 2^k corrected samples of its interval + 2^(k-1)) >> k (the window ends at the element's sample instant; interval < 2^k: the whole interval, same shift); packed SINGLE: lanes = group-a means of intervals n, n + 1; k is ignored in PEAK; trigger and stats see the plain samples for every k; the MCU writes k = min(floor(log2(interval in clocks)), 15) in HiRes and 0 otherwise: 2^k > interval is never written; write-only, reads 0; new field [4:1] (map_rev 9; before: [0] only, bits [4:1] ignored) and caps [13] hires (an image without it has no [4:1] function, the MCU never writes k > 0 there); [7:5] acq_lp = k 0..4 (caps [2] acq_lp; 5..7 act as 4): k != 0 passes the corrected samples through two cascaded 2^k-sample boxcars, rounded, before the trigger tap and the element former (SINGLE: over the 250 MSa/s a/b sequence, DUAL: per channel), so trigger, stats and record see the filtered samples and shift by the same 8 clocks + 2^k - 1 samples; k = 0 = off (the unfiltered path); new field [7:5] (before: ignored) |
| 0x24/0x25 | adc_ofs_a, adc_ofs_b | W | ADC offset per lane |
| 0x26-0x29 | over_thr_a, over_thr_b, under_thr_a, under_thr_b | W | signed 10-bit clamp thresholds in the pad domain, precomputed by the MCU: over_thr = min(hi, 127) - ofs, under_thr = max(lo, -128) - ofs |
| 0x2A/0x2B | clamp_vals_a, clamp_vals_b | W | {clip8(hi) [15:8], clip8(lo) [7:0]}: the FPGA outputs over_val when pad > over_thr, under_val when pad < under_thr, else pad + ofs (two compares per sample; `fpga/hds307s/frontend.py`) |
| 0x2C/0x2D | gain_a, gain_b | W | gain per lane |
| 0x2E/0x2F | gnd_pos_a, gnd_pos_b | W | GND value per lane |
| 0x30 | cmd_force | S | force a trigger |
| 0x31-0x38 | trig_source, trig_slope, trig_sweep, trig_level_mode, trig_hi_ch1, trig_lo_ch1, trig_hi_ch2, trig_lo_ch2 | W | trigger settings (docs/33) |
| 0x39/0x3A | trig_time_lo, trig_time_hi | W | 32-bit time of types 1 / 2 / 4 (row 0x3F) in clocks of 8 ns (COMMIT group, commits on 0x3A); type 6: the bit period (async) / idle unit (SPI) in clocks, 2 .. 2^20 - 1 |
| 0x3B/0x3C | trig_holdoff_lo, trig_holdoff_hi | W | 32-bit holdoff in clocks of 8 ns (COMMIT group, commits on 0x3C): a real (not forced) event fires only more than this many clocks after the last real event; 0 = off |
| 0x3D/0x3E | trig_mean_ch1, trig_mean_ch2 | R | running mean per channel over 2^22 clocks, signed 16 bit = ADC codes * 256 (8 integer + 8 fractional bits; the high byte = the floor of the mean in codes, the former 8-bit read) |
| 0x3F | trig_type | W | [2:0] trigger type: 0 edge, 1 pulse width (ends at the edge back to idle), 2 timeout (idle longer than the time), 3 runt (mid zone entered from idle returns to idle, depth >= 4 codes past the idle-side threshold, mid >= 2 clocks; shallower runts do not fire), 4 slope (idle -> active through mid), 5 window (rising: enters high or low; falling: enters mid), 6 serial pattern (rows 0x40 / 0x44 / 0x48, caps trig_serial; was edge before map_rev 10), 7 = edge; [3] condition of types 1 / 4: 0 = longer than the time, 1 = shorter (docs/33); levels hi / lo of the source; relative levels saturate to -128..127 for types 1-5 (type 0 wraps, stock); runt depth limits: thr_lo + 4 / thr_hi - 4; the qualified event restarts the auto timeout (status [3:2]); caps bit trig_types. Write time / holdoff first, type last |
| 0x40 | ser_pattern | W | serial trigger (type 6) pattern: sample i of a frame of N lands at bit N - 1 - i (docs/33 §2.2) |
| 0x41-0x43 | ser_pattern_1, ser_pattern_2, ser_pattern_3 | W | serial trigger v2 pattern bits [31:16] / [47:32] / [63:48] (rows 0x41 / 0x42 / 0x43; row 0x40 = bits [15:0]) |
| 0x44 | ser_mask | W | serial trigger compare mask: a frame hits iff (samples ^ ser_pattern) & ser_mask == 0 |
| 0x45-0x47 | ser_mask_1, ser_mask_2, ser_mask_3 | W | serial trigger v2 mask bits [31:16] / [47:32] / [63:48] (rows 0x45 / 0x46 / 0x47; row 0x44 = bits [15:0]) |
| 0x48 | ser_cfg | W | serial trigger config: [3:0] N - 1 samples, [5:4] mode 0 async / 1 I2C / 2 SPI (modes 1 / 2: the other channel is the clock, DUAL only), [6] SPI clock edge (1 = falling), [10:7] idle count K (bit cells unchanged before a start, modes 0 / 2); a write drops a running frame (docs/33 §2.2) |
| 0x4B | ser_cfg2 | W | serial trigger v2 config: [1:0] N - 1 bits [5:4] (N = 1 .. 64 logical bits with ser_cfg [3:0]), [2] destuff (the sample after 5 equal samples is skipped; equal to them = stuff error, the frame is dropped), [8:3] seg (async only, 0 = off: after seg logical bits the frame pauses until the next start edge, then samples on from (T >> 1)), [9] resync (async: a start edge in a running unpaused frame restarts the bit grid, T >= 4; map_rev 12), [10] slide (async, seg != 0, destuff 0: no end at a compare, every further seg bits compares the latest N); 0 = the v1 engine; a write drops a running frame (docs/33 §2.2) |
| 0x50-0x52 | win_start, zip, win_len | W | take window: first element = (sample domain ? 2 x end : end) - depth + win_start; zip ratio; length in points. The FPGA adds no display offset: the MCU sends the final first sample (`mcu/fpgamap/src/window.rs`: the trigger sample `Acq::trig_sample` at column 150) |
| 0x53-0x56 | seg_sel, seg_time_lo, seg_time_mid, seg_time_hi | W, R, R, R | segment mode (0x1B >= 1): a hold take (0x58) reads segment seg_sel (none while seg_sel >= 0x1C), a run-mode take the newest finished segment (0x1C - 1); 0x54-0x56 = the core clocks (8 ns) from segment 0's trigger to segment seg_sel's trigger (segment 0 = 0), 0 while seg_sel >= 0x1C; read directly, no take; 40 bits = 0x56 [7:0], 0x55, 0x54 (wraps after 2^40 x 8 ns = 2 h 26 min); the MCU resets seg_sel to the newest segment at every start, resume and stop (`mcu/fpgamap/src/start.rs`) |
| 0x58/0x59 | cmd_take, cmd_release | S | take a record for the host / release it |
| 0x5A | take_len | R | element count of the taken record at the take (a FILLING roll or hold take: its length so far), saturated at 0xFFFF; valid from take ready (status [4]) to the next take. The MCU masks the window points before it. In SINGLE / PEAK the valid samples are 2 x take_len: a full 65536-sample record (0x1A = 0) reads 32768, and no record of the 64 KB store reaches the saturation (at most 32768 elements). A DONE record holds more than 0x1A elements (the ring keeps the pre-trigger fill up to the arm, the wait for the trigger and the post part; boot cosim: 4116 / 4160 at 0x1A = 4000). After a record start take_len stays 0 until its 36th element (SKIP = 35 dropped old-setting elements, docs/34 §2; 7.2 ms at 50 ms/div roll). A deep record cut by a stop request: the elements written |
| 0x5B | cmd_rewindow | S | re-window: with the host take's record claimed (after 0x58 ready, before 0x59), place the window rows 0x50-0x52 as now written on that same record and refill the FIFOs (status [4] drops, then rises again); no new take and no mark, so a run-mode reader reads one record per claim (a second 0x58 waits for a record finished after the first one's release, docs/35 'request'). Without a claim: nothing |
| 0x5C | take_short | R | elements between the last written element and the nominal end (trigger + post) of the taken record: a deep record cut by a stop request with its trigger got, else 0 (0 for every complete record); saturated at 0xFFFF; valid as take_len. The window is placed from the nominal end (start + take_len + take_short), so the trigger stays at `Acq::trig_sample`; the MCU masks the window points after the written part (take_short) and before it (take_len, `mcu/fpgamap/src/window.rs` cut_mask) |
| 0x5E/0x5F | fifo_a, fifo_b | Q | read stream per lane, read k returns element k; an underrun sets event [3] |
| 0x60-0x65 | shot_strobe, shot_addr_lo, shot_addr_hi, shot_fifo, shot_ready, shot_enable | S, W, W, Q, R, W | screenshot read-back, debug only (caps [11]): strobe, pixel address lo/hi, FIFO, ready, enable |
| 0x68 | span_ptr | P | {lane [10:9], column [8:0]}, lane 0..2 (caps [0] span3; without it 0..1), columns 0..299, into the trace span back buffer; each data word then column + 1, column 299 -> column 0 of the next lane (0 -> 1 -> 2 -> 0, without span3 0 -> 1 -> 0); a column > 299 or an absent lane (3; 2 without span3) sets event [4]. Lane 2 is empty at power-up and drawn under CH2 and over REF in the colour of palette_10 (0xCA) |
| 0x69 | span_data | T | {top, bottom} bytes; empty = (top -128, bottom 127) (`mcu/fpgamap/src/spans.rs`). The back buffer holds the frame before last: write all 300 columns of every lane that exists (two, with caps [0] span3 three) per frame; words written while status [6] = 1 land in the buffer waiting to be shown |
| 0x6A | cmd_span_swap | S | back buffer of every lane (with caps [0] span3 all three) shown from the next frame start, one swap for all lanes (status [6] until then); event [2]; ignored while status [6] = 1 |
| 0x70 | ref_ptr | P | slot x 300 + column (0..1199); each ref_data word + 1 (column 299 -> next slot, 1199 -> 0) |
| 0x72 | ref_data | T | REF trace word |
| 0x73-0x7D | ref_show, ref_first_0, ref_last_0, ref_first_1, ref_last_1, ref_first_2, ref_last_2, ref_first_3, ref_last_3, grid_solid, progress | W | REF layers, grid style, progress bar |
| 0x80-0x83 | gen_on, gen_output, gen_band_word, gen_band_ref | W | generator on, output relay (1 = connected, power-up 0 = off), band PWMs (docs/42) |
| 0x84-0x86 | gen_phase_lo, gen_phase_mid, gen_phase_hi | W | 40-bit phase step per DAC clock, hi = [7:0], COMMIT group (commits on 0x86); the MCU writes f x 2^40 / 125 MHz (step 114 uHz); table index = top 13 bits (`fpga/hds307s/gen_core.py` PHASE_BITS) |
| 0x87 | gen_mode | W | generator mode (caps [6] gen_mod; power-up 0 = plain playback, every changed setting restarts the phase): [0] burst, [1] manual trigger (0 = a burst every gen_burst_period), [2] keep phase (a changed setting does not restart the phase), [3] trigger toggle (with [1] = 1 a change of this bit starts one burst), [6:4] noise_lvl (0 = off; level k adds a pseudo-random noise of about +-510 x 2^(k-7) DAC codes (4 summed LFSR slices, saturating); a changed level counts as a settings change like any other). Burst: idle holds the phase at 0 (table point 0), a start plays gen_burst_count full cycles, then phase 0 and idle; a start while running is ignored; any other changed setting returns to idle (`fpga/hds307s/gen_core.py` Timebase) |
| 0x88, 0x8F | gen_gain, gen_offset | W | amplitude gain, signed DAC-code offset |
| 0x89 | gen_jump | W | [3] clean jump, [2:0] step position 0..7 in the segment; one-shot: applies to the next gen_data write only, then 0 |
| 0x8A | gen_burst_count | W | burst length in full table cycles 1..65535 (0 = no burst: the gate stays idle) |
| 0x8B/0x8C | gen_burst_period_lo, gen_burst_period_hi | W | burst repeat period in DAC clocks (8 ns .. 34 s), hi = 0x8C; plain rows (no COMMIT group): the MCU writes them before gen_mode; with gen_mode [1] = 0 a burst starts every period |
| 0x8D | gen_ptr | P | table restart: any write sets the point address to 0 (the value is not used; the MCU writes 0) |
| 0x8E | gen_data | T | point code 0..16383 at the point address, then address + 1 (wraps at 1024). The generator only plays this table: the MCU uploads every waveform shape as 1024 points plus jump information; before the first upload the output is the mid code |
| 0xA0 | ch_enable | W | [0] CH1, [1] CH2 |
| 0xA1/0xA2 | fe_ch1, fe_ch2 | W | [1:0] coupling (2 = GND, 1 = DC, 0 = AC: the stock firmware maps channel setting 0/1/2 to code 1/0/2, ../docs/10; setting names DC/AC/Ground by menu order, docs/28: HYPOTHESIS until checked on a unit), [2] attenuator relay, [3] bandwidth limit, [6:4] gain code (which relay belongs to which channel: HYPOTHESIS, docs/09); packed because the firmware always writes a channel's front end at once and all fields apply immediately (docs/40) |
| 0xA3/0xA4 | offset_ch1, offset_ch2 | W | offset DAC PWM high count |
| 0xA5 | dmm_aux | W | [0] DMM power, [1] DMM pattern line (docs/29-dmm) |
| 0xA6 | buzzer | W | [0] 2 kHz tone |
| 0xB0/0xB1 | cap_phase, cmd_cap_phase | W, S | absolute PLL capture phase and the strobe that moves it there (docs/43); the fw stores the settled phase keyed on image id 0xBE + build 0x06 + caps 0x05, a key mismatch or an old record scans (mcu/settings) |
| 0xB9 | sleep | W | sleep: bit 0 holds the ADC clock pads (adc_clk0 / adc_clk1) low, bit 1 the DAC clock pad low; a write of 0 restores both. A settings register like the others (taken by the pad layer pads.py): the core clock never stops, so the write that wakes is taken like any other write (none is while a PLL is unlocked); bit 2 (core clock stop) is not built (no global-buffer CE timing / sim model in the toolchain); write-only, reads 0 |
| 0xD0 | xy_on | W | [0] XY display; xy has its own reader on the record (both channels, whole record), no window registers |
| 0xD1-0xD6 | xy_off_ch1, xy_scale_ch1, xy_pos_ch1, xy_off_ch2, xy_scale_ch2, xy_pos_ch2 | W | XY mapping, same y model as the trace render (docs/38) |
| 0xF0 | cmd_stats_snap | S | latches all stats rows of both channels at once (one counter window for both); the reads themselves have no side effect |
| 0xF2-0xF5 | events_lo_ch1, events_hi_ch1, ticks_lo_ch1, ticks_hi_ch1 | R | stats rows (docs/37); rows read the last snapshot, 0 before the first strobe |
| 0xF6-0xF9 | events_lo_ch2, events_hi_ch2, ticks_lo_ch2, ticks_hi_ch2 | R | rows read the last snapshot, 0 before the first strobe |
<!-- regmap_v3 table blocks end -->

Generator rows of S4-5 (caps [6] gen_mod): 0x87 gen_mode, 0x8A gen_burst_count, 0x8B / 0x8C gen_burst_period lo / hi are
caps-gated plain W rows (no COMMIT group, no APPLY, no strobe); power-up 0 = plain playback bit for bit. The MCU writes
count and period first and gen_mode last; the period is not a COMMIT group, so it is only valid together with the
gen_mode write that follows. The 40-bit phase step 0x84-0x86 reaches the DAC domain atomically (docs/42 §2, docs/29 §3.2).
With these the generator window 0x80-0x8F is fully used (no free address).

Trace render, measure and FFT are MCU work (§3); their FPGA modules, testbenches and store / recorder / compose
plumbing are gone (ADAPTER-RETIRE V1816, DEAD-FFT-PORTS).

## 5. (removed)

## 6. Open work

- TODO(S3-IMPL-c): remove the remaining removed-function code.
- TODO(S3-IMPL-e): remaining v3 evidence: chip testbench with direct v3 writes and the system-level comparison on v3.
Plans: [planning/](planning/README.md).

## 7. Revision history

`map_rev` (row 0x04) = [15:8] major (an address or a meaning changed), [7:0] minor (rows added). The revisions 2 to 12 below are
from before this split, on image ID 0x53C3, a plain count with the addresses of their time; the firmware supports exactly one value. Revision 1 is the first
v3 table (no history kept). The current value is `MAP_REV` in `fpga/hds307s/regtypes.py`; the last revision below must equal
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
| 11 | third trace span lane: row 0x68 span_ptr {lane [10:9], column [8:0]}, lane 2 drawn under CH2 and over REF in the colour of palette_10 (0xCA); caps [0] span3. The same image puts the SINGLE trigger sample at one read-out window index for both pair samples (no register, no caps bit): an image of `map_rev` <= 10 has the lane-blind window; trig_lane rides the record info and the segment table entry (docs/34, docs/35) |
| 12 | serial engine row 0x90 ser_cfg2: [9] resync, [10] slide; no caps bit was free, the MCU gates both on `map_rev` >= 12 |
| 1.0 | image ID 0x53C4: address [7:4] names the owner of a row (§2), every wide value low word first. Serial trigger rows to 0x40-0x48 / 0x4B, front-end control to 0xA0-0xA6, screenshot read-back to 0x60-0x65, XY to 0xD0-0xD6, capture phase to 0xB0 / 0xB1, statistics to 0xF0 and 0xF2-0xF9; unit test rows: layout revision to 0x90, TDC to 0xD8-0xDF, pull probe to 0xE0-0xE9. The base rows (§1) stay |
