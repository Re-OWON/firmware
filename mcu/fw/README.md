# fw (`hds307s-fw`)

The firmware of the GD32F303 (Cortex-M4F, target thumbv7em-none-eabihf). The bootloader starts
it at the FLASH origin of `memory.x`, which also holds the flash and RAM layout. Crates it
joins: `fpgamap` (register sequences), `ui` (LCD overlay), `console` (CDC console), `app`
(user and acquisition state), `usbtmc` and `scpi` (USBTMC and the SCPI engine).

## Build and update

- Build, cwd `mcu/`: `~/.cargo/bin/cargo build --release -p hds307s-fw`. The stack-frame budget
  check in `toolchain/flash/` and the flash tool there complete it; the unit is flashed over SWD.
- Update path without SWD: the RAM loader (`src/console_cmd/ram_loader.rs`). Without a valid app
  the bootloader itself offers the drive over USB (`mcu/boot`, rescue).

## Main loop and state

`main` is single threaded. `boot` builds the state structs, then `main_pass` runs a fixed
schedule of pass functions; every step is bounded so one pass stays short, and the watchdog is
kicked per pass. The order of `main_pass` must stay: the hand-offs of `Pending` and of the
owners rely on it; each position has its reason beside it.

- State = `Hw` (the drivers, a local of `main`), the owner structs of `src/pass/state.rs`
  (`AcqState`, `UiState`, `UsbState`, `FileState`, `PowerState`, `DiagState`, plus the decode job
  and the console, in the one `OWNERS` static, taken once by `take_owners`) and `Pending` (the
  cross-pass hand-offs, a local of `main`; each field names its producer and consumer pass).
- `pass_power` returns `Pass` (the time of the pass); the later passes get it by value.
- Each pass function takes only the owners it uses: `main_pass` splits `State` into disjoint
  borrows, and no function takes `State`, the console handlers included. The pass functions live
  in `src/pass/`.
- The application state (`app::command::App`: user and acquisition setup, screen mode, last
  measurements, AUTO passes, Trigger Center wait, GEN screen state) is owned by `AcqState.app`;
  keys and SCPI both reach it through `App::apply` (crate `app`).

## Stack guard (`src/stack_guard.rs`)

The stack lies below the statics (`memory.x` `.stack`): it grows down from `_stack_start` (the
start of .data) towards `_stack_end` = the RAM base. An MPU region with no access covers the
lowest `_stack_guard_size` bytes (1024 B), based at the RAM base, so it is aligned to any size by
construction. A deeper stack access faults on the guard; an access that jumps over it lands below
the RAM base (outside RAM), never on the statics, which are above the stack top.

- The MPU of this part has 8 regions (MPU_TYPE 0x800). `enable` disables every region but the
  guard, counting them from MPU_TYPE DREGION: RASR is unknown at reset on ARMv7-M and a
  bootloader ran before the app.
- The fault: a data access to the guard raises MemManage, which is not enabled and escalates to
  HardFault. HFNMIENA = 0 turns the MPU off inside HardFault, so the exception entry stacks into
  the guard RAM and `fault.rs` writes `FAULT_RECORD` (CFSR MMFSR shows DACCVIOL / MSTKERR). The
  guard RAM below the faulting SP is the HardFault handler's stack: a frame that crosses deep
  into the guard leaves the handler little room.
- HYPOTHESIS: a deep frame makes the entry stacking run below RAM and the core locks up until the
  watchdog resets it, without a record; a crash-reset test with a deep frame would show it
  wrong. The statics stay intact either way.
- One stack rule: 4096 B stay unused on the deepest path, so that a path nobody has tried yet does
  not reach the guard. The stack-frame budget check in `toolchain/flash/` fails below 12288 B of
  stack (`_stack_start` minus the guard top); it does not see the depth of a call path. On the
  scope `stack free` of the console command `LOOP?` must be at least 4096 B. A crash-reset stack test sets SP to `_stack_end` +
  `_stack_guard_size` (0x400), the guard top: the next push faults.

## Crash handling (`src/fault.rs`)

Rule: no watchdog reset while a debugger is connected, because it would end the session. The
free watchdog (FWDGT) cannot be stopped once the bootloader started it, so every crash path
(HardFault, unhandled interrupt, panic) ends in `stop_here`:

- Debugger attached (DHCSR C_DEBUGEN): BKPT halts the core; FWDGT is held while halted
  (DBGMCU_CR FWDGT_HOLD, set by the debugger configuration), so the unit stays on and the
  debugger sees the crash.
- A debugger was used this power cycle but is gone (DBGMCU_CR FWDGT_HOLD is still set; DBGMCU is
  reset only by power-on): `stop_here` keeps reloading FWDGT, so the unit stays on until a
  debugger attaches.
- No debugger since power-on: no reload, FWDGT resets the core, the bootloader's reset stub
  raises PA1 again and the unit reboots; the third restart in a row ends in the USB rescue of
  the bootloader (settings `crash_count`).

A panic is a trap instruction (`udf #254`), so it arrives as a HardFault. `CRASH?` prints its address,
then up to four calls found by a scan of the stack for return addresses. The first address is exact. One
of the others may be a leftover of an earlier call: then the function its call enters is not the one
that holds the address before it (`arm-none-eabi-objdump -d` of the ELF shows both).

## Handover (`src/handover.rs`)

The bootloader leaves PRIMASK 1, VTOR at its table, the clock up, PA1 high and the free watchdog
running (from a bare reset `main` starts it, `power::start_watchdog`); the app stops and resets
whatever else may be left (`quiesce`). The RAM-loader start runs the same `quiesce`, copies the
staged image to its link address and branches to its entry (`start_loader`, `copy_and_jump`).
The start code of the loader brings the core to a reset-clean state itself, so the
app path only detaches USB, masks, quiesces and jumps.

## USBTMC (`src/tmc.rs`)

Interface FE/03/01 (USB488 subclass), Bulk-OUT and Bulk-IN 64 B, Interrupt-IN 2 B
(READ_STATUS_BYTE answers). Linux binds it with the usbtmc driver (`/dev/usbtmcN`), VISA sees
`USB0::...::INSTR`. Per pass: `device.poll(..)`, then `service(scpi, instrument)`.

## Host harness (`src/console_cmd/host_harness.rs`)

`cargo test` builds this crate for the host. The harness runs the fw's own `boot` and
`main_pass` over doubles: `fpga-model` `RegFile` as the FPGA bus (`HostFpga`, `Fpga` in
`main.rs`), the SPI0 drive as a RAM image (`mcu/testdata/drive.rs`, `drive_flash.rs` `host`), the
DWT counter and the watchdog (`clock.rs` `host`), the power key (`gpio.rs` `host_power_key`), the
USB classes on the USBD register model with a PC attached (`usb.rs` `host`), and the GPIO ports,
RCU, keypad, DMM link USART and DMA0 on register blocks in RAM (drivers `host`). The harness
keeps no pass order of its own: a harness pass is one `main_pass` at the next fw time step.
Console lines go in, reply lines come out (`Harness::line`): the PC sends the line's packets to
the CDC port and reads its IN endpoint after every pass. Routed: the lines of `Harness::routed`.
The test `fwhost_stdio` (ignored) is the harness as a stdin / stdout console (`--host`).
