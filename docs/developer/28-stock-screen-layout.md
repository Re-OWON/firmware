# 28 - Screen layout

Where our firmware draws what on the 320 x 240 pixels of the scope's main screen and its menu. It shows the same information as the
original screen, with a look of its own; the places, colours and menus of the original are in
[Screen and menus of the original firmware](../reverse-engineering/screen.md). Rows and columns count from the top left, first and
last included.

## Who draws what

- FPGA, under the colour key ([39-compose](39-compose.md)): graticule (columns 10 to 311, rows 19 to 220), grid, traces, XY, REF.
- MCU, a frame of 4 bits per pixel (`mcu/ui`): everything else below.

## Main screen

Code: `mcu/ui/src/main_screen.rs` (what is shown) and `mcu/ui/src/fresh_look/main_chrome.rs` (how it is drawn).

| Part | Rows | Content |
|---|---|---|
| top strip | 0..18 | state, sample rate, record length, memory bar, trigger delay, USB and battery |
| trace area | 19..220 | FPGA picture; left the zero markers of the channels (columns 0..7), right the trigger level marker (columns 312..319), above the trigger time marker |
| status cells | 221..239 | CH1, CH2, HOR, TRIG; the cell the arrow keys act on is filled with its colour. While a menu is open the cells are in rows 196..214 |

## Text and colours

Text is drawn in our own faces: `FACE_S` (capitals 8 pixels high, digits all 6 wide) and `FACE_M` (10 high), `mcu/ui/faces/README.md`.
Number, prefix and unit stand without a gap ("1.00V", "250kSa/s"). The colours are `CARBON_PALETTE` in `mcu/fpgamap/src/glass/mod.rs`.

## Menu bar

F1..F4 lie in one row under the display; each acts on the cell above it. The menu tree follows the user manual and goes further; it is
in `mcu/ui/src/menu/defs.rs`. There is no Language item (English only) and no USB mode item (one USB mode).

| Element | Geometry | Code |
|---|---|---|
| tab: name of the menu, one dot per page | rows 184..195 | `mcu/ui/src/fresh_look/menu_bar.rs` |
| four cells | columns 80k+1..80k+78, rows 215..239; title above, value below, centred | `mcu/ui/src/fresh_look/tray.rs`, `mcu/ui/src/softkeys.rs` |
| list of the choices of a cell | 12 rows per entry, up to 13 entries, last row 183 | `mcu/ui/src/fresh_look/menu_bar.rs` |

An action that needs a second press shows "Again?" in its cell.

## Checks

- `cd mcu/host && cargo run --release -- --fresh-check <out_dir>` compares the screens with saved pictures.
- Console `SCREEN 3` draws the main screen in a fixed state, `SCREEN 4` the same with the CH1 menu open.
- Console `KEY <name>` presses a key; `KEY <name> HOLD <ms>` holds it (1..10000 ms) through the key repeat of a real key. Both are
  checked on the unit (`mcu/console/README.md`).
