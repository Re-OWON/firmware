# Where the facts come from

This is an independent firmware for the OWON HDS307S: our own FPGA design, MCU application and bootloader. To drive a
board that has no public documentation we had to learn how it is wired and what its chips expect. **Many of the board
facts in this tree came from studying the original device and its original firmware.** This page says which ones, and
which formats we keep compatible on purpose.

The published tree holds no program code, FPGA bitstream or memory dump of the original firmware. It does hold facts in
the form of numbers and names: pin lists, register values, tables, text formats and one recorded reply. They are listed here.
Where our own work changed or extended a fact, the row says so.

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

## Facts taken from the device

Paths are below `mcu/` unless they start with `fpga/` or `docs/`.

### Board, clocks and buses

| fact | where |
|---|---|
| clock set-up for 120 MHz: PLL and regulator order. The crystal is 12 MHz (USB works only with the 48 MHz derived from it) | `drivers/src/clock.rs`, `setup_120mhz` and header |
| battery divider and reference channel of the ADC, external-power sense on PB0. HYPOTHESIS: the scale factor is the divider ratio (not calibrated against the cell) | `drivers/src/adc.rs`, header |
| PB0 as the source of the charging bolt. HYPOTHESIS: PB0 is a status output of the charger | `ui/src/main_screen.rs`, `PowerInput.external` |
| FPGA bus: pin masks, bus mode word (our access timing differs), register 0x49 = "design is up". HYPOTHESIS: PB12 to PB15 must be released before the bus pins are set | `fw/src/fpga_bus.rs`, header, `GPIOD_EXMC_PINS`, `GPIOE_EXMC_PINS`, `SNCTL0_SRAM16_EXT` |
| power key on PA0, power hold on PA1 | `drivers/src/gpio.rs`, header |
| power-off order: battery monitor, save the settings, release the power hold | `app/src/low_battery.rs` |
| battery level of the measurement warning, 3.5 V | `ui/src/main_screen.rs`, `BAR_MV[0]` |
| key matrix pins, scan phases and bits; 21 scan words (idle, 18 keys, 2 chords); idle word 3ff | `fw/src/keypad.rs`, header; `app/src/keyscan.rs`, `KEY_TABLE`; `console/README.md`, `KEY?` |
| flash chips: their id codes, SPI pins, speeds and pin states | `drivers/src/drive_flash.rs`, `drivers/src/nor.rs` and `drivers/src/config_flash.rs`, headers |
| USB: clock divider, polarity of the D+ pull-up on PB1, packet memory layout | `fw/src/usb.rs`, header and `USBD` |
| FPGA balls, IO standards, drive, slew, pull and the pad registers of the converter pins, set to the values the board needs; they equal the original image. Clock input. Statements that were not measured are marked HYPOTHESIS there | `docs/09-fpga-pinout.md`, `fpga/hds307s/pins.py`, `fpga/hds307s/pads.py` |

### Oscilloscope front end and acquisition

| fact | where |
|---|---|
| sample-rate index per time base and record depth; depths of 4000 and 8000 samples | `scope-core/src/acq.rs`, `ROW_TWO_CH`, `ROW_ONE_CH`, `Depth::K4`, `Depth::K8` |
| trigger hysteresis, 12 ADC codes at 20 mV/div (24 at 10 mV/div without the bandwidth limit, 8 / 6 / 5 at 50 / 100 / 200 mV/div and up: our own measurement of the noise) | `scope-core/src/acq/trig.rs`, `edge_hyst` |
| microvolts per division of each range; relay and amplifier gain code per range | `scope-core/src/fe.rs`, `VDIV_UV`, `RANGE_BITS` |
| 25 pixels per division; codes of the input coupling | `scope-core/src/fe.rs`, `PX_PER_DIV`, `Coupling::code` |
| rules for the offset line, ADC trim, clamp and gain difference | `scope-core/src/fe.rs`, `front_end` |
| calibration record: field layout, place in flash | `scope-core/src/fe.rs`, `OFS_*`, `MASTER_ADDR`, `MASTER_LEN`, `MASTER_SHIFT` |
| serial number: place, length and end of its text field in the identity area | `fw/src/instrument.rs`, `SERIAL_FIELD` |
| the flash page around it: status record first, calibration record 0x800 above it | `fpgamap/tests/unit_vectors.rs`, the unpublished master record of the calibration |
| display kinds: the places of their marks and of the stored voltage, the setup words of each kind and their order, the lamp curve of kind U. The bus timing is from the data sheet of the controller | `scope-core/src/display_id.rs`; `docs/40-fectl.md`, section Display setup bus; `app/src/timers.rs`, `LampCurve::Raised` |
| power-on settings | `scope-core/src/user.rs`, `UserSettings::new` |
| trigger wait state in the FPGA status, and the Auto / Normal / Single labels made from it | `fpgamap/src/acquire.rs`; `ui/src/main_screen.rs`, `triggered` |
| bad zones and clean windows of the ADC capture phase, period 64. Measured on the board with our own scan; the registers are ours | `fpgamap/src/phase.rs`, `PERIOD` and header |
| image id 0x5307 of the original FPGA design, which our firmware refuses. The ids 0x53C1 to 0x53C4 are ours | `fpgamap/src/tests.rs` |

### Waveform generator

| fact | where |
|---|---|
| band outputs while the generator is off; ends of the offset line in millivolts | `scope-core/src/fe.rs`, `GenOff` (`DEFAULT_BAND_WORD`, `F0_MV`, `F8_MV`) |
| generator part of the calibration record; frequencies of the flatness correction | `scope-core/src/gen.rs`, `OFS_*`, `FLAT_HZ` |
| the set and menu order of the arbitrary shapes. The formulas are ours, fitted to the waveform tables of the original firmware | `scope-core/src/gen/arb.rs`, `Arb` |

### Multimeter

| fact | where |
|---|---|
| eight settings of the input switches, their pins and polarity, and which input each selects (two are unused) | `dmm/src/lib.rs`, `PATTERN_ARGS`, `Lines`, `lines`, `PAT_*` |
| pins, serial format (9600 8N1) and DMA channel of the multimeter chip | `fw/src/dmm_link.rs`, header, constants, `DMM_AUX` |
| key values and start / mode bytes sent to the chip. HYPOTHESIS: the name HOLD and the meaning of 0xCC and 0xEE | `dmm/src/lib.rs`, `ChipKey`, `TX_*`, `RX_*` |
| the chip answers 0xBB / 0xEE only to a 0xCC start | `dmm/src/session.rs`, `Link`; `fw/src/dmm_link.rs` |
| numbering of functions and units; layout of the reply frame. Byte 7 = 0 in resistance mode was measured | `dmm/src/lib.rs`, `Func`, `Unit`, `decode`, `Reading` |
| range names, model variants, display and overload limits. One resistance rule is ours. Open resistance leads are measured: count 0xFFFF in all 7 ranges | `dmm/src/lib.rs`, `range_name`, `Variant::from_model`, `ohm_full_scale_milli`, `overload`, `OVERLOAD_COUNT` |
| control sequence, function-key menu and waiting times. Our start leaves out the 0xCC byte, after a measurement; the power-off 300 s after a leave is the original's time, the shortest off time is ours | `dmm/src/lib.rs`, `mode_plan`, `leave_plan`, `plan_to`, `fkey_target`, `STEP_GAP_MS`, `AUTO_WAIT_MS`, `KICK_WAIT_MS`, `POWER_MS`, `POLL_MS` |

### Screen and menus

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

### Storage

| fact | where |
|---|---|
| user drive: partition at sector 63, 1985 sectors of 4096 bytes, 512 root entries, 1979 clusters | `fat/src/lib.rs`; `fat/src/journal.rs`, `VOLUME` |
| status page: words 0 to 3 hold check and gate values, word 2 is the update flag; nothing of ours writes it | `ramloader/src/layout.rs`, `STATUS_PAGE` |
| where the original bootloader ends and its application begins; the check value of the one bootloader our RAM loader replaces and puts back | `ramloader/src/app_start.rs`, `ORIGINAL_APP_BASE`; `ramloader/src/formats.rs`, `is_original` |

## Formats kept compatible on purpose

We keep these forms so that PC programs made for the original can go on working, the drive stays readable, a unit keeps its calibration, and our firmware can be installed and removed again.

| format | where |
|---|---|
| SCPI commands: node set and order of the original firmware (USBTMC itself is a standard). Service nodes are left out | `app/src/scpi_tree/mod.rs`, `TREE`; `fw/src/instrument.rs`; `usbtmc/src/lib.rs` |
| SCPI number texts, value suffixes (`4K`, `10X`), waveform names (eight extra names are ours) | `app/src/scpi_tree/mod.rs`, `FUNCTIONS`; `numfmt.rs` (`eng3`, `eng_sig`), `gen.rs`, `scope.rs` beside it; `scpi/src/params.rs`, `choice` |
| mode names OSC / DMM / AG; status names AUTO / READY / TRIG / SCAN / STOP | `scope-core/src/instrument.rs`, `Mode`, `Status` |
| identification: the shape of the `*IDN?` reply and "OWON" in it; the model texts in the header reply | `app/src/scpi_tree/model.rs`, `identify`; `app/src/scpi_tree/screen.rs` |
| screen data: length, then signed bytes, 600 points per channel, no end mark | `app/src/scpi_tree/screen.rs`; `scope-core/src/window.rs`, `SCREEN_POINTS`; `scpi/src/lib.rs`, `Response::raw`; `scpi/src/tests.rs` |
| header reply (JSON): order of the keys, kinds of values, time-base and sample-rate texts. A test compares with one reply that the original firmware gave in the emulator | `app/src/scpi_tree/screen.rs`; `scope-core/src/acq.rs`, `TB_LABEL`; `app/src/scpi_tree_tests.rs`, `REFERENCE_HEAD` |
| USB vendor id 0x5345; the product id differs from the original one | `fw/src/main.rs`, `USB_VID_PID` |
| CSV files: header labels, line ends, column names, time units, two decimals | `files/src/csv_text.rs`, `LABELS` |
| file names `WAVE<n>.CSV` and `IMAGE<n>.BMP`, n = 1 to 8 | `files/src/csv.rs`, `files/src/shot.rs` |
| layout of the user drive, also when a PC reads it as a disk | `fat/src/lib.rs`, `fat/src/journal.rs`, `fat/src/tests.rs`; `testdata/drive.rs`; `usb-disk/src/lib.rs` |
| calibration file `TABLE.BIN`: its layout is read; the menu action Restore writes it again (default settings of the original firmware, this scope's calibration) | `scope-core/src/fe.rs` and `gen.rs`, `parse`; `settings/src/table.rs`; `settings/src/lib.rs`, `settings/src/tests.rs` |
| start of an FPGA configuration file: filler, sync word, chip id of the EG4X20, setup registers and pre-load, as the chip asks for them | written by the authors' bitstream tool (not published) |
| state after "Default Setting" | `fw/src/settings_io.rs`, `defaults` |
| texts on the screen: reference line, measurement names and values | `ui/src/main_screen.rs`, `ref_info_line`; `ui/src/measure_view.rs`, `line`, `TYPE_NAMES` |
| original update file `Scope.upp` (title `UpgradePack`, eight key bytes): read by nothing on the scope | a codec of the authors' toolchain (not published) |

## What is our own

- The FPGA design in `fpga/`, written in Amaranth, and its register map (`docs/46-register-map.md`). A few register
  numbers, such as the ready row 0x49, the backlight 0xAD and the colours from 0xC0, are those of the original.
- The MCU application and the bootloader, written in Rust. Two parts are other people's open source: the USB driver
  `usbd` is derived from stm32-usbd, and `vendor/usb-device` is the crate of that name with one change.
- Our release file `REOWON.UPP`, whose name and layout are not those of the original; the PC tool reads it, nothing on the scope does.
- The saved settings `NSETUP.BIN` and the reference waveforms `NREF.BIN`.
- Functions the original does not have; `docs/` marks them OWN.
