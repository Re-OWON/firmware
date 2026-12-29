# Coding guidelines

For changes to `mcu/` (Rust firmware), `fpga/` (Amaranth design) and the tools beside them. The
structure is in `mcu/README.md` and `fpga/README.md`: read the table row of the crate or block
you touch. This page says how it is kept.

New code follows this page. Old code you touch must not get worse; you need not repair it,
and a fix carries no clean-up. `[gate]` = checked by `toolchain/check/code_gate.sh`: run it
before you commit (seconds, no build; `--full` with the builds is the maintainer's run). It fails on
structure, sizes and correctness. Findings on form (N1, N2, N3, N5, `cargo fmt`, line width, the
clippy lints on doc-comment layout) are printed as `STYLE n findings` and never fail it. Every
other rule is held by you and the reader of your change: your commit message or report answers
S3 to S7 in one line, "none" or what you added and where.

## Structure

S1 `[gate]` Code goes where the README table says. A new crate, FPGA block or dependency between
two of them changes that table in the same commit.

S2 One owner for every fact, stored state and piece of logic. Search before you write a
helper, a table or a stored block, and extend what exists. The register map is defined in
`fpga/hds307s/regmap_v3.py`, the flash layout in `mcu/fw/memory.x`; nobody types such a value
a second time.

S3 A rule between settings lives in `UserSettings::normalize` (`mcu/scope-core/src/user.rs`);
every way in must pass it: keys, SCPI, recall, reset, load, console. A new rule gets a test
beside it. A new setting says in the same commit whether it is stored and what loading a record
without it gives.

S4 A result is a type. No code decides by comparing display text; text is made where it is shown.

S5 State is a struct or an enum. Bits are packed only at a storage or wire boundary, in one
pack / unpack pair with a round-trip test. No marker numbers (255 = none): use `Option` or an enum.

S6 A key, command, register or menu entry is added in one place. No two lists joined by position.

S7 A debug command, counter or statistic never steers the product; debug-only fields sit behind
a feature.

S8 `[gate]` A function has at most 100 lines (an Amaranth `elaborate` 150) and 7 parameters;
a file at most 800 lines without its tests. Larger old ones are listed with their size and grow
only within the slack the gate prints; a file that is one table is exempt by name. Two or more
`bool` or bare `u8` parameters become an enum or a struct.

S9 Delete what you replace: no second path "for now", no unused flag, no file copy, no commented-out
code. Correct the README, `docs/` page or comment that states what you changed. Fix the cause; a
workaround that cannot be avoided is marked `WORKAROUND: <what it hides>` and named in your report.

## Rust (`mcu/`)

R1 `[gate]` No `#[allow]`: an exception is `#[expect(<lint>, reason = "...")]` at the smallest
item. `--full`: `cargo fmt --check` is clean (form) and `cargo clippy` gives no warning (doc-comment
layout is form; the lints named in
`mcu/Cargo.toml`, repeated in `mcu/host/Cargo.toml`; host target, thumb target of fw and boot,
mcu/host, ramloader); the fw also compiles without a warning with `--no-default-features`, and the
host tests of `console` pass so.

R2 `[gate]` Hardware crates (`gd32f3*`, `cortex_m*`) only in `fw`, in `drivers`, in the chip
modules of `boot` and in the binary of `ramloader`; everything else gets `&mut impl Bus` or a port. Front-ends (keys, SCPI, console) produce
`Command`s and write no register (exceptions: `mcu/README.md`). Product code shared by two
crates is a crate: a `#[path]` leaves its crate only in test code.

R3 `unsafe` only where a crate needs it for hardware or memory; a new crate starts with
`#![forbid(unsafe_code)]`. Every `unsafe` block has `// SAFETY:` with the condition and who
guarantees it. A new `static mut` only in `fw/src/pass/state.rs`.

R4 What a user, a host, a file or the bus can cause is a `Result` or an enum, never a panic,
and is range-checked before a narrowing `as`. `unwrap`, `expect` and unchecked indexing stay
only where a broken invariant of our own code is the one cause, and say so. Units are in the
type or the name (`_ms`, `_uv`, `_millihz`, `_px`, `_bytes`).

R5 Logic that needs no hardware lives outside `fw` and has host tests. A fix brings a test that
failed before it; a test is named after the behaviour it proves.

R6 Flash and stack are part of the change (`--full`): the hot block ends 4096 B below its limit
(the link checks it), no stack frame is above 1 KB, placement is by the `memory.x` patterns, which
name modules: a function that runs only on an event goes into a submodule `cold`. Renaming a module
that `memory.x` names changes the pattern too.

R7 A new external crate, workspace feature or `link_section`, or an edit under `vendor/`:
only with the maintainer's yes. Forwarding an existing feature (`debug-cmds`, `test-support`)
to another own crate needs none.

## Amaranth (`fpga/`)

A1 `[gate]` One module per block in `fpga/hds307s/`, with its row in the README table, its
contract in one `docs/NN-*.md` page and its tests in `fpga/verify/<block>/`. Only the facade
decodes register addresses; registers are declared in the `rows_*.py` tables and nowhere else.

A2 Every signal has a name that says its function (`emit.py` refuses unnamed nets); `init=`
is written where the power-up value is not 0. The emitted Verilog is never edited.

A3 Chip primitives only through the wrappers of `eg4.py`: never `a * b`, never a registered
constant `Array` as a ROM. A used primitive input is driven explicitly; an unused port stays open
(the chip reads open as 1).

A4 Timing at 125 MHz. A memory or multiplier output feeds a register, and no adder follows
it in the same clock. A compare of 8 bits or more that selects, enables or feeds a memory
is registered or taken from a subtract borrow; an equality wider than 16 bits is split into
registered parts. Two forms may compare and select in one clock, if the compare reads only
registers and constants and its result ends in registers: a counter of at most 17 bits that wraps
to 0 at its last value, and a running maximum or minimum of 8-bit samples. A value loaded at a
boundary is derived in a register; its comment gives the load point and the clocks until its use.
A stage adds registers to a stream only where sample numbers carry the alignment.

A5 `[gate]` Product blocks run in the core clock. Another clock domain exists only in the files
the gate lists; a signal crosses only through a primitive of `cdc.py`.

A6 A block has `fpga/verify/<block>/verify.sh` with a testbench and at least one injected fault
that must fail. A change of behaviour adds its scenario row in the same commit; a change of a
shared interface or of the register map reruns every block on it. Every change of the register
map changes `map_rev`, except a new row that no firmware code reads (`docs/developer/46-register-map.md`).

## Tools (Python, shell)

T1 A script says in its header what it reads, what it writes and its exit codes, and refuses an
argument it does not know. State is passed as arguments or kept in an object, not in module globals.

## Tests

T2 A new test names the fault it catches and how a user would meet it: a wrong reading, lost data,
a hang, a wrong screen or a bad flash. A condition that only a fake can produce gets no test. A
dropped check is one line with its reason.

T3 Outside `fpga/` (A6) a planted fault is asked only of tests of code that erases or writes the
instrument's flash: one per changed test file.

## Names and comments

N1 `[gate]` (form) A comment states a rule, an invariant, a unit, a hardware fact or a reason, and
is true of the code as it is now. Not in comments of `mcu/` and `fpga/`: work-item or review ids,
names of workers, the code's past ("was 8191", "formerly", "no longer"), tuning logs, readings of one
unit, scripts outside the published tree. Another file is cited by its full path and an item
name, never by a line or section number.

N2 `[gate]` (form) Comment lines have at most 100 columns; a module header at most 8 lines. A number
in a comment is one the code enforces or derives a constant from, with its unit; a bound says
what breaks beyond it.

N3 `[gate]` An unproven assumption is `HYPOTHESIS: <what is assumed>; <what would prove it>`. A
`TODO` names the condition that resolves it. Neither stands bare.

N4 `[gate]` A name says the function in the product. No step, milestone or ordinal suffix (`_s7`,
`setup2`), no working name in a string a host sees. Project words (`docs/GLOSSARY.md`,
`mcu/README.md`) are used in their defined sense only.

N5 `[gate]` Facts learned from the original device are stated as board or chip facts, with
their unit. No address, symbol, version or dump of the original firmware and no comparison
with it, in code or comments; nothing is justified by "the original does it", only by the data
sheet, a measurement or a test. "The original firmware" is said only for a format a host sees;
`docs/reverse-engineering/` alone says where such facts came from.

## When a rule does not fit

Say so in the change: the rule and the reason. If the rule itself is wrong, change this page
in a commit of its own. Do not work around a check.
