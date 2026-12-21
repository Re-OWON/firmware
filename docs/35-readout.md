# 35 - Host read-out + resampler

Specifies the host read-out: the take command claims a record for the MCU, places the take window, and fills one FIFO
per channel through the resampler (zip); ready, FIFO reads and release.

- **Code:** `fpga/hds307s/readout.py`, `fpga/hds307s/resample.py`.
- **Verification:** `fpga/verify/readout/verify.sh`.
- **Stock behaviour it is modelled on:** ../docs/14 "Read-out to the MCU", "Trigger and read-out window" (window, zip
  pairs, length + 94; window = last - 0x1A), ../docs/10 read-out + CSV sequences (0x3A -> poll 0x3B -> dummy read ->
  reads -> 0x4D).
- MCU registers: docs/46 §4 window 0x50-0x5F (win_start, zip, win_len, cmd_take, cmd_release, cmd_rewindow, fifo_a/b); register
  numbers below are stock word addresses (docs/31).

## 1. Contract
| Item | Behaviour | Registers | Src |
|---|---|---|---|
| request | 0x3A takes a record for the host: NEWER_THAN while running; DONE_ELSE_FILLING in hold (run = 0, or a held SINGLE sweep) = the newest DONE record, or the live FILLING one when none is DONE yet (stock reads the record in progress); FILLING in scan mode 0x26 = 1 (stock readies 0x3B 18-25 ms after 0x3A at 100 ms/div and 1 s/div); none -> retake every 64 clocks. NEWER_THAN in normal mode waits for a new record (stock waits for the trigger too: HYPOTHESIS). The window settings are applied here. The taken record's element count (its length so far for a FILLING take) is latched at the take and read as take_len (v3 0x5A, saturated at 0xFFFF) until the next take. Re-window rule (v3 0x5B cmd_rewindow, B27-FORCE-NORMAL D5): a reader that needs the same record through another window (MCU shadow run: display, measure, FFT) takes ONCE and re-windows; a second take in run mode would get a record finished after the first one's mark / release (`recorder.py:245-252`: host_rel set at the release and the mark, NEWER_THAN = done_any and newest not host_rel), i.e. none until a second trigger (NORMAL + one Force: READY timeout, unit V1926). Re-window with the claim held: the window settings reloaded, no mark, no slot take, CALC / PLACE / LOAD with the latched record (slot, format, start, length, take_len kept), ready drops and rises again; without a claim (none taken, released, arm / run_hold drop) nothing | 0x3A, reads 0x03, 0x26; 0x5B; take_len to the facade | stock firmware (../docs/10); scan: stock simulation; retake, re-window OWN |
| window | every take: first = E + 0x1C - 0x1A (E = last + 1 in elements; SINGLE / PEAK 2 x in samples), last = trigger + 0x17 + 7 in elements; no display offset in the FPGA. **Trigger lane (NEXT-IMAGE D3b, map_rev 11 image, no register):** the first sample is 2 x E + `w_off_m1` + `first_cin` (`readout.py` `first_raw`; `w_off_m1` = start - depth - 1 as the two registered carry stages, the 1 comes back as the carry-in of the low stage, no new adder). `first_cin` = 1 for DUAL / PEAK (the window as before) and, for SINGLE, `~r_single | ring_full | r_lane`: the record's trigger lane `r_lane` (the pair sample 0 / 1 of the trigger element that crossed, from `RecordInfo.trig_lane`, 0 for a forced event) puts the trigger sample 2 x `trig_elem` + lane at ONE window index for both pair samples (before: lane-blind, a lane 1 trigger sat one index later); a lane 0 record starts one sample before the pair-aligned window. `ring_full` = the depth (0 = 65536) reaches the record's ring in samples (SINGLE: 4 per store word): the carry-in is 1 there (the sample before the pair-aligned start is not in the record: the lane-blind window, only record samples, the trigger at `trig_sample` + lane). **Known limit (NEXT-IMAGE review D8): the depths 32K, 64K and the segment-capacity depths reach the ring (`ring_full`), so they keep the 1-sample SINGLE trigger jitter (the trigger sample sits one index later for a lane 1 trigger); only the 4K record, whose ring holds more samples than the depth, has it fixed.** A ring above the depth holds it (HYPOTHESIS H-D3B-PRE: the arming leaves more than depth / 2 + 1 elements before the record end with the MCU split pre_len + post_len = depth + 32; testbench row L of `verify/readout`). `trig_lane` is kept per record and per segment table entry (docs/34). MCU: `Acq::trig_sample` = depth - dom x (post_len / dom + 8) + 1 for a SINGLE record whose ring holds more samples than the depth (`Acq::lane_shift`: interleave, not PEAK, 2 x ring elements > depth; 4K 2016 -> 2017, K4 1968 -> 1969), else unchanged; the term does not look at `map_rev`, so a map_rev <= 10 image (slot B) would show the trigger one sample off (HYPOTHESIS: not unit-measured). The MCU sends the final first sample: display windows put the trigger sample (`Acq::trig_sample` = depth - dom x (post_len / dom + 8)) at column 150 (`mcu/fpgamap/src/window.rs`, ADJ-CENTRE V1881; the stock-fit offset table is gone) | 0x1C, 0x1A, 0x17 | stock simulation (0x1A / 0x1C / 0x17 steps move the start by exactly -1 / +1 / +1); offsets OWN |
| FIFOs | 0x4B = lane 0 (group a), 0x4C = lane 1, sign-extended 8 -> 16; read k returns element k (the FIFO head is prefetched; the pop happens at the read end) | R 0x4B, 0x4C | OWN (stock: read k = element k - 1, ../docs/10 dummy read) |
| per fmt | DUAL: one sample per element per channel; SINGLE: both lanes in time order on both FIFOs (HYPOTHESIS); PEAK: min, max per element (../docs/14). The MCU uses PEAK only dual, divider >= 2 and in ZIP windows (`Acq::peak_active`, PEAK-FABLE D4): window start on a pair (even sample, `Window::at` / `roll`), trigger sample N/2 - 32 as SINGLE, measure Timing reads each pair as its mid (`meas_stream::Timing::with_pairs`) | | stock simulation (SINGLE: OWN) |
| zip | 0x1E >= 2: per 0x1E samples max then min (../docs/14 "(max, min) pairs") | 0x1E | stock simulation |
| deep read | a deep record's window ring = the store (bits above 12 from the deep ring, cap mask); one 0x3A streams any count (decoded length >= 999 -> prefill 1000); single-channel 64K mode (0x27 = 7) = a DUAL deep record, the MCU interleaves the two groups; a 2nd 0x3A on a held deep record keeps the same window | 0x1A 0x20 0x27 | OWN (../docs/14 'Deep-memory image') |
| ready | 0x3B = 1 when both FIFOs hold min(0x20 + 1, 1000) outputs; 0 after 0x4D or a new 0x3A | R 0x3B, 0x20 | stock simulation |
| release | 0x4D releases the host claim | 0x4D | stock firmware (../docs/10) |
| segments | segment mode (0x1B n >= 1, docs/34 §2 "Segments"): 0x53 `seg_sel` selects the segment a **hold** take (run = 0, or a held sequence) reads: the take answers segment `seg_sel` with its table entry (`trig_elem`, `start_elem`, `length`, `fmt`, segment relative); **`none`** (the take is refused, the usual retake) while `seg_sel` >= `seg_count` (0x1C), also with `seg_count` = 0; there is no live FILLING fallback in a hold take. A **run-mode** take (NEWER_THAN) and the XY take (NEWEST_DONE, `seg_sel` not used) answer the **newest finished segment** (`seg_count` - 1; `none` while none is finished). The window, the FIFOs and the ring wrap work as for a slot record inside the segment's ring (65536 >> n bytes at byte k x (65536 >> n)). 0x54-0x56 `seg_time` (40 bits, core clocks of 8 ns from segment 0's trigger to segment `seg_sel`'s trigger, 0 while `seg_sel` >= `seg_count`) is read directly, without a take | 0x53-0x56, 0x1B, 0x1C, 0x58 | OWN (S4-6) |

## 2. New inside
- Per channel: own word pointer into the slot ring (independent: the firmware reads one channel after the other, also
  in 600-sample CSV chunks), word fetch through the one host store port (round robin between the channels, one fetch
  in flight each), up to 4 samples per word into the resampler, output into a 1024 x 8 FIFO (BRAM9K) read at the next
  head (prefetch). The stream is unbounded: it keeps filling while the FIFO has room, so reads beyond the prefill
  stream at >= 1 word per 6 clocks.
- Resampler (docs/31 §5): the read-out uses PASS and ZIP; the module has no interpolation: the MCU interpolates.
- Segment geometry (S4-6 D3, `readout.py` and `xy.py`): the taken record's answer carries `seg_log2` (n, 0 = a slot or
  deep record) and `seg_idx` (k); `iface.record_words` turns slot / deep / (n, k) into the store word mask (ring size)
  and base. Both are **registered at the take's ack** and used from CALC on (a constant mux, no adder or shifter on
  the read path); `cap_mask` and the ring wrap derive from the registered mask. The 1 FIFO / channel and the store
  port are unchanged; `store.py` has no segment knowledge. The host's `seg_sel` goes to the recorder (`slot.seg_sel`),
  `seg_time` comes back from it (`status.seg_time`).
- Budget: 1 FIFO BRAM9K per channel.

## 3. Not kept
- Stock 9-bit FIFOs filled with length + 94 words before ready: the FIFO streams instead (any read count works).
- Stock copy engine timing (0x3B ~12 us after 0x3A): ready comes when the prefill is in.
- Stock dummy read (read k = element k - 1): the MCU reads no dummy word.
- Stock interpolation (0x25) and the full-record mode (0x39 / 0x4E): the MCU interpolates; no firmware user of the
  full-record mode.
- Stock run-mode deep export > 1K: on the unit, stock's second 8000-byte block is the whole trigger-aligned record
  (as ours, within 2 samples) and the first block carries a 600 or 1200-byte stale prefix + a 0 marker; ours exports
  the requested record whole, without the prefix.

## 4. Verification: `fpga/verify/readout/verify.sh`
Testbench on the emitted read-out with the store (preloaded byte pattern; the testbench answers takes like the
recorder): window placement + 700 reads per channel for DUAL / SINGLE / PEAK (odd first element, ring wrap), zip 3
max/min, NEWER_THAN vs NEWEST_DONE (hold), SINGLE hold (row SH), 2 nones -> retakes, 0x3B after 0x4D. Row Z (S4-6 D3-D5):
n = 1..4 in DUAL, SINGLE and PEAK, every segment checked across its ring wrap, hold take at `seg_sel`, `seg_sel` >=
`seg_count` -> none, a stop at segment 3, run-mode take -> `seg_count` - 1, `seg_time` read without a take, re-window
and ZIP inside a segment. Damage: window
end + 1 -> must FAIL. Quick synthesis estimate LUT ~600 FF ~500.
