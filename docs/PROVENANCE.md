# Where the facts come from

This is an independent firmware for the OWON HDS307S: our own FPGA design, MCU application and bootloader. To drive a
board that has no public documentation we had to learn how it is wired and what its chips expect. **Many of the board
facts in this tree came from studying the original device and its original firmware.** This page says which ones, and
which formats we keep compatible on purpose.

The tree holds no program code, FPGA bitstream or memory dump of the original firmware. It does hold facts in the form
of numbers and names: pin lists, register values, tables, text formats and one recorded reply. They are listed here.

## How the device was studied

- The public HDS300 user manual, the original SCPI command reference, and the documents of standard chips and protocols.
- Reading the flash memories of our own unit, and the files on its user drive.
- Reading and emulating the original MCU firmware (disassembly) to learn the wiring, the start-up order and the tables.
- Decoding the original FPGA bitstream: its interface (pins, registers, clocks) and its behaviour in a black-box simulation.
- Watching the original device work: screen read-backs, recorded replies, recorded generator waveforms.
- Measuring on our own unit with our own firmware.

The notes, dumps and recordings of that work are not published. They cover the FPGA chip database, the original register
interface and FPGA overview, the simulated FPGA behaviour, the flash contents and the display. So an outside reader
cannot re-check the rows below against their source. **HYPOTHESIS** marks what we use but have not proven.

## Facts taken from the device

Paths are below `mcu/` unless they start with `fpga/` or `docs/`.

### Board, clocks and buses

| fact | where |
|---|---|
| clock set-up for 120 MHz: PLL and regulator order. HYPOTHESIS: the crystal is 12 MHz | `fw/src/clock.rs`, `setup_120mhz` and header |
| battery divider and reference channel of the ADC, external-power sense on PB0 | `fw/src/adc.rs`, header |
| PB0 as the source of the charging bolt. HYPOTHESIS: PB0 is a status output of the charger | `ui/src/main_screen.rs`, `PowerInput.external` |
| FPGA bus: pin masks, bus mode word, register 0x49 = "design is up". HYPOTHESIS: the order in which PB12 to PB15 are released | `fw/src/fpga_bus.rs`, header, `GPIOD_EXMC_PINS`, `GPIOE_EXMC_PINS`, `SNCTL0_SRAM16_EXT` |
| power key on PA0, power hold on PA1 | `fw/src/gpio.rs`, header |
| power-off order: monitor, save the settings, release the power hold | `app/src/low_battery.rs` |
| battery level of the measurement warning, 3.5 V | `ui/src/power_floor.rs`, `MEASUREMENT_WARN_MV` |
| key matrix pins, scan phases and bits; 21 scan words (idle, 18 keys, 2 chords); idle word 3ff | `fw/src/keypad.rs`, header; `app/src/keyscan.rs`, `KEY_PATTERNS`; `console/src/lib.rs`, `KEY?` |
| flash chips: their id codes, SPI pins, speeds and pin states | `fw/src/spi_flash.rs` and `spi1_flash.rs`, headers and `CTL1_PB12_15_SPI` |
| USB: clock divider, polarity of the D+ pull-up on PB1, packet memory layout | `fw/src/usb.rs`, header and `USBD` |
| FPGA balls, IO standards and clocks. Rows marked RTL-IF come from the interface of the recovered original design and are HYPOTHESIS | `docs/09-fpga-pinout.md`, `fpga/hds307s/pins.py` |

### Oscilloscope front end and acquisition

| fact | where |
|---|---|
| sample-rate index per time base and record depth; depths of 4000 and 8000 samples | `scope-core/src/acq.rs`, `ROW_TWO_CH`, `ROW_ONE_CH`, `Depth::K4`, `Depth::K8` |
| trigger hysteresis, 12 ADC codes | `scope-core/src/acq.rs`, `TRIG_HYST` |
| microvolts per division of each range; relay, amplifier gain code and trigger hysteresis per range | `scope-core/src/fe.rs`, `VDIV_UV`, `RANGE_BITS` |
| 25 pixels per division; codes of the input coupling | `scope-core/src/fe.rs`, `PX_PER_DIV`, `Coupling::code` |
| rules for the offset line, ADC trim, clamp and gain difference | `scope-core/src/fe.rs`, `front_end` |
| calibration record: field layout, place in flash | `scope-core/src/fe.rs`, `OFS_*`, `MASTER_ADDR`, `MASTER_LEN`, `MASTER_SHIFT` |
| the flash page around it: status record first, calibration record 0x800 above it | `fpgamap/tests/unit_vectors.rs`, the unpublished `calib_master.bin` |
| power-on settings | `scope-core/src/user.rs`, `UserSettings::new` |
| trigger wait state in the FPGA status, and the Auto / Normal / Single labels made from it | `fpgamap/src/acquire.rs`; `ui/src/main_screen.rs`, `triggered` |
| scan for a good ADC capture phase: bad zones, clean windows, period 64 | `fpgamap/src/phase.rs`, `PERIOD` and header |
| FPGA image id numbers | `fpgamap/src/tests.rs` |

### Waveform generator

| fact | where |
|---|---|
| band outputs while the generator is off; ends of the offset line in millivolts | `scope-core/src/fe.rs`, `GenOff` (`DEFAULT_BAND_WORD`, `F0_MV`, `F8_MV`) |
| generator part of the calibration record; frequencies of the flatness correction | `scope-core/src/gen.rs`, `OFS_*`, `FLAT_HZ` |
| the set and menu order of the arbitrary shapes. The formulas are ours, fitted to tables recorded on the device | `scope-core/src/gen.rs`, `Arb` |

### Multimeter

| fact | where |
|---|---|
| eight settings of the input switches, their pins and polarity, and which input each selects (two are unused) | `dmm/src/lib.rs`, `PATTERN_ARGS`, `Lines`, `lines`, `PAT_*` |
| pins, serial format (9600 8N1) and DMA channel of the multimeter chip | `fw/src/dmm_link.rs`, header, constants, `DMM_AUX` |
| key values and start / mode bytes sent to the chip. HYPOTHESIS: the name HOLD and the meaning of 0xCC and 0xEE | `dmm/src/lib.rs`, `ChipKey`, `TX_*`, `RX_*` |
| the chip answers 0xBB / 0xEE only to a 0xCC start | `dmm/src/session.rs`, `Link`; `fw/src/pass/modes.rs` |
| numbering of functions and units; layout of the reply frame. Byte 7 = 0 in resistance mode was measured | `dmm/src/lib.rs`, `Func`, `Unit`, `decode`, `Reading` |
| range names, model variants, display and overload limits. HYPOTHESIS: the frames of open resistance leads | `dmm/src/lib.rs`, `range_name`, `Variant::from_model`, `ohm_full_scale_milli`, `overload`, `OVERLOAD_COUNT` |
| control sequence, function-key menu and waiting times | `dmm/src/lib.rs`, `mode_plan`, `plan_to`, `fkey_target`, `STEP_GAP_MS`, `AUTO_WAIT_MS`, `KICK_WAIT_MS`, `POWER_MS`, `POLL_MS` |

### Screen and menus

| fact | where |
|---|---|
| overlay pixel codes and layout, colour registers, upload order | `ui/src/lib.rs`, header |
| the default colours and their names. The Carbon colours are ours, except six registers that keep the default | `ui/src/lib.rs`, `palette`; `fpgamap/src/glass/mod.rs`, `DEFAULT_PALETTE`, `CARBON_PALETTE` |
| registers and order of a screen capture; colour and backlight registers; about 100 ms before the first read-back | `fpgamap/src/glass/display.rs`; `fpgamap/src/glass/readback.rs`, `SETTLE_MS` |
| measures of the small and medium typeface (heights, stem, digit width); the glyphs are drawn from these numbers only | `ui/faces/README.md`, `FACE_S`, `FACE_M` |
| 80 pixel pitch of the soft-key boxes | `ui/src/softkeys.rs`, `box_cols` |
| one main screen read back from the original device, as the settings of a test view | `ui/src/main_screen.rs`, `REFERENCE_VIEW` |
| menu tree, key map and generator menu, after the public manual. Two items (refresh rate, USB mode) are left out | `ui/src/menu/mod.rs`, `ui/src/menu/defs.rs`, `ui/src/cursor.rs`, `ui/src/gen_screen.rs` |
| choices for backlight time, dimming and power-off time | `app/src/timers.rs`, `BACKLIGHT_MS`, `DIM_MS`, `SHUTDOWN_MS` |

### Storage

| fact | where |
|---|---|
| user drive: partition at sector 63, 1985 sectors of 4096 bytes, 512 root entries, 1979 clusters | `fat/src/lib.rs`; `fat/src/journal.rs`, `VOLUME` |
| status page: words 0 to 3 hold check and gate values, word 2 is the update flag. The log above them is ours | `settings/src/upgrade_record.rs`; `fw/src/status_page.rs`, header |
| internal flash layout of the original firmware | `boot/src/layout.rs`; `docs/17-dualboot-mcu.md` |

## Formats kept compatible on purpose

PC programs, saved files and units in the field expect these forms. We keep them so that existing tools go on working,
the drive stays readable, a unit keeps its calibration, and our firmware can be installed and removed again.

| format | where |
|---|---|
| SCPI commands: node set and order after the original reference (USBTMC itself is a standard). Service nodes are left out | `app/src/scpi_tree/mod.rs`, `TREE`; `fw/src/instrument.rs`; `usbtmc/src/lib.rs` |
| SCPI number texts, value suffixes (`4K`, `10X`), waveform names (eight extra names are ours) | `app/src/scpi_tree/mod.rs`, `FUNCTIONS`; `numfmt.rs` (`eng3`, `eng_sig`), `gen.rs`, `scope.rs` beside it; `scpi/src/params.rs`, `choice` |
| mode names OSC / DMM / AG; status names AUTO / READY / TRIG / SCAN / STOP | `scope-core/src/instrument.rs`, `Mode`, `Status` |
| identification: the shape of the `*IDN?` reply and "OWON" in it; the model texts in the header reply | `app/src/scpi_tree/model.rs`, `identify`; `app/src/scpi_tree/screen.rs` |
| screen data: length, then signed bytes, 600 points per channel, no end mark | `app/src/scpi_tree/screen.rs`; `scope-core/src/window.rs`, `SCREEN_POINTS`; `scpi/src/lib.rs`, `Response::raw`; `scpi/src/tests.rs` |
| header reply (JSON): order of the keys, kinds of values, time-base and sample-rate texts. The test compares with one recorded reply | `app/src/scpi_tree/screen.rs`; `scope-core/src/acq.rs`, `TB_LABEL`; `app/src/scpi_tree_tests.rs`, `REFERENCE_HEAD` |
| USB vendor id 0x5345; the product id differs from the original one | `fw/src/main.rs`, `USB_VID_PID` |
| CSV files: header labels, line ends, column names, time units, two decimals | `fpgamap/src/csv.rs`, `LABELS` |
| file names `WAVE<n>.CSV` and `IMAGE<n>.BMP`, n = 1 to 8 | `files/src/csv.rs`, `files/src/shot.rs` |
| layout of the user drive, also when a PC reads it as a disk | `fat/src/lib.rs`, `fat/src/journal.rs`, `fat/src/tests.rs`; `testdata/drive.rs`; `fw/src/msc.rs` |
| calibration file `TABLE.BIN`: its layout is read, the file is never changed | `scope-core/src/fe.rs` and `gen.rs`, `parse`; `settings/src/lib.rs`, `settings/src/tests.rs` |
| state after "Default Setting" | `fw/src/settings_io.rs`, `defaults` |
| texts on the screen: reference line, measurement names and values | `ui/src/main_screen.rs`, `ref_info_line`; `ui/src/measure_view.rs`, `line`, `TYPE_NAMES` |
| original update file `Scope.upp` (title `UpgradePack`, eight key bytes), so that our firmware can be installed on an original unit and the original put back | `boot/src/stock_package.rs`; `files/src/tests/package.rs` |

## What is our own

- The FPGA design in `fpga/`, written in Amaranth, and its register map (`docs/46-register-map.md`).
- The MCU application and the bootloader, written in Rust. Two parts are other people's open source: the USB driver
  `usbd` is derived from stm32-usbd, and `vendor/usb-device` is the crate of that name with one change.
- Our update file `REOWON.UPP`, whose name (`fw/src/pass/keys.rs`, `menu_key`; `fw/src/status_page.rs`) and layout
  (`settings/src/update_file.rs`) are not those of the original.
- The saved settings `NSETUP.BIN`, the reference waveforms `NREF.BIN` and the update log on the status page.
- Functions the original does not have; `docs/` marks them OWN.
