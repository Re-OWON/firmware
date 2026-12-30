# Pad settings that no single board owns: the keys of a row of a board's pad table (pad_table() in its pins.py) and the
# classes of the balls of the LVDS interface and of the 2.5 V set-up buses (docs/developer/50-lvds-board.md, section 7).
# A row is {MODE, key: value}; a key that is absent or UNSET is not written: no term in the bitstream generator, the bits
# of the key stay clear. SRMODE belongs to the pad, not to its class: ASYNC where the pad has a register. Constants only.
UNSET = "-"
PAD_KEYS = ("IOTYPE", "DRIVE", "SLEWRATE", "PULLMODE", "DIFFRESISTOR", "SRMODE")
# pin-file order; SRMODE never via the pin file (pads.json)
PIN_FILE_KEYS = ("IOTYPE", "DRIVE", "SLEWRATE", "PULLMODE", "DIFFRESISTOR")
PAD_MODE = {"i": "IN", "o": "OUT", "io": "BI"}

# LVDS pair, 130 ohm between the legs of an input. The net is on the positive leg; the bitstream generator writes the
# second leg, the next pad of the same IO tile. LVDS25 and LVDS33 set the same bits: the bank voltage is a fact of the board.
LVDS_IN = {"IOTYPE": "LVDS25", "PULLMODE": "NONE", "DIFFRESISTOR": "130"}
LVDS_OUT = {"IOTYPE": "LVDS25", "PULLMODE": "NONE"}
# 2.5 V output of 4 mA. No SLEWRATE: the original image of the LVDS board has the slew bits clear (MED and FAST set one).
OUT25 = {"IOTYPE": "LVCMOS25", "DRIVE": "4", "PULLMODE": "NONE"}
