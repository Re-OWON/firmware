# 05 Hardware

The board this firmware runs on: the chips, how they connect, and the memory limits that bound the design. Pins and
clocks of the FPGA: docs/09; flash layouts: docs/17 (MCU) and docs/18 (FPGA configuration flash).

Sources: Kerry Wong's HDS272S teardown (board rev 2.1), firmware analysis, OWON datasheets.
The HDS307S runs the same firmware (same bitstream), so the same chips and wiring are very likely.
Batch changes are possible.

| Block | Part | Source / confidence |
|---|---|---|
| MCU | GigaDevice **GD32F303** (Cortex-M4F, ≤120 MHz), xE: 512 KB flash / 64 KB SRAM (density reg 0x1FFFF7E0 = 0x00400200, SWD read 12-21, work/main/flash_density_1221_1155.log) | teardown + firmware + SWD: confirmed |
| FPGA | Anlogic **EG4X20BG256** (19,600 LUT, ~1088 Kbit block RAM, no SDRAM) | teardown + bitstream ID: confirmed |
| Scope ADC | MXT2088, dual 8-bit, rated 100 MSa/s, run at 125 MSa/s/ch, interleaved to 250 MSa/s | teardown |
| Generator DAC | TI DAC904E, 14-bit 165 MSa/s | teardown |
| Op-amps | 3PEAK TP2274 | teardown |
| Battery charger | SG Micro **SGM41511** (I²C-controlled single-cell buck charger), 18650 cell. an earlier teardown note said TI BQ25616J; corrected from the board | user (board) |
| Step-down | TI TLV62150 | teardown |
| DMM chip | marking sanded off; ranges match a ~20,000-count meter | teardown + strings |
| Isolation | 4× EL1018 photocouplers | teardown |
| Display | 3.5" TFT, 320×240. **Correction:** the MCU has no LCD bus; it sends a 4 bit/pixel frame buffer (38,400 B) and a 16-colour palette to the FPGA over EXMC, and the FPGA drives the panel ([../docs/10](../../docs/10-mcu-fpga-interface.md#display-path-l)) | likely |
| Storage | external SPI flash with FAT (`1:`), size unknown | firmware |
| USB | USB-C, USB 2.0 full speed (12 Mbit/s) device | firmware (USBD) |
| MCU debug | MCU JTAG/SWD header on the board (8 holes 3V3 TRST TDI TMS CLK TDO NRST GND near the USB-C port on the HDS272S rev 2.1 board) | teardown |
| FPGA JTAG | unpopulated 6-pin header CO6 (3V TDI TDO TCK TMS GND) next to the EG4X20 on the HDS272S rev 2.1 board, LCD side ([teardown photo](http://www.kerrywong.com/blog/wp-content/uploads/2021/09/ANLOGIC.jpg)); **not verified on the HDS307S** (look next time the case is open) | teardown (sister model) |

## Data paths

```
BNC -> analog front end -> MXT2088 ADC -> EG4X20 FPGA (capture, trigger, record, display) -> LCD
                                              |  EXMC 16-bit bus (memory-mapped registers)
                           GD32F303 MCU <-----+
                                 |-- USB FS (SCPI, mass storage)
                                 |-- SPI flash (FAT: updates, screenshots, settings)
                                 |-- UART -> DMM chip
FPGA -> DAC904 -> generator output
```

## Record length

- Now: **8K points** (spec) = **8000** points, set by the MCU: FPGA register 0x1A gets 4000 or 8000
  (`:ACQuire:DEPMem 4K|8K`, ROM table 0x08047B48, [../docs/10](../../docs/10-mcu-fpga-interface.md)). (confirmed)
- 8K × 8 bit × 2 ch ≈ 16 KB. The FPGA also holds a 38,400-byte frame buffer and the 8192 × 14 bit generator
  waveform RAM; nearly all block RAM is in use ([../docs/08](../../docs/08-eg4-database.md#resource-use-hds307s-v882)).
- Theory with a new FPGA design: ~32K–64K realistic (RAM is also needed for FIFOs, the generator, triggers),
  ~130K absolute ceiling. No external RAM on the board.
