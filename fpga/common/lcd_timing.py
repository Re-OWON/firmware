# Timing of the LCD scan: one owner for fpga/scope/compose.py (the oscilloscope picture)
# and fpga/restore/chip.py (the picture of the restore image).

# LCD scan: 375 pixel clocks per line with a 4-clock hsync. The panel of the unit shows a steady
# picture with it. The frame rate is 6.4935 MHz / (375 x 264) = 65.59 Hz.
# The ST7272A gets hsync, vsync and DE, and DE places the picture. DE must stay
# driven: the back porches (49 clocks, 16 lines, counted from the sync start) are above the maximum
# of the data sheet for a scan without DE (43 clocks, 12 lines).
H_TOTAL, H_SYNC, H_START = 375, (3, 6), 52       # hsync = hpos 3..6, picture columns = hpos 52..371
# picture rows = line 17..256, line 0 = front porch; vsync lasts 4 lines from line 1 on, and both of
# its edges come one pixel clock before an hsync
V_TOTAL, V_SYNC, V_START = 264, (1, 4), 17
WIDTH, HEIGHT = 320, 240
# the LCD-on pin (lcd_18) is low for this many pixel clocks after power-up
LCD_ON_DELAY = 1000


def within(x, bounds):
    """x lies in bounds = (first, last), both included"""
    return (x >= bounds[0]) & (x <= bounds[1])
