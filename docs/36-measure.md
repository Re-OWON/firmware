# 36 - Measurement engine (not in interface-v3 images)

**Status:** the FPGA measurement engine is in no interface-v3 image: the MCU computes the measurements from the
records it reads (docs/46 §3, caps bit [1]). The module and its frozen testbench stay in the tree until they are
retired (TODO(ADAPTER-RETIRE)); this document describes that module.

Specifies the measurement engine: two passes over one DONE record, both channels at once, keeping the register formats
the stock firmware reads.

- **Code:** `fpga/hds307s/measure.py`.
- **Verification:** `fpga/verify/measure/verify.sh` (frozen testbench on the older register layout, kept until the block is retired).
- **Stock behaviour it is modelled on:** the stock firmware's readers and writers of these registers (§1b) and the
  stock numbers of ../docs/14 "Measurement registers" (square, DC input -> all 0); provenance per row in §1 'Src'. The
  recovered RTL is not stock evidence here. Register numbers are stock word addresses (docs/31).

## 1. Contract
| Item | Rule | Regs | Src |
|---|---|---|---|
| record | on `done`: take NEWEST_DONE (reader `measure`); `none` -> idle; release after the results are latched | - | OWN |
| step | one sample period: DUAL 1 element (CH1 = lane 0, CH2 = lane 1), SINGLE 1 CH1 sample (2 per element, CH2 none), PEAK 1 element (min/max per channel; crossing value v = (min + max) / 2) | - | OWN |
| window | `n = min(length x steps/element, span, MEAS_WINDOW = 8191)` steps from the read-out's first element `end - 0x1A + 0x1C` (SINGLE in samples; the ring's oldest element as start put the unit levels ~57 div before the trigger); span = (0x20 >> 1) x (0x1E + 1) when 0x1E >= 2 (stock 0xE8 window ends one group past the displayed span at ZIP 10 / 20, 0x20 = 600; HYPOTHESIS), ZIP start + s(0x22 bits 12:0) + 7 x 0x1E - 9 as the read-out's stock fit (not PEAK; DUAL HYPOTHESIS) (zip pairs, docs/35), else 0x20 (HYPOTHESIS: interp / no zip); 8191 = stock 13-bit widths | 0x1E, 0x20 | OWN |
| pass 1 | per channel: min, max; sum of (min + max) over the first SUM_WINDOW = 300 steps (stock: 300 display peak steps); sum of v^2 (MULT18, saturating 25 bit) | - | stock firmware (300 pairs) |
| pass 2 | Schmitt state (set v > 0xD6, clear v < 0xD7; p2p < 8 -> no edges, DC reads 0, chosen); rise edge time = the Schmitt set step, fall edge = the clear step (stock cosim of a ramp: set at v > 0xD6, exact); high time = fall - previous rise, low time = rise - previous fall; rise time (band 0xF2) = first step with v > hi in the set state - last upward lo crossing, fall time = first step with v < lo in the clear state - last downward hi crossing; a 0-step transition is no event (stock sharp edge count 0; end level HYPOTHESIS: stock rise 816 vs 804) | - | stock firmware levels; edge times OWN |
| results | latched for both channels at once after pass 2 (stock: CH2 registers change in CH2 cycles) | below | OWN |
| periods | A count = rises after the first; A span = last rise - first rise (firmware: period = span / count, HYPOTHESIS) | R 0xD4/D5, 0xDE/DF | stock firmware |
| intervals | 13-bit sum + 13-bit count each of high (B), low (C), rise (D), fall (E) time; CH2 = CH1 + 9 | R 0xE0-0xE7 / 0xE9-0xF0 | stock firmware |
| level word | {base, top} (top = bits 7:0): top = max over runs of 4 window steps of the run's lowest hi, base = min of the run's highest lo (a level held >= 4 steps; overshoot spikes excluded); < 4 steps -> raw {min, max}. Raw {min, max} -> stats 0x62/0x63 (ports raw_*); p2p (0xB0) = top - base; read back in plain bit order (the stock bit 13/14 swap is EXMC pad naming, top block only) | R 0xE8 / 0xF1 | stock firmware |
| p2p | per channel 4-record history, out = mean of 4 (sum[9:2]) once 4 records since the last 0x10, else the latest | R 0xB0/0xB1 | stock firmware; 4-mean OWN |
| sum | 18-bit signed sum of (min + max); read back as a 32-bit sign-extended value 0x68/0x69, 0x6A/0x6B | R 0x68-0x6B | stock firmware |
| sum of squares | 25 bit: 0xF4/0xF6 = bits 15:0, 0xF5/0xF7 = bits 24:16 (stock: sum of s^2, s = sat8(x - trace position 0x37/0x38) for x = min and max of each of the first 300 steps (the 0x68 window: 600 terms); stock simulation + RTL-IF) | R 0xF4-0xF7 | stock firmware |
| levels | Schmitt set > 0xD6 (CH2 0xD8) = firmware mid + 4, clear < 0xD7 (0xD9) = mid - 4; mid = their mean; rise/fall band 0xF2 (0xF3) bits 15:8 = min + p2p/10, bits 7:0 = max - p2p/10; signed 8 bit, latched at LEVELS; power-up 0 until the firmware writes them (when = HYPOTHESIS) | W 0xD6-0xD9, 0xF2/F3 | stock firmware |

### 1b. Stock firmware readers - what the value must satisfy
| Regs | Stock firmware function | Formula the firmware applies | Needed value / tolerance |
|---|---|---|---|
| 0xD4/D5 n, 0xDE/DF span | 0x0803A954 freq, 0x0803ADA8 period | f = scale(tb) * 1e6 * n / span; n <= 0 -> 0 | n periods in span steps; exact integer ratio (display precision) |
| 0xE0-E7 / 0xE9-F0 (sum, count) | 0x0803ACFC, AC50, AFEC, A8A8 | t = sum / count * 1000 / scale(tb); count outside 1..40 -> 0 | count <= 40 per record (window chosen so), sum in steps |
| 0xE8 / 0xF1 | 0x0803B660 (bits 7:0 max), 0x0803B62C (bits 15:8 min), signed | input of the 0xF2/F3 band write | top / base |
| 0xF4/F5, 0xF6/F7 (32-bit read) | 0x0803AF64 | RMS = sqrt(value / 300 (or 600)) | sum of sat8(v - pos)^2 (pos = 0x37/0x38 low byte, signed) over the 300-step sum window |
| 0x68-0x6B (32-bit read, signed) | 0x08039A24 | mean = value / 600 | sum of (min + max) over 300 steps; stock ramp 0xFFFFA550, stock square 1440/1920 (../docs/14) |
| 0xB0/B1 (one byte, unsigned) | 0x08039628 | peak-to-peak item | p2p in LSB; stock square 96/128; 4-record mean = chosen |
| 0xD6-0xD9, 0xF2/F3 (W) | 0x080465C8 | written from 0x62/0x63 and 0xE8 | block uses them (§1 pass 2) |

## 2. New inside
- Sequencer IDLE -> TAKE -> P1 (fetch words) -> LEVELS (3 clocks) -> P2 (fetch again) -> LATCH -> release -> IDLE.
  Store reads: one word request at a time (`valid` until `ready`, data `STORE_READ_LAT` later), then its 1/2/4 steps
  one per clock; a pass over 8191 steps = ~16K clocks (131 us), well inside one record.
- First word: byte address of `start_elem` (mod the slot ring), first step = its offset in the word; later words +4.
- Two channel engines from one Python class (loop over the channels); timestamps = 13-bit step counter (`carry()` for
  the 13-bit subtractions and the 25-bit sum of squares; the squarer = mult18 on |v|, its product into a register
  first).
- A new `done` during a pass is ignored (the next measurement starts on the next `done` after IDLE).

## 3. Not kept
Stock's display-side cycle (window from the display sequencer, alternate channels, live/alt level words), the
scan-mode override of 0xB0 (reg 0x26 bit 0).

## 4. Verification: `fpga/verify/measure/verify.sh`
Testbench on the emitted `measure` + `store`: preloads square / ramp / DC records in DUAL, SINGLE, PEAK, answers the
slot port like the recorder, sends `done`, compares every status register with a testbench model (same rules as §1).
Damage: band = p2p/16 only must FAIL the rise/fall time checks.
