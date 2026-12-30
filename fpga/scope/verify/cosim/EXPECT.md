# What the co-simulation covers

The model of this directory (`build.sh`, driven from Python through `cosim_new.py`) runs the whole
top behind its MCU bus. The register replay `fpga/scope/verify/v3stim/run.sh` plays recorded register
lists on it. No firmware runs on the model. The table names, for each function of the instrument,
the check that covers it (paths relative to `fpga/scope/verify/`).

| # | Function | Covered by |
|---|---|---|
| 1 | boot (base registers 0x04-0x06, 0x49, 0xBE) | `chip/tb_chip.v` (fpga_ready 0x49, image id 0xBE, map_rev 0x04, image kind 0x05 per image, build 0x06, multiboot key); `v3stim/v3/boot.lst` |
| 2 | acquisition read-out | `v3stim/run.sh` + `v3stim/truth.py` (boot / single / zip / peak / deep / hpos / record lists against the ramp stimulus) |
| 3 | zero calibration | a function of the MCU firmware (host tests in `mcu/`); FPGA part = offset rows of `frontend/tb_frontend.v` and the register pass of the facade testbench |
| 4 | auto level | a function of the MCU firmware (host tests in `mcu/`); the FPGA has no measurement registers for it |
| 5 | measurement paths | measurements and FFT run on the MCU; FPGA statistics: `stats/tb_stats.v` |
| 6 | frequency counters | stats events / ticks 0xF2-0xF9: `stats/tb_stats.v` |
| 7 | display | the MCU computes the trace spans; compositor and XY plane: `compose/tb_compose.v`, `xy/tb_xy.v`; whole frames at the LCD pins for the lists `v3stim/v3/ui_full.lst` and `ui_trace.lst` that the firmware code writes (palette, overlay with the wrap of overlay_ptr, span lanes 0..2), judged by the row UIFRAME of `v3stim/truth.py` against `glass::compose::Layers::row` (and one PNG per capture) |
| 8 | signal generator | gen block 0x80-0x8F: `gen/tb_gen.v` and the register pass of the facade testbench |
| 9 | screenshot | read-back 0x60-0x65: `v3stim/v3/ui_shot.lst` replays `glass::shot_stream::capture` (replay ops `Q` poll, `N` pop); row UISHOT of `v3stim/truth.py`: the 76800 popped words equal the frame at the LCD pins |

A replay is judged by its own lines: `VERDICT v3stim-truth` (the rows of `v3stim/truth.py`), then
as the last line `VERDICT v3stim` (every write replayed, every word popped, truth and self-test
PASS; format: `fpga/common/verify/README.md`).
