# console: CDC service console grammar

Parsing only (one ASCII command per line -> `console::Action`), reply text (`src/reply/`), the CDC transmit queue. The command
forms and replies are documented on the `Action` variants in `src/lib.rs`; the fw handlers are in `mcu/fw/src/console_cmd/`.

## Reply lines

A reply is a text line or a raw record, `%<TAG> <token> <token> ...`; both end with CR LF. A line cut at its capacity
(`LINE_CAP`) ends with `~`, and the token before the `~` is not whole.

| Token of a record | Written as |
|---|---|
| word | signed hex, 32 bit: `-` and the magnitude when bit 31 is set, lowercase, no leading zeros (0xFFFFFFFF = `-1`) |
| 64-bit value | two words: low, high |
| string | the bytes; a name without a space |
| text | its length in bytes as a word, then a space and the bytes; may hold spaces |

`toolchain/unit/rawrec.py` turns a record into its text line; `mcu/host/src/raw_record.rs` does it for the host render.

A value that is not there is never told by a number that a present value could have:

| Place | No value |
|---|---|
| a text line; a string or text field of a record | `-` |
| words of a record at a fixed place | a flag of the same record before the value is 0 (a word of its own, or a bit of a flags word) and the value's words are 0, a text is empty |
| words of a record that are left out | the flag is 0 and nothing stands for the value: the next field follows at once |

The doc of the function in `src/reply/` that writes a tag shows which of the two it is: `0 | 1 <words>` and `[ .. ]` are left
out, `<set> <words>` stays in place.

## A reply that was lost

The CDC transmit queue holds 1024 bytes (`fw/src/cdc_tx.rs`). A console reply line that does not fit is dropped whole. The
next reply that fits is led by the text line `ERR reply lost`: the host that sent many lines without reading knows its
answers stopped before this one. The line is told once per loss; a terminal that opens (below) starts without it.

## The CRC that ends a slot-A write

`S1CRC? <addr> <len> [<crc>]` (hex) answers the CRC-32 of the SPI1 range, with or without the third number. From the first
`S1E` of slot A the app refuses the power-off (at most 10 idle minutes for a tool that stopped) and does not reload the FPGA
by itself. It ends that only when the third number is the CRC the flash has, the range covers every block erased since, and
slot A has its image header (`mcu/app/src/flashwin.rs`). Without the third number the command only reads. An app that does not
know it answers `ERR S1CRC? <hex addr> <hex len>`: `toolchain/flash/bundle_flash.py` then asks again with two numbers.

## A terminal that opens

When the host sets DTR on the CDC port (`Console::link`, called by `console_dispatch` once per pass) the half line a closed
terminal left is dropped and the replies still queued are dropped: the first line of a new terminal gets its own answer
only. A bus reset clears DTR, so the next open is again a start. A host that never sets DTR sees no change.

## Builds (features, Cargo.toml)

| Build | Feature set | Grammar |
|---|---|---|
| rescue | `hds307s-fw --no-default-features` | rescue set only: ID? STAT? FLAG? BAT? UP? CRASH? ARM DISARM REBOOT FPGA? S1ID? S1CRC? S1E S1W RELOAD [A\|B] |
| default image | `debug-cmds` (fw default) | every command |

Every debug command stays in the default image. The build without them is for a flash that is short; a debug command then
answers an `ERR` line.

Host tests: `cargo test -p console --target x86_64-unknown-linux-gnu` (default), `--no-default-features`
(rescue set, src/tests_rescue.rs).
