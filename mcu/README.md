# mcu/ - the MCU firmware (Rust)

The application firmware of the HDS307S's GigaDevice GD32F303 (Cortex-M4F, 512 KB flash, 64 KB SRAM), written from
scratch in Rust (`no_std`). It runs as the app behind our own bootloader (`mcu/boot`) and drives the FPGA of `fpga/`
over the EXMC register bus: acquisition, display overlay, menus, measurements, FFT view, generator, DMM, USB (SCPI over
USBTMC and a CDC console, mass storage), saved settings. Which board facts and formats come from studying the original
device: [docs/reverse-engineering/PROVENANCE.md](../docs/reverse-engineering/PROVENANCE.md).

All paths below are relative to the root of the tree (the directory that holds `fpga/`, `mcu/` and `docs/`); commands run from there unless they say `cd mcu`.

## Where it runs (flash layout, details docs/17)

| range | content |
|---|---|
| 0x08000000-0x08005FFF | own bootloader (`mcu/boot`); never written by the app |
| 0x08006000-0x0807CFFF | this app, with its record (magic, length, CRC-32) in the last 16 bytes |
| 0x0807D000-0x0807D7FF | status page of the original firmware: never written by the app |
| 0x0807D800-0x0807FFFF | identity + calibration master: read-only for the app |
| SRAM 0x20000000-0x2000FEFF | MPU stack guard at the base, stack, then the statics up to the top (memory.x `.stack`); 0x2000FF00-0x2000FFEF survives a system reset; 0x2000FFF0-FFFF kept free for the SWD reset trampoline |
Defined in `mcu/fw/memory.x`. The GD32F303 runs zero-wait only below 0x08040000, so the hot code and tables go into a
fast section that must end there (checked by `toolchain/flash/stack_frames.sh`).

## Crates

The members of the Cargo workspace `mcu/Cargo.toml`. "Depends on" names our own crates; external crates are in the manifest of each.

| crate | role | depends on | `no_std` | tested how |
|---|---|---|---|---|
| `fw` (`hds307s-fw`) | the firmware binary: boot, main loop (its passes: `src/pass/`), the drivers only the app has (EXMC bus, DMA, USB composite device, keys, DMM UART), glue of the library crates | `app`, `ui`, `console`, `fpgamap`, `scope-core`, `scpi`, `usbtmc`, `dmm`, `files`, `settings`, `fat`, `crc32`, `drivers`, `usbd`, `usbmsc`, `usb-disk`, `memmove`; tests: `fpga-model` | yes (binary) | host tests of its boot and passes on the register model (`src/console_cmd/host_harness.rs`); on the unit; stack / fast-flash check |
| `regs` | the FPGA register table (interface v3, docs/46) generated at build time from the FPGA map (`build.rs` -> `gen_regs.py`), plus `Bus` (one 16-bit register access), `Burst` (FIFO read into a slice) and `Wide` (a register wider than 16 bit) | - | yes | host tests of the bus traits; the generated table in `fpgamap` (`tests/readers.rs`, `src/tests.rs`) |
| `scope-core` | model and pure analysis (settings, take plan, measurements, math, FFT, decode, autoset, generator model); no bus access, no row address; modules: `scope-core/README.md` | `crc32`, `regs` (field packers, `TRIG_LATENCY`, `board::HAS_INTERLEAVE`) | yes | host tests per module (`cargo test -p scope-core`), test data below |
| `fpgamap` | the FPGA side: the sequences over `Bus` (acquisition, front-end, take-run, spans, generator, overlay `glass`); re-exports only `regs`, `Bus` and `Burst`, not the `scope-core` modules; details: `fpgamap/README.md` | `regs`, `scope-core`; tests: `fpga-model`, `crc32` | yes | host tests (`src/tests.rs` and per module, `tests/`), test data below |
| `app` | application layer: key policy, SCPI command tree, the one `Command` -> `App::apply` path keys and SCPI share, the register-free pass logic; modules: `app/README.md` | `ui`, `fpgamap`, `scope-core`, `scpi`, `dmm`, `settings` | yes | host tests |
| `ui` | drawing only: 320 x 240 4 bpp overlay frame in FPGA upload order (`Frame`, implements `fpgamap::glass::BandFrame`), main screen, menus, cursors, GEN / DMM / About screens, `power_floor` (battery thresholds the screens show); writes no register | `fpgamap`, `scope-core`, `dmm`; tests: `crc32` | yes | host tests |
| `dump-collect` | the host side of the console dumps `FRAME?` and `SCREENSHOT` (the fw side is `fpgamap::glass::frame_dump` / `shot_stream`): line decoders and the collectors that check a whole dump; host only, never linked into the fw (used by `mcu/host` and as a `ui` dev-dependency) | `fpgamap`, `scope-core` | yes (alloc) | host tests; the round trips against the fw encoders are in `ui` (`frame_dump_tests`, `tests/display_mock.rs`) |
| `scpi` | SCPI / IEEE 488.2 command engine (error queue, compound messages), transport independent | - | yes, no alloc | host tests |
| `usbd` | GD32F303 USBD bus driver for `usb-device` (derived from stm32-usbd 0.8.0, MIT): register and packet-RAM access behind the `Hardware` trait (`ChipHardware` on the chip, a model in the host tests) | - (tests: `usbmsc`) | yes | host tests on the register model |
| `usbmsc` | USB Mass Storage class (SCSI over Bulk-Only Transport) for `usb-device`, derived from usbd-storage 4.0.0 (MIT, apohrebniak): ScsiCommand::PreventAllowRemoval, the status of a refused WRITE with its last data packet; the drive of the app; the library's own tests run in `cargo test --workspace` | - | yes | host tests |
| `testdata/recorded` | the proc macro `#[recorded("FILE")]` for host tests that read a data file (section on test data below) | - | no (proc macro) | - |
| `usbtmc` | USBTMC 1.0 + USB488 device protocol state machine (the USB stack glue is in `fw`) | - | yes | host tests |
| `memmove` | `memmove` and its ARM run-time ABI names (strong symbols: this code, 100 B, is linked in place of the copies of `compiler_builtins`, 1.4 KB), used by `fw`; the module `hot` is placed in the fast flash by `fw/memory.x` | - | yes | host tests |
| `memloops` | `memcpy`, `memmove`, `memset`, `memcmp` and their ARM run-time ABI names as short loops (strong symbols: this code, 108 B in the bootloader, is linked in place of the copies of `compiler_builtins`), used by `boot` and `../ramloader`, never together with `memmove` | - | yes | host tests |
| `console` | CDC-ACM console: parsing only, one ASCII command per line -> `Action`, reply text (`reply/`), the main-loop time histogram of `LOOP?` (`loop_stat`) | `scope-core`, `ui`, `fpgamap`; tests: `app`, `fpga-model` | yes | host tests |
| `dmm` | DMM model: frame reader / decode, range plans, OL, the texts of a reading (`text`: screen and data log) | `scope-core` (the text buffer) | yes | host tests vs a chip model |
| `crc32` | the one CRC-32 of the app (zlib form, two table steps per byte): settings clusters, the journal of the user drive, reference waveforms, FPGA image check, console replies | - | yes | host tests against the bitwise definition and the check value |
| `usb-disk` | the user drive as a USB disk of the PC (`Disk`): the SCSI answers, the PC's session, the refusal of a write that would damage `SYSTEM/TABLE.BIN` or comes from a stale mount; the memory behind it is a `BlockDevice` | `fat`, `usbmsc` | yes | host tests on a RAM disk; with the USB driver and the flash driver in `fw` |
| `fat` | minimal FAT12 layer for the SPI0 user drive `1:`; FAT and directory writes go through a journal in the unused sectors 1 to 62 (`src/journal.rs`); the two rules that refuse raw writes of a PC over USB (`table_guard`, `session_guard`) | `crc32` | yes | host tests on a drive image in the device's format and mkfs.fat images, a power cut at every flash operation |
| `files` | the file saves: what every save to the user drive shares, over the drive and the FPGA bus, and the CSV text (`csv_text`); knows no screen | `fat`, `dmm`, `scope-core`, `fpgamap`, `settings`; never `ui`; tests: `fpga-model`, `crc32` | yes | host tests on a RAM image of a drive |
| `drivers` | the chip drivers the app and the own bootloader share, one source: clock and watchdog, ports and pin modes, the power key, the battery ADC, the SPI0 NOR flash with the user drive, the SPI1 configuration flash of the FPGA; it holds no `static`; modules: `drivers/README.md` | `usb-disk` (its trait `BlockDevice`, with the feature `mass-storage` only), `crc32` (`config_flash`) | yes | the user drive and the NOR transfer on the host doubles in `fw`; those of `adc` beside it |
| `boot` | own bootloader: checks the app record and starts the app; with the System key held, after 3 restarts by the watchdog in a row or without a valid app it opens a USB serial port instead, takes the image of the RAM loader there and starts it. It writes no flash. Image: `cargo build --profile boot -p hds307s-boot` | `settings` (restart count, loader image and its take); on the chip `usbd`, `drivers`, `memloops`; tests: `console`, `usbd` | yes (logic) | host tests |
| `fpga-cosim` | host-only bus over the co-simulation model of the real FPGA design (`fpga/scope/verify/cosim`), and its time as the test clock; empty on the target | `regs`, `model-library` | no | host tests of `fw` with the feature `cosim`; never part of the firmware |
| `model-library` | host-only: loads a Verilator model built as a shared library (`loader`), and a design seen from its balls (`Design`: find, set, get, advance time; its C side is `model-library/ball_shim.h`); empty on the target | - | no | used by `fpga-cosim` and `lvds-adc`; never part of the firmware |
| `lvds-adc` | host-only model of the ADC of the LVDS board (`docs/developer/50-lvds-board.md`) at the balls of any design: bus cycles of the MCU, set-up bus with a record of every pin step and word, sample clock, the clock chip of the second board (`docs/developer/51-lvds-board-2202.md`), 16 lanes, faults to switch on; the same samples also as words behind the input registers; `lvds-adc/README.md` | `model-library` | no | host tests with a small lane receiver as the design; never part of the firmware |
| `fpga-model` | host-only model of the FPGA register file: one bus double for all host tests | `regs` | no | host tests; never part of the firmware |
| `settings` | saved settings `SYSTEM/NSETUP.BIN` on the user drive (two clusters A/B; the calibration file `TABLE.BIN` is never written); shared with the bootloader: `crash_count` (restarts by the watchdog), `loader_image` (header and check of the RAM loader's image), `loader_take` (the take of that image row by row) | `fat`, `crc32`, `scope-core` | yes | host tests on the drive dump |

Directories that are no members of this workspace:

| directory | role | depends on | `no_std` | tested how |
|---|---|---|---|---|
| `vendor/usb-device` | the `usb-device` 0.3.3 crate, vendored with one change (string-descriptor language list 16 -> 1, saves about 480 B of RAM; `mcu/Cargo.toml` `[patch.crates-io]`) | - | yes | not run here |
| `../ramloader` | the RAM loader, its own workspace beside `mcu/` (own `Cargo.lock` and target). Library half (`protocol/`, `engine/`, `layout`, `areas`, `formats`, `cdc`, `usb`, `runtime` and more): the serial protocol (frame codec with a streaming parser that finds frames among garbage, request and reply types of every command, sequence rules), the area map, the write engine (CHECK and WRITE for APP, DRIVE, FPGA_A/B, BOOT and COMMIT for the bootloader, over traits, tested on a flash double), the run-loop timing logic and a USB serial device (`cdc`: endpoint 0 and one CDC-ACM function, on the polling driver `usb`); `no_std`, no alloc, `forbid(unsafe_code)`. Binary half (`src/main.rs`, `start.rs`, `chip.rs`, `run.rs` and the register code `gpio`, `clock`, `spi`, `fmc`, `adc`, `run/usb_registers`): own vector table and RAM start-up, the loader's own chip drivers and the USB serial run loop, so it uses the hardware crates. Details and wire format: `../ramloader/README.md` | binary: `memloops`, nothing else of `mcu/` | yes, no alloc, `forbid(unsafe_code)` (lib) | host tests |
| `../ramloader/host` | the protocol and write engine of the RAM loader as a program of the PC, over the flash double of the engine tests with its chips in files; for tests of the host tools, never in the image (usage: `installer/ramloader/host/README.md`) | `ramloader` | no | `tests/pipe.rs`: every request through the pipe, the files compared |
| `host` (package `uirender`, own workspace) | renders `ui` frames to PNG (`cd mcu/host && cargo run --release -- --help` lists its options; `--fresh-check` compares the product screens with saved pictures); its `.cargo/config.toml` fixes the target `x86_64-unknown-linux-gnu` (a PC of another architecture changes it) | `ui`, `console`, `dmm`, `scope-core`, `fpgamap`, `dump-collect`; tests: `recorded` | no | `cargo test` in `mcu/host`; runs on a PC |

Data flow: keys and USB (SCPI via USBTMC or the console) -> `ui` / `scpi` -> `fpgamap` (register values, wide
values) -> EXMC bus -> FPGA. Records come back through the host read-out FIFOs -> `fpgamap` (spans, measurements, FFT)
-> `ui` overlay -> FPGA compositor -> LCD (docs/developer/34-take-plan).

Console word `SHADOW` = a take run (historic word, stays on the wire).

The word `FWHOST` in a comment of `fw` marks code that exists only for the host tests of the firmware: `cargo test -p hds307s-fw`
builds the crate for the PC, and `fw/src/console_cmd/host_harness.rs` runs its boot and its passes on the register model. The text
protocol of that harness begins its lines with the same word.

## Layers and rules

![The layers of the firmware: keys, SCPI and console give commands to the app, below it services, tasks and drivers](img/layers.svg)

| layer | parts |
|---|---|
| front-ends | keys (`keypad` + `app::keyrep`), SCPI tree (`scpi` engine), console parser (its diagnostic arms go straight to drivers / `diag`) |
| app | `Command` -> `App::apply(cmd, ports)`; `App` = user / acquisition `Setup`, screen mode, last measurements, AUTO passes, Trigger Center wait, DMM request, `GenSettings`; `controls`, `scpi_tree`, `scpi_link`, `keyrep`, `timers`, `low_battery`, `save_guard`, `loophold`, `scangate`, `diag`, `crash_record` (host-tested) |
| services | `ui` (draw only); `fpgamap`: sequences over `Bus` (start, window, phase, front end, gen, image, glass); `settings` / `fat`, `usb-disk`, `dmm`, `usbtmc`, `scpi`, `console` (parse + reply text) |
| tasks (`fw`) | `TakeRunner` (`fpgamap::take_run` on the field `arena` of the fw static `STAGING`, `FifoIo`), `Sweep`, `CsvIo`, `ShotIo`, `Saver`, `RefIo`, `ScreenWait`, `DmmLink`: struct + poll |
| drivers | `fw`: `fpga_bus` + `dma`, `keypad`, `usb` (crate `usbd`), `dmm_link`, `uptime`; crate `drivers`: `clock`, `gpio`, `ports`, `power`, `adc`, `drive_flash` (SPI0), `config_flash` (SPI1), `usb_drive` |
| `main.rs` | boot, build the state structs, the fixed schedule of pass functions (<= 800 lines) |

The nine rules, as they hold in the code now (rules 1, 5, 6, 8, 9 and the `main.rs` size are checked by
the code gate, `toolchain/check/code_gate.sh`: its checks `arch` and `sizes`):

1. Only `mcu/fw`, `mcu/drivers`, the chip modules of the own bootloader (`mcu/boot/src/{chip,rescue,run,start}.rs`) and the binary of the RAM loader name `gd32f3` / `cortex_m` (script check 2).
2. Only `main.rs` and the drivers own peripherals: `main` holds every driver in the one `Hw`, and no file of
   `fw/src/pass/` names a `pac` type or `FpgaBus`. A pass function takes the drivers it uses (the FPGA as `&mut impl Bus`,
   others as `&mut Dma`, `&PortB`, .. or as the bundles `Time`, `Store`, `Io` of `pass/state.rs`). It takes `&mut Hw` only
   when it uses several drivers or calls a function that does.
3. One `Bus` trait: `regs::Bus` (re-exported as `fpgamap::Bus`; plus `Burst`, the FIFO read into a slice); `usbd::Hardware` is the USB register
   access, not a second FPGA bus.
4. Front-ends (keys, SCPI, console) produce requests and write no register: `app`, `scpi` and `console` name no `Bus`
   outside their tests. Every start and every RUN/STOP of the acquisition comes from a method of `App`
   (`App::start_shown` is the one caller of `Ports::start`): what a user asks for is a `Command` for `App::apply` or a key
   for `App::key` / `App::key_after_menu`; a start with its own sequence (image load, Self-cal step, console restart) is a
   `Start` for `App::start`. The console's diagnostic arms (`fw/src/console_cmd/`) alone go straight to drivers and
   engine, by design; they too start the acquisition only through `App`.
5. A `static` in `fw` carries a one-line reason: ISR-shared, debugger-read, buffer >= 1 KB, taken-flag, static-lifetime (a value an API borrows as `&'static`; script check 5; the
   statics of other crates are not scanned).
6. The pure analysis modules (`measure`, `meas_stream`, `fft_mcu`, `interp`, `decode::uart`, `decode::level`, `wave_math`, `chan_math`, `hold`) do not name `Bus`:
   `scope-core` has no path to `fpgamap` and takes from `regs` only the generated field packers, `TRIG_LATENCY` and `board::HAS_INTERLEAVE`, no address (script check 3).
7. Console reply text is built in `console` (host-tested): a reply builder takes plain values and
   returns a `ReplyText`, not written yet. `console_dispatch` owns the one `Line`; the fw handlers get it by reference,
   write a builder's reply into it (`Line::say`) and format nothing themselves.
8. No `<file>.rs:<line>` reference in a comment (script check 4).
9. Placement by the module patterns of `memory.x`, never by a function name and never by a `link_section` attribute: a
   function on the other side than its module moves into a submodule `cold` or `hot` (see "Hot / cold flash placement").
   The one `link_section` places data: `.preserved.FAULT_RECORD` in `fw/src/fault.rs`. Script check 6 reads the release ELF
   (FAIL when missing): no symbol of a cold-list pattern below 0x08040000, no hot-list symbol (pass_*, `TakeRunner::poll`,
   `Sweep::step`, usb, `pass_draw`, main, SIN_Q) above it.

The task layer: `TakeRunner`, `Sweep`, `CsvIo`, `ShotIo`, `Saver`, `RefIo`, `ScreenWait` are structs with a `poll` / `step`;
`fw/src/task.rs` names the `Task` trait. Each poll keeps its own arguments by decision: no common
`poll(&mut self, ctx)` and no task ctx struct.

## State structs and the loop schedule (`fw/src/pass/state.rs`, `fw/src/main.rs`)

`Hw` (drivers and the peripheral blocks the loop still names) and `State` are defined in `main.rs`; `Hw` stays a local of `main`. The state is cut by owner into six
structs held in the one `OWNERS` static (installed once by `main` through `boot::init_*`, then used only by the
single-threaded main loop); `State` also holds the console and the cross-pass hand-offs (`Pending`). `main_pass` splits it into disjoint borrows (`Hw`, `Work { acq, ui, usb, files, pending }`, `PowerState`, `DiagState`, the console); each pass function takes the ones it needs, and after `pass_power` the `Pass { now, ms }` time by value.

| struct | owns |
|---|---|
| `AcqState` | `app` (`app::command::App`: user + acquisition setup, screen mode, last measurements, AUTO passes, Trigger Center wait, DMM request, GEN screen state; the one copy, keys and SCPI both go through `App::apply`), the `Acquire` engine with the one read-out arbiter (`Acquire::readout`; its window codes stay in the `READOUT` buffer), calibration record, `TakeRunner` + its loop state, loop hold, Self-cal run, run FFT switches |
| `UiState` | key repeater, `Menu`, cursors, timers, the band `Sweep`, DMM screen, About page, note line, progress bar, what the top bar last showed |
| `UsbState` | the USB device (`UsbDevice`) with its classes (USBTMC, CDC serial, mass-storage `Scsi`) and the `Disk`, the SCPI session + `Instrument`, the 64 B CDC receive buffer with its feed position and length, the CDC transmit queue, `ScreenWait`, the host block-write count and the ms it last changed (`pass/state.rs` `UsbState`; the `Console` and the pending reboot are not in it) |
| `FileState` | settings `Saver`, `RefIo`, the factory calibration copy (`CalibIo`), picture and CSV saves (`Exports`), the data log (`Logger`), the arbitrary-wave load (`ArbLoad`), the Shot key mark and the power-off time that stops file steps |
| `PowerState` | battery reading and poll, low-battery cutoff, auto power-off |
| `DiagState` | LOOP? pass statistics and take-run step times, FPGA event counters |

Each loop pass runs these functions in this order (details: `main_pass` in `main.rs`): `pass_power` (kick, time, power key, battery),
the lock poll of the FPGA clocks (`lock_poll`, every `fpgamap::lock::POLL_MS`), `pass_keys` (key scan -> `menu_key`), `pass_timed`
(menu timeout, loop hold), `pass_measure` (measure tick), `pass_events` (FPGA events register), `pass_tasks` (Trigger Center,
Self-cal, autoset, scanned phase, reboot), `pass_usb_poll` (USB device poll, CDC bytes), `console_dispatch` (console lines: one
match over the nested `console::Action` domains, one handler per domain in `fw/src/console_cmd/`), `pass_usb_service` (USBTMC
messages with their SCPI execution, the start of a screen read-out), `pass_take_run` (take run steps, span upload, run count and
next start), `pass_usb_resume` (the suspended screen read-out resumes, CDC transmit, the step of the running mass-storage
command), `pass_menu_act` (host drive writes noted, decode list page, menu actions), `pass_files` (settings / reference /
screenshot / CSV / log saves), `pass_draw` (band sweep). Every step is bounded; the watchdog is kicked in `pass_power` and inside the long waits.

## Hot / cold flash placement (`fw/memory.x`)

The GD32F303 runs zero-wait only below 0x08040000. `memory.x` places code by module name (rule 9); its header has the rule:

- Fast block (`.rodata_fast`), right behind the vector table: read-only tables, every module named `hot`, and whole modules that
  run in every pass (`fpgamap`, `scope_core`, `regs`, `ui`, `app::controls`, drawing, the USB stack, the passes of `fw`).
- Cold list (`.text_fmt_slow`), behind all other code: every module named `cold`, and whole modules that run on an event
  (`core::fmt`, `scpi`, `app::scpi_tree`, `console_cmd`, `console::reply`, the generator and multimeter pages, files, stored
  settings). It comes first in the script and wins over the fast block.
- Names that no module holds stay named: the compiler's helpers (`__aeabi*`, `mem*`, ..), the interrupt entries (`USBD_*`) and the
  name rule `pass_*` of the pass modules.

A function that runs on an event goes into the submodule `cold` of its module and needs no new pattern; a new module that is
cold as a whole gets one line in the cold list. The link fails when the fast block ends less than 4096 B below 0x08040000 (an
ASSERT of `memory.x`). `toolchain/flash/stack_frames.sh` prints that margin and fails when a hot symbol (`SIN_Q`, `main`,
`TakeRunner::poll`, `Sweep::step`) lies above the limit, a symbol of the cold list lies below it (script check 6), per-band
draw code calls slow code that the allow-list of `memory.x` does not name, or a frame is > 1 KB (`main` <= 2 KB).

The linker keeps one copy of functions and literals with equal bytes (`fw/build.rs`). The copy lies where the first of them in
link order belongs; when that is the slow flash for a function of the hot path, `stack_frames.sh` reports the slow call. Two
names can therefore have one address in the symbol list and in a back trace.

## Optimization levels and marks (`Cargo.toml`)

The release level is "z" (size); `Cargo.toml` names the packages at "s" with the reason. A generic function takes the level of
the crate that instantiates it, so the per-sample and per-step functions that `hds307s-fw` instantiates (`TakeRunner::poll`,
the pops and spans of `fpgamap`) carry `#[optimize(speed)]` at their definition.

- `optimize(size)` stands only in a crate at "s", on code that runs on an event; in a crate at "z" it changes nothing.
- `inline(never)` stays where the image differs without it (a frame, the placement, one copy for several callers).

The firmware image is built in `mcu/fw`, whose `.cargo/config.toml` compiles `core` and `compiler_builtins` from source for size and
turns a panic into one trap instruction. The target file beside it is the one of rustc with one change: functions keep no frame
pointer, which nothing here reads and which costs flash in most of them; a compiler flag cannot switch it off. The copy, fill and
divide helpers of that `core` are shorter than the ones shipped with rustc and can be slower. So a change of them is judged by rates
measured on a scope: 16K FFT pictures per second, time of the main loop, UART decode at 2 Mbaud, a file copy over USB.

## How the firmware talks to the FPGA

The register interface is docs/46 (interface v3), the one FPGA map. The crate `regs` (`fpgamap::regs`) is generated at every
build that changes an input: `mcu/regs/build.rs` runs `python3 -I -B mcu/regs/gen_regs.py <OUT_DIR>/regs.rs`,
which reads `fpga/scope/regmap_v3.py` (no committed copy, so the MCU map is always the FPGA map of the same tree;
the build needs python3). The firmware enables scope features only on an FPGA image whose 0xBE reads 0x53C4 and
whose map_rev (0x04) equals the generated `MAP_REV_V3` (`fpgamap/src/image.rs` scope_image). Write order rules (wide values, APPLY rows): docs/46 §0.

## Build, test, check, package, flash

Host tests (on a PC):

    (cd mcu && cargo test --target x86_64-unknown-linux-gnu --workspace --exclude hds307s-fw)   # all crates but the firmware
    (cd mcu && cargo test --target x86_64-unknown-linux-gnu -p hds307s-fw)                      # the firmware's boot and loop
    (cd mcu/host && cargo test)                                                                 # the PC renderer (own workspace)

They need `python3`, `dosfstools` (`mkfs.fat`, `fsck.fat`), `mtools` and `git` on the PC, and no instrument.

The bootloader `boot` builds in the published tree too: its reset stub is `boot/src/reset_stub.S`, own source, and no file outside
`mcu/` is read. Checked: `cargo build --profile boot -p hds307s-boot` on a copy of `mcu/` and `fpga/` with only the
published `toolchain/flash` files (`link_cold.py`, `flashmap.py`, `hot_calls.py`) gave the same image as the authors' tree.

Left out in the published tree: 33 tests of the first command and 1 more of the third, listed as `ignored, needs FILE, not
published`. Their files are recordings of the authors' instrument, vendor data or large outputs, and they carry
`#[recorded("FILE")]` (`testdata/recorded`). In the authors' tree they run and fail when a file is missing. The checks that
follow the instrument's calibration record run in both trees on a made-up record as well. (One more test of the first command, a long
measurement, and one of the second, a tool entry, are ignored in every tree.) One left-out test can be run anywhere: make its 15 MB file
with our reference model, in a new directory OUTDIR (about 15 s), then ask for the ignored test:

    python3 -I fpga/scope/verify/trigger/ref_model.py OUTDIR mcu/testdata/trigger_vectors.txt
    (cd mcu && cargo test --target x86_64-unknown-linux-gnu -p fpga-model replays_the_reference_vectors -- --ignored)

Firmware (needs the rustup toolchain of `mcu/rust-toolchain.toml`: latest nightly + `thumbv7em-none-eabihf` + `rust-src`;
`cargo` must be the one of rustup, the cargo of a Linux distribution has no such target):

    (cd mcu/fw && cargo build --release)

This image alone is built with three LLVM options (`mcu/.cargo/config.toml`). One of them, `-arm-promote-constant`, stores small constants inside
the function that uses them and can, by a fault of LLVM, store one twice. The build itself checks that: its linker
`toolchain/flash/link_cold.py` refuses such an image and names the function (for a finished ELF: `link_cold.py --check-promoted ELF`).

Output: `mcu/target/thumbv7em-none-eabihf/release/hds307s-fw` (ELF).

Stack-frame + placement check of the release ELF (exit 1 on a frame > 1 KB outside the allowed list, or a hot symbol
above 0x08040000; it prints the fast-flash margin; needs `objdump`, `nm` and `readelf` of the binutils for `arm-none-eabi`, and gawk):

    sh toolchain/flash/stack_frames.sh

The host side of the RAM loader is `installer/cli/reowon.mjs` and the page `installer/webinstall/install.html`; how to install a release
file (`reowon-<board>-update-<version>-<build id>.upp`, one for each board): `installer/INSTALL.md`. The SWD flash script named below is not published.

The app writes neither its own flash nor the FPGA images. The RAM loader does (`installer/ramloader/README.md`): a program in RAM with its
own USB serial port. The running app takes its image over the console (`RAMLOAD`, `RAMLOADW`, `RAMLOADGO`:
`mcu/console/README.md`), checks it and starts it; `reowon.mjs` or the page then backs up the
flash. Both take all of it out of the one release file: the loader they start, then the bootloader, the app and the FPGA image
they write (`reowon.mjs start FILE`, `reowon.mjs install FILE --backup DIR`).

FPGA images: slot A (offset 0 of the configuration flash) is the power-on image and the one an update writes. An update
restarts the main chip only, so at its start the app compares slot A with what the FPGA loaded and reloads it, at most once
per start; a running image without the reload trigger is reported, `FPGA?` and `:SYST:ERR?` then ask for switching off and
on (`mcu/fpgamap/src/start_image.rs`). Slot B
(`mcu/fpgamap/src/image.rs` SLOT_B) holds the restore image, reached through the jump record at 0x0D0000 when slot A is
broken (docs/18); the loader writes slot B only with the unfreeze flag, and the record itself when slot B is whole.

Flash over SWD (ST-Link + openocd; a step with the physical device - read docs/17 first). The SWD flash script of the
authors' toolchain (not published) takes the release ELF and refuses a real flash without a `--dry` run of the same image
in the last 30 minutes.

## Test data (`mcu/testdata/`)

| file | what | read by |
|---|---|---|
| `record.rs` | made-up calibration record in the layout of `SYSTEM/TABLE.BIN` | tests of `scope-core`, `fpgamap`, `fat`, `files`, `fw` |
| `drive.rs` | made-up image of the 8 MB user drive with that record | tests of `fat`, `files`, `settings`, `fw` |
| `garbage.rs` | random byte changes for the parsers | tests of `fat`, `files`, `console`, `scpi`, `usbtmc`, `scope-core` |
| `arb_staircase*`, `mask_*`, `trigger_serial.txt`, `trigger_spi.txt` | small inputs and expected results of our own scripts | `files`, `scope-core` |
| `recorded/` | the attribute `#[recorded("FILE")]` for tests on the files below | all crates |
| not published: | | |
| `TABLE.BIN` | the calibration record of the authors' instrument (user drive) | recorded tests of `scope-core`, `fpgamap` |
| `reported.bin` | dump of the user drive | no test any more |
| `nsetup_v6_m37.bin` | settings file written by an earlier build | `settings` |
| `frame_screen0.txt`, `shot_main.txt` | screen dumps, output of our own code | `ui` |
| `trigger_vectors.txt` | trigger vectors of the reference model (15 MB) | `fpga-model` |

Two more files of the authors' instrument are kept outside `hds307s/`, in `work/testdata/` of the authors' repository (tracked there, never
published): `calib_master.bin` (the calibration record again, internal flash from 0x0807D000: status record, calibration master at +0x800;
read by `scope-core/src/fe.rs` and `fpgamap/tests/unit_vectors.rs`) and `awgu/tab_*_arb_*.hex`
(the 16 arbitrary-waveform tables of the original firmware; read by `scope-core/src/gen.rs` `arb_formulas_match_recorded_tables`). The tests
that read them name them in `#[recorded(..)]` (`../../work/testdata/..` from `mcu/`). The published tree tests the same 16 shapes against
values worked out from the formulas (`gen.rs` `arb_shapes_at_known_points`, script `testdata/arb_points.py`).

Module-local vectors live next to their module (`mcu/scope-core/src/testdata/`).
Generators: `fpgamap/tests/vectors/` and `scope-core/src/testdata/interp_vec.txt` come from test generators of the authors' toolchain (own design, not published; interp_vec.txt = recorded vectors of the removed FPGA INTERP Resampler, generator deleted).
The front end is checked against the unit. `fpgamap/tests/vectors/fe_*.txt` = unit records of
a unit script of the authors (settings read back, gen stimulus, `SHADOWM?` numbers, raw codes, the `FE?` words, the `SCAL?` correction);
host test `fe_unit_vectors` (`fpgamap/tests/unit_vectors.rs`) re-judges each row's bound and asserts `front_end(selfcal::corrected(master, correction),
settings)` == the row's `FE?` words. Nothing in this tree runs code of the original firmware.

## Reference waveforms R1-R4 (`SYSTEM/NREF.BIN`)

- File: 4 x 4096 B clusters on the user drive, cluster n = slot R(n+1); made only at boot before USB starts (zeroed =
  all empty), later only in-place cluster rewrites on a user Save. No A/B copy: a torn slot fails its CRC = empty.
- Slot record (LE, `fpgamap::refwave`): 0..4 "NREF", 4..6 version, 6 source channel, 7 V/div index, 8 time/div index,
  9 probe index, 10..610 the 300 column words `{top, bottom}` (FPGA REF layer word), 610..614 CRC-32 of 0..610, rest 0xFF.
- Display = a call, not a state: On loads the slot from the file and uploads it to the FPGA REF RAM (empty slot -> Off +
  "R<n>: No waveform saved"); Off = one ref_show write. Every slot is Off at boot and after every FPGA image load; the
  MCU keeps no REF word copy (the file is the copy, `mcu/files/src/refs.rs`).

## Resources of the firmware image

The release image `hds307s-fw` at commit `98bf3f2d7e` (the build the merge gates measured; the flash end, `.data` and stack lines
below are the gate output). `ELF` = `mcu/target/thumbv7em-none-eabihf/release/hds307s-fw` of
that commit; the commands run from the directory that holds `mcu/` and `toolchain/`.

| resource | measured | limit | margin | command |
|---|---|---|---|---|
| fast flash (zero wait, below 0x08040000) | hot section ends at 0x08039df8 | 0x08040000 less 4096 B = 0x0803f000 | 21000 B | `sh toolchain/flash/stack_frames.sh` |
| code above 0x08040000 (`__etext` less 0x08040000) | 16360 B | | | `sh toolchain/flash/stack_frames.sh` |
| total flash, app and its initial data | ends at 0x0807713c | 0x0807d000 less 4096 B = 0x0807c000 | 20164 B | `sh toolchain/flash/stack_frames.sh` |
| static RAM (`.data` 28 B, `.bss`) | 51432 B (RAM end 0x2000ff00 less `_stack_start` 0x20003618) | 51968 B budget | 536 B | `arm-none-eabi-size -A ELF`, `arm-none-eabi-nm ELF` for `_stack_start` |
| stack region (below the statics, 1024 B guard at its base) | 12824 B | at least 12288 B | 536 B | `sh toolchain/flash/stack_frames.sh` |
| worst single stack frame | `main`, 1192 B | none for `main`, 1 KB for any other | | `sh toolchain/flash/stack_frames.sh` |
| loop time per pass, UART and CAN decode on | 99 % of the passes at most 5 ms | | | console `LOOP?` on the scope |

The stack has one rule: 4096 B of it stay unused on the deepest path, because a stack that runs out restarts the scope in the
middle of its use. The rule is checked in two places. The build check wants a stack total of at least 12288 B: the longest call
path, 7668 B in the build of `26396bb6aa` with the interrupt and the fault handler on top, plus the 4096 B, rounded up. That path is an estimate from
the built image and not a proven bound, and the check does not see when a change makes a call path deeper. The second check does:
on the scope the console command `LOOP?` reports `stack free`, the lowest value since the last reset, and it must be at least
4096 B after a run that used the functions of interest. Flash per crate, in bytes of symbols (`python3 toolchain/flash/size_diff.py --crates ELF`;
fast = below 0x08040000, slow = above; the sections also hold padding and unnamed data, so the sum is below the section sizes):

| crate | fast | slow | total |
|---|---|---|---|
| `hds307s_fw` | 40310 | 63758 | 104068 |
| `scope_core` | 70468 | 32598 | 103066 |
| `ui` | 44061 | 20741 | 64802 |
| `fpgamap` | 33680 | 13284 | 46964 |
| `app` | 11348 | 29538 | 40886 |
| `files` | 3764 | 13050 | 16814 |
| `fat` | 0 | 9963 | 9963 |
| `console` | 182 | 7873 | 8055 |
| `scpi` | 0 | 8046 | 8046 |
| `settings` | 0 | 7829 | 7829 |
| `usb_device` | 4674 | 0 | 4674 |
| `core` (the Rust library) | 2628 | 1564 | 4192 |
| all other symbols (`(local)`, `compiler_builtins`, drivers, `dmm`, USB classes, `libm`, ...) | | | 22656 |
| sum of all symbols | 225339 | 216676 | 442015 |

The bootloader (`hds307s-boot`) has the flash region 0x08000000 to 0x08005800 (0x5800 B, `boot/link.x`); its size is taken from the
bootloader build (`arm-none-eabi-size -A <boot ELF>`), not from the gate output above.

## Rules the code enforces

- Architecture gate: `toolchain/check/mcu_arch.sh` (target crates only in `fw`, no forbidden Cargo edge and no `Bus` in
  `scope-core`, no `.rs:<line>` comment reference, a reason on every fw `static`, the hot and cold symbols of the release
  ELF on their side). `toolchain/check/code_gate.sh` runs it without the ELF check, `stack_frames.sh` runs all of it.
- Flash size: the app must fit APP_MAX = 0x76FF0 B (the FLASH LENGTH of `mcu/fw/memory.x`; the authors' packaging script asserts it, so the
  app ends at 0x0807cff0 at the latest), and the gate (`stack_frames.sh` TOTAL-FLASH) wants its end 4096 B below the status page 0x0807d000; the hot section must end 4096 B below
  0x08040000 (an ASSERT of `mcu/fw/memory.x`: the image does not link).
- Stack: no single frame > 1 KB (keeps an overflow close to the 1024 B MPU guard at the RAM base, `mcu/fw/src/stack_guard.rs`;
  `stack_frames.sh`, which also checks the stack total: the rule of 4096 B unused stack above). `main` is exempt: it is the bottom
  frame, entered with the whole stack free. The stack lies below the statics: an overflow never reaches them.
- Device-facing names: the USB product string, the product name of the USB disk (manufacturer "Re:OWON") and the second field of `*IDN?` =
  `OWON,HDS307S,<serial>,Re:OWON-<version>` are the name of the model (`mcu/scope-core/src/model.rs`); host tools match them.
