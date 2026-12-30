# lvds-adc

A program that behaves like the ADC of the LVDS boards at the balls of the FPGA
(`docs/developer/50-lvds-board.md`, `docs/developer/51-lvds-board-2202.md`). It finds the balls by name and never knows which design it
faces. Host only.

- **What it does and how well that is known:** the table `BEHAVIOURS` in `src/behaviour.rs`. No
  data sheet of the ADC is public, so every row has a grade.
- **What it shows:** a design reads the lane format, the order of the samples, the set-up frames
  and the reset steps as the table states them. It does not show what the chip does beyond the
  table: PLL lock, timing margin, the right delay values, the words without a known meaning.
- **UNKNOWN:** a set-up word outside the known ones is written to the record as UNKNOWN and changes
  nothing.
- **Faults** (`Fault`): two lanes swapped, the weights of the bits turned, the samples of a word
  turned, one lane one sample late, K3 at half its rate,
  a wrong bit on one lane every so many samples.
- **The board HDS2202** (`LvdsAdc::hds2202`): 8 samples per lane in a word, the sample clock from a
  clock chip on the bus S32 and none from the FPGA. K3 stands still until all eight registers of
  that chip were written. The words are recorded and not judged: with any values K3 runs at 500 MHz,
  a constant of the board (HYPOTHESIS: the reference of the chip is 26 MHz; `link_rate` on an
  instrument). It does not show whether the chip starts with these words, or how long its lock takes.

| Part | Use |
|---|---|
| `Bench` | the ADC and a design (`model_library::Design`) on one time line |
| `McuBus` | the bus cycles of the MCU and the 10 MHz clock at the balls of the design in a `Bench` |
| `LvdsAdc` | the ADC alone: input levels in, output levels and the time of the next change out |
| `SetupPort` | the slow side alone: set-up bus, reset, power-down, the clock chip with its bus, the record |
| `LaneStream`, `LaneWords` | the samples with the faults, and the same as whole words behind the 1:4 or 1:8 input registers, for a simulation without lanes |

The rows graded `Said` rest on facts measured by the project FreeHDS
(https://github.com/jlpoltrack/FreeHDS, GPL-3.0) on one instrument: the select ball of each half,
the test pattern with its registers, and the restart after a new delay. Only the facts are
used; no line of its code is in this crate.
