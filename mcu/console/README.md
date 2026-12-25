# console: CDC service console grammar

Parsing only (one ASCII command per line -> `console::Action`), reply text (`src/reply/`), the CDC transmit queue. The command
forms and replies are documented on the `Action` variants in `src/lib.rs`; the fw handlers are in `mcu/fw/src/console_cmd/`.

## Builds (features, Cargo.toml)

| Build | Feature set | Grammar |
|---|---|---|
| rescue | `hds307s-fw --no-default-features` | rescue set only: ID? STAT? FLAG? BAT? UP? CRASH? ARM DISARM REBOOT FPGA? S1ID? S1CRC? S1E S1W RELOAD [A\|B] |
| default image | `debug-cmds` (fw default) | every command |

Every debug command stays in the default image. The build without them is for a flash that is short; a debug command then
answers an `ERR` line.

Host tests: `cargo test -p console --target x86_64-unknown-linux-gnu` (default), `--no-default-features`
(rescue set, src/tests_rescue.rs).
