# console: CDC service console grammar

Parsing only (one ASCII command per line -> `console::Action`), reply text (`src/reply/`), the CDC transmit queue. The command
forms and replies are documented on the `Action` variants in `src/lib.rs`; the fw handlers are in `mcu/fw/src/console_cmd/`.

## Builds (features, Cargo.toml)

| Build | Feature set | Grammar |
|---|---|---|
| rescue | `hds307s-fw --no-default-features` | rescue set only: ID? STAT? FLAG? BAT? UP? ARM DISARM REBOOT FPGA? S1ID? S1CRC? S1E S1W RELOAD [A\|B] |
| default image | `debug-cmds` + `debug-deep` (fw default) | every command |
| without the deep tail | `--no-default-features --features debug-cmds` | rescue set + the debug set (3488 B less) |

`debug-deep` (default on; it was off for a time to save flash) holds every debug
command that no host tool or script uses (none under toolchain/ and mcu/host/, none sent by the unit regress or finish
scripts). Rule for a new deep command: the same three checks (search toolchain/, mcu/host/, and the unit finish scripts). Built without it a deep command answers an `ERR` line (tests: src/tests_deep.rs).

Commands in debug-deep (in the default image; `ERR` only in a build without the feature):

| Command | Domain | Note |
|---|---|---|
| `KEY?` | device | keypad word / code / presses |
| `DMMTX <hex>` | device | raw byte to the DMM chip |
| `DMMPAT <0..7>` | device | DMM pattern lines |
| `GEN TRIG` | device | manual burst trigger (SCPI `*TRG` stays) |
| `BL <duty>` | device | backlight duty |
| `DSET <0\|6..10>` | probe | EXMC write data setup |
| `XR <n>` | probe | bus read test |
| `LOOP BANDS?` | loop | per-band draw time |
| `SHOT? <pace>` | screen | paced compare (bare `SHOT?` stays) |
| `SCREENSHOT FLASH` | screen | BMP file target (bare `SCREENSHOT` stays) |
| `SCAL CLEAR` | selfcal | drop the stored correction |
| `PHASE LOG? <page>` | selfcal | phase scan records |
| `SHADOW DEFER <0\|1\|2>` | shadow | FFT compute scheduling (boot default 2 kept) |
| `SHADOW SPREAD [<us>]` | shadow | deferred compute spacing |
| `S1BUS? <ms>` | flash | SPI1 bus pin sample (S1E / S1W keep their bus gate) |

Host tests: `cargo test -p console --target x86_64-unknown-linux-gnu` (default), `--features debug-deep` (full grammar),
`--no-default-features` (rescue set, src/tests_rescue.rs).
