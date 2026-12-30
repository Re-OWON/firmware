# Where the facts come from

This is an independent firmware for the OWON HDS307S: our own FPGA design, MCU application and bootloader. To drive a
board that has no public documentation we had to learn how it is wired and what its chips expect. **Many of the board
facts in this tree came from studying the original device and its original firmware.** This page says which ones, and
which formats we keep compatible on purpose.

The published tree holds no program code, FPGA bitstream or memory dump of the original firmware. It does hold facts in
the form of numbers and names: pin lists, register values, tables, text formats and one recorded reply. They are listed here
and on the pages below. Where our own work changed or extended a fact, the row says so.

## How the device was studied

- OWON's user manual of the HDS300 series and its SCPI document for the HDS200 series, which describes only a
  few of the commands. Data sheets of standard chips, and standards such as USBTMC.
- Teardowns of sister models that others have published.
- Reading the flash memories of our own unit, and the files on its user drive.
- Reading and emulating the original MCU firmware (disassembly) to learn the wiring, the start-up order, the tables
  and the complete SCPI command set.
- Decoding the original FPGA bitstream: its interface (pins, registers, clocks) and its behaviour in a black-box
  simulation. It served as evidence of what the board needs; no recovered part of it is used in our design.
- Watching the original firmware work, on the device or in the emulator: screen read-back, a recorded reply, the
  generator's waveform tables.
- Measuring on our own unit with our own firmware.

The notes, dumps and recordings of that work are not published. They cover the FPGA chip database, the original register
interface and FPGA overview, the simulated FPGA behaviour, the flash contents and the display. So an outside reader
cannot re-check the rows below against their source. **HYPOTHESIS** marks what we use but have not proven.

## Facts about the device

They stand on the pages of this section, each with how it was found and how sure it is:

| subject | page |
|---|---|
| chips, MCU pins, keys, display | [Board and chips](board.md) |
| FPGA pins, pad settings, clocks | [FPGA pins and clocks](09-fpga-pinout.md) |
| ranges, relays, offset, calibration record | [Oscilloscope front end](frontend.md) |
| generator | [Generator output](generator.md) |
| multimeter | [Multimeter chip](multimeter.md) |
| power key, battery, charger | [Power, battery and charger](power.md) |
| what lies where in the flash chips; the original FPGA image and bootloader | [Flash layouts](flash.md) |
| screen layout and menus of the original firmware | [Screen and menus](screen.md) |
| USB and commands | [USB and SCPI](usb-scpi.md) |

One set of facts about the FPGA chip stands in the tools: the slice settings of the carry chains (operand ties and
flip-flop settings of an LSLICE in ripple mode), in `toolchain/nextpnr_eg4/eg4_legalize.py`, `RIPLS_SEEN` and
`RIPLS_FF_SEEN`. They come from the decoded original image and from vendor tool builds of our own test designs.

Paths on this page are below `mcu/` unless they start with `fpga/`, `docs/` or `installer/`.

## Behaviour and looks taken over

| fact | where |
|---|---|
| overlay pixel codes and layout, colour registers, upload order | `ui/src/lib.rs`, header |
| the default colours and their names. The Carbon colours are ours, except six registers that keep the default | `ui/src/lib.rs`, `palette`; `fpgamap/src/glass/mod.rs`, `DEFAULT_PALETTE`, `CARBON_PALETTE` |
| order of a screen capture: 40 blocks of 1920 pixels, about 100 ms before the first; numbers of the colour and backlight registers | `fpgamap/src/glass/display.rs`; `fpgamap/src/glass/readback.rs`, `SETTLE_MS` |
| measures of the small and medium typeface (heights, stem, digit width); the glyphs are drawn from these numbers only | `ui/faces/README.md`, `FACE_S`, `FACE_M` |
| 80 pixel pitch of the soft-key boxes | `ui/src/softkeys.rs`, `box_cols` |
| one main screen read back from the original device, as the settings of a test view | `ui/src/main_screen.rs`, `REFERENCE_VIEW` |
| menu tree, key map and generator menu, after the public manual. Two items (refresh rate, USB mode) are left out | `ui/src/menu/mod.rs`, `ui/src/menu/defs.rs`, `ui/src/cursor.rs`, `ui/src/gen_screen.rs`, `ui/src/gen_screen/rows.rs` |
| choices for backlight time, dimming and power-off time | `app/src/timers.rs`, `BACKLIGHT_MS`, `DIM_MS`, `SHUTDOWN_MS` |
| power-on settings | `scope-core/src/user.rs`, `UserSettings::new` |
| the Auto / Normal / Single labels and the trigger wait state behind them | `fpgamap/src/acquire.rs`; `ui/src/main_screen.rs` |
| power-off order: battery monitor, save the settings, release the power hold; battery level of the measurement warning, 3.5 V | `app/src/low_battery.rs`; `ui/src/main_screen/power.rs`, `BAR_MV[0]` |
| multimeter: control sequence, function-key menu and waiting times. Our start leaves out the 0xCC byte, after a measurement; the power-off 300 s after a leave is the original's time, the shortest off time is ours | `dmm/src/lib.rs`, `mode_plan`, `leave_plan`, `plan_to`, `fkey_target`, `STEP_GAP_MS`, `AUTO_WAIT_MS`, `KICK_WAIT_MS`, `LEAVE_HOLD_MS`, `POWER_OFF_MS`, `POLL_MS` |
| multimeter: range names, display and overload limits. One resistance rule is ours | `dmm/src/lib.rs`, `range_name`, `ohm_full_scale_milli`, `overload` |
| image id 0x5307 of the original FPGA design, which our firmware refuses. The ids 0x53C1 to 0x53C4 are ours | `fpgamap/src/image.rs` |

## Formats kept compatible on purpose

We keep these forms so that PC programs made for the original can go on working, the drive stays readable, a unit keeps its calibration, and our firmware can be installed and removed again.

| format | where |
|---|---|
| SCPI commands: node set and order of the original firmware (USBTMC itself is a standard). Service nodes are left out | `app/src/scpi_tree/mod.rs`, `TREE`; `fw/src/instrument.rs`; `usbtmc/src/lib.rs` |
| SCPI number texts, value suffixes (`4K`, `10X`), waveform names (eight extra names are ours) | `app/src/scpi_tree/mod.rs`, `FUNCTIONS`; `app/src/scpi_tree/numfmt.rs` (`eng3`, `eng_sig`), `app/src/scpi_tree/gen.rs`, `app/src/scpi_tree/scope.rs`; `scpi/src/params.rs`, `choice` |
| mode names OSC / DMM / AG; status names AUTO / READY / TRIG / SCAN / STOP | `scope-core/src/instrument.rs`, `Mode`, `Status` |
| identification: the shape of the `*IDN?` reply and "OWON" in it; the model texts in the header reply | `app/src/scpi_tree/model.rs`, `identify`; `app/src/scpi_tree/screen.rs` |
| screen data: length, then signed bytes, 600 points per channel, no end mark | `app/src/scpi_tree/screen.rs`; `scope-core/src/window.rs`, `SCREEN_POINTS`; `scpi/src/lib.rs`, `Response::raw`; `scpi/src/tests.rs` |
| header reply (JSON): order of the keys, kinds of values, time-base and sample-rate texts. A test compares with one reply that the original firmware gave in the emulator | `app/src/scpi_tree/screen.rs`; `scope-core/src/timebase.rs`, `LABEL`; `app/src/scpi_tree_tests.rs`, `REFERENCE_HEAD` |
| USB vendor id 0x5345; the product id differs from the original one | `fw/src/main.rs`, `USB_VID_PID` |
| CSV files: header labels, line ends, column names, time units, two decimals | `files/src/csv_text.rs`, `LABELS` |
| file names `WAVE<n>.CSV` and `IMAGE<n>.BMP`, n = 1 to 8 | `files/src/csv.rs`, `files/src/shot.rs` |
| layout of the user drive, also when a PC reads it as a disk | `fat/src/lib.rs`, `fat/src/journal.rs`, `fat/src/tests.rs`; `testdata/drive.rs`; `usb-disk/src/lib.rs` |
| calibration file `TABLE.BIN`: its layout is read; the menu action Restore writes it again (default settings of the original firmware, this scope's calibration) | `scope-core/src/fe.rs` and `scope-core/src/gen.rs`, `parse`; `settings/src/table.rs`; `settings/src/lib.rs`, `settings/src/tests.rs` |
| start of an FPGA configuration file: filler, sync word, chip id of the EG4X20, setup registers and pre-load, as the chip asks for them | `toolchain/bitstream/hds307s_header.py` and the pinned prjeagle, which writes them |
| state after "Default Setting" | `fw/src/settings_io.rs`, `defaults` |
| texts on the screen: reference line, measurement names and values | `ui/src/main_screen/ref_info.rs`, `ref_info_line`; `ui/src/measure_view.rs`, `line`, `TYPE_NAMES` |
| original update file `Scope.upp` (title `UpgradePack`, eight key bytes): read by nothing on the scope | a codec of the authors' toolchain (not published) |

## What is our own

- The FPGA design in `fpga/`, written in Amaranth, and its register map (`docs/developer/46-register-map.md`). A few register
  numbers, such as the ready row 0x49, the backlight 0xAD and the colours from 0xC0, are those of the original.
- The MCU application and the bootloader, written in Rust. Two parts are other people's open source: the USB driver
  `usbd` is derived from stm32-usbd, and `vendor/usb-device` is the crate of that name with one change.
- Our release files, one for each board (`REOWON-HDS307S-HDS272-HDS242.UPP`, `REOWON-HDS2102-HDS310S.UPP`,
  `REOWON-HDS2202-HDS3202S.UPP`), whose names and layout are not those of the original; the PC tool reads them, nothing on the scope does.
- The saved settings `NSETUP.BIN` and the reference waveforms `NREF.BIN`.
- Functions the original does not have; `docs/` marks them OWN.
