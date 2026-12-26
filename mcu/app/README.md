# app

Application layer. Tests: host tests; `tests/mcu_arch.rs` runs the architecture gate.

## Modules

- `controls`: key policy (menu choices / arrows / chords -> Setup)
- `scpi_tree`: the SCPI command tree; `scpi_link`: the SCPI snapshot link
- `command`: the one `Command` -> `App::apply(cmd, &mut impl Bus, ports)` path keys and SCPI share, with the `Acquisition` / `FftView` ports
- the pass logic without registers: `keyrep` (held-key repeat), `timers` (auto power-off / uptime), `low_battery`, `save_guard` (save refusal), `loophold` (take-run-loop hold; `RunGaps` is in `take_loop`), `scangate` (phase-scan entry gate), `diag` (step and stage times of `LOOP?`, stack paint), `crash_record` (fault record words and decode), `take_run` (`TakeLoop` console argument)
