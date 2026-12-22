# Co-simulation expectations

The co-simulation model of this directory (`build.sh` -> `libcosim_s7top_<sha>.so`, driven from Python through
`cosim_new.py`) was first used for a system gate: the stock firmware ran each scenario once on this design's top and
once on the stock gate-level netlist, and the two runs were compared per diff class (write sequence, poll
runs, exact read-backs, counters, samples, streams). That gate needs the stock register map. The top now speaks
interface v3 only (docs/46), which the stock firmware cannot drive, so the stock-firmware gate no longer runs (the
earlier version of this file, with its diff classes and scenario rows, is in the git history).

What the model shows today, and where each former scenario is covered:

| # | Function | Evidence on the v3 top |
|---|---|---|
| 1 | boot (base registers 0x04-0x06, 0x49, 0xBE) | `chip/tb_chip.v` (fpga_ready 0x49, image id 0xBE, map_rev 0x04, image kind 0x05 per image, build 0x06, multiboot key); `v3stim/v3/boot.lst` |
| 2 | acquisition read-out | `v3stim/run.sh` + `truth.py` (boot / single / zip / peak / deep / hpos / record lists against the ramp stimulus) |
| 3 | zero calibration | MCU firmware function (host tests in `mcu/`); FPGA part = offset rows of `frontend/tb_frontend.v` and the facade v3 pass |
| 4 | auto level | MCU firmware function (host tests in `mcu/`); the FPGA has no measurement registers for it any more |
| 5 | measurement paths | measurements and FFT run on the MCU; FPGA stats rows: `stats/tb_stats.v` |
| 6 | frequency counters | stats events / ticks 0xF2-0xF9: `stats/tb_stats.v` |
| 7 | display | trace drawing runs on the MCU; compositor and XY plane: `compose/tb_compose.v`, `xy/tb_xy.v`; whole LCD-pin frames of fw-written UI lists `v3stim/v3/ui_full.lst`, `ui_trace.lst` (palette, overlay incl. overlay_ptr wrap, span lanes 0..2) judged by `truth.py` UIFRAME against `glass::compose::Layers::row` (+ PNG per capture) |
| 8 | signal generator | gen block 0x80-0x8F: `gen/tb_gen.v` + facade v3 pass |
| 9 | screenshot | 0x60-0x65 read-back: `v3stim/v3/ui_shot.lst` replays `glass::shot_stream::capture` (replay ops `Q` poll, `N` pop), `truth.py` UISHOT = the 76800 popped words equal the LCD-pin frame |

A replay is judged by its own lines: `VERDICT v3stim-truth` (the rows of truth.py), then as the last line
`VERDICT v3stim` (every write replayed, every word popped, truth and self-test PASS; format: `fpga/verify/README.md`).
