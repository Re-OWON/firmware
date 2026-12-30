# restore/ - bench of the restore chip

`tb_restore.v` runs the emitted chip (`python -m restore.emit`) on its pins: the bus rows before and after the lock of PLL3, the data
pads at rest, writes that must do nothing, the reload trigger of both slots, the pins of the table `LEVELS` in
`fpga/restore/chip.py`, and every pixel clock of one LCD frame with lcd_18 and the backlight pin. `mk_restore_vh.py` writes
the numbers it compares with (`restore.vh`) from the design sources and the picture (`picture.mem`) from the device font. `docs/developer/43-top.md`, "Restore image", is the contract.
The board is that of `HDS_BOARD` (`fpga/boards/__init__.py`): its module name, its pins and their levels.

One frame of the LCD pins: the undamaged run of `verify.sh` writes `fpga/build/verify_restore/frame.txt` (plusarg
`+frame=FILE`), one line per pixel clock from the first rise of vsync on, 375 x 264 lines:

    RRRR HVD      colour (RGB565, hexadecimal), then hsync, vsync, data enable (0 or 1)

The colours of the lines with D = 1 are the 320 x 240 pixels of the picture, row by row from the top left.
The bench compares every one of them with `picture.mem`; whether the text is easy to read is for a person to judge.
