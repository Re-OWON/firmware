# Re:OWON firmware

Replacement firmware for the OWON HDS307S, a handheld oscilloscope, multimeter and generator.

- **Install it, or go back to the original firmware:** [Installation](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md).
- **User guide:** how to use the scope with this firmware: [first steps](user/first-steps.md), [oscilloscope](user/oscilloscope.md),
  [measuring, Math and FFT](user/measuring.md), [decoding](user/decoding.md), [generator](user/generator.md),
  [multimeter](user/multimeter.md), [saving, USB and remote control](user/saving.md), and the [known limits](user/limits.md).
- **Developer information:** how the firmware works. Start with the [FPGA design](developer/30-amaranth-fpga.md), the
  [interfaces between its blocks](developer/31-interfaces.md) and the [register map](developer/46-register-map.md); for the
  program on the microcontroller (MCU) with [mcu/README.md](https://github.com/Re-OWON/firmware/blob/HEAD/mcu/README.md) and
  [reading a record](developer/34-take-plan.md). To build it: [README](https://github.com/Re-OWON/firmware#readme); to change
  it: [CODING.md](https://github.com/Re-OWON/firmware/blob/HEAD/CODING.md).
- **Reverse engineering:** what is known of the scope itself: the [board and its chips](reverse-engineering/board.md),
  the [FPGA pins and clocks](reverse-engineering/09-fpga-pinout.md), the [multimeter chip](reverse-engineering/multimeter.md),
  and [where the facts come from](reverse-engineering/PROVENANCE.md).

Terms are in the [glossary](GLOSSARY.md). File paths start at the top of the
[repository](https://github.com/Re-OWON/firmware); `docs/46` means the page whose file name starts with 46.
