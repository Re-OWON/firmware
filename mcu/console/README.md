# console: CDC service console grammar

Parsing only (one ASCII command per line -> `console::Action`), reply text (`src/reply/`), the CDC transmit queue. The command
forms and replies are documented on the `Action` variants in `src/lib.rs`; the fw handlers are in `mcu/fw/src/console_cmd/`.

## Builds (features, Cargo.toml)

| Build | Feature set | Grammar |
|---|---|---|
| rescue | `hds307s-fw --no-default-features` | rescue set only: ID? STAT? FLAG? BAT? UP? CRASH? ARM DISARM REBOOT FPGA? S1ID? S1CRC? S1E S1W RELOAD [A\|B] |
| default image | `debug-cmds` + `debug-deep` (fw default) | every command |
| without the deep tail | `--no-default-features --features debug-cmds` | rescue set + the debug set |

`debug-deep` (default on) holds every debug command that no host tool or script names (not toolchain/, not mcu/host/,
not the unit finish scripts). A word a script starts to name moves to `debug-cmds` (rows in parse/table.rs, arms in
parse.rs and in fw console_cmd/; tests src/tests_deep.rs). Built without it a deep command answers an `ERR` line.

Commands in debug-deep (`ERR` only in a build without the feature):

| Command | Domain | Note |
|---|---|---|
| `KEY?` | device | keypad word / code / presses |
| `GEN TRIG` | device | manual burst trigger (SCPI `*TRG` stays) |
| `BL <duty>` | device | backlight duty |
| `SLEEPTEST <s>` | device | sleep-current test for an inline USB meter |
| `BAT FORCE OFF` | device | drop the forced battery value (`BAT FORCE <mV>` stays) |
| `DMA?` | probe | DMA path probe |
| `LOOP BINS?` `SUMS?` `STAGES?` `BANDS?` `EV?` `READY?` | loop | pass statistics detail (`LOOP?`, `STEPS?`, `NS?`, `SWEEP?`, `CLEAR` stay) |
| `SHOT? <pace>` | screen | paced compare (bare `SHOT?` stays) |
| `SCAL CLEAR` | selfcal | drop the stored correction |
| `SCAL HALF? <ch> <range> [SWEEP]` | selfcal | half-gain probe (`SCAL TRIM` stays) |
| `SHADOW DEFER <0\|1\|2>` | shadow | FFT compute scheduling (boot default 2 kept) |
| `SHADOW SPREAD <us>` | shadow | deferred compute spacing |
| `SHADOW CHAIN [0\|1]` | shadow | compute chaining |
| `SHADOW LOOP END` `SHADOW LOOP FFT ..` `ETS?` | shadow | loop end, loop with FFT, ETS facts |

Host tests: `cargo test -p console --target x86_64-unknown-linux-gnu` (default), `--no-default-features --features debug-cmds` (no deep tail, src/tests_deep.rs),
`--no-default-features` (rescue set, src/tests_rescue.rs).
