# restore/ - bench of the restore chip

`tb_restore.v` runs the emitted chip (`HDS_IMAGE=restore`) on its pins: the bus rows before and after the lock of PLL3, the data
pads at rest, writes that must do nothing, the reload trigger of both slots, the pins of the table `LEVELS` in
`fpga/hds307s/restore.py`, and every pixel clock of one LCD frame with lcd_18 and the backlight pin. `mk_restore_vh.py` writes
the numbers it compares with (`restore.vh`) from the design sources. `docs/43-top.md`, "Restore image", is the contract.

One frame of the LCD pins: the undamaged run of `verify.sh` writes `fpga/build/verify_restore/frame.txt` (plusarg
`+frame=FILE`), one line per pixel clock from the first rise of vsync on, 375 x 264 lines:

    RRRR HVD      colour (RGB565, hexadecimal), then hsync, vsync, data enable (0 or 1)

The colours of the lines with D = 1 are the 320 x 240 pixels of the picture, row by row from the top left.
The bench accepts black and white in the picture and only black outside; what the picture shows is not judged.
