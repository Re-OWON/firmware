# app

Application layer. Tests: host tests; `tests/mcu_arch.rs` runs the architecture gate.

## Modules

- `controls`: key policy (menu choices / arrows / chords -> Setup)
- `scpi_tree`: the SCPI command tree; `scpi_link`: the SCPI snapshot link
- `command`: the one `Command` -> `App::apply(cmd, &mut impl Bus, ports)` path keys and SCPI share, with the `Acquisition` / `FftView` ports
- the pass logic without registers: `keyrep` (held-key repeat), `timers` (auto power-off / uptime), `low_battery`, `save_guard` (save refusal), `loophold` (take-run-loop hold; `RunGaps` is in `take_loop`), `scangate` (phase-scan entry gate), `diag` (step and stage times of `LOOP?`, stack paint), `crash_record` (fault record words and decode), `take_run` (`TakeLoop` console argument)

## SCPI reply spelling

One rule: a query of a node of our own answers the short form (the generator modulation mode -> `SWE`, `AM`; the sweep spacing
-> `LIN`; the DMM function -> `RES`; `short_form` in `scpi_tree/gen.rs`). A query of a node that the original firmware has
answers the long keyword it answers (`docs/16-usb-scpi.md`), because a host program written for that instrument compares
the reply text. These words stay long: `:ACQuire:MODe?` / `:ACQuire:TYPE?` (`SAMPle`, `PEAK`, `HRES`), `:FUNCtion?` (`SINe`,
`SQUare`, ..), `:TRIGger:STATus?` (`READy`, ..) and `:TRIGger:SWEep?` (`AUTo`, `NORMal`, `SINGle`). Keywords are written in
the IEEE 488.2 form (upper-case part = short form) for both spellings in the set; the input accepts either. No reply text or
node spelling changes with this rule; a new node follows it.
