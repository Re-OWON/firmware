# Pad settings that no single board owns: the keys of a row of a board's pad table (pad_table() in its pins.py) and the
# classes of the balls of the LVDS interface and of the slow 3.3 V outputs (docs/developer/50-lvds-board.md, section 7).
# A row is {MODE, key: value}; a key that is absent or UNSET is not written: no term in the bitstream generator, the bits
# of the key stay clear. SRMODE belongs to the pad, not to its class: ASYNC where the pad has a register. Constants only.
UNSET = "-"
PAD_KEYS = ("IOTYPE", "DRIVE", "SLEWRATE", "PULLMODE", "DIFFRESISTOR", "SRMODE")
# pin-file order; SRMODE never via the pin file (pads.json)
PIN_FILE_KEYS = ("IOTYPE", "DRIVE", "SLEWRATE", "PULLMODE", "DIFFRESISTOR")
PAD_MODE = {"i": "IN", "o": "OUT", "io": "BI"}

# LVDS pair, 130 ohm between the legs of an input. The net is on the positive leg; the bitstream generator writes the
# second leg, the next pad of the same IO tile. LVDS25 and LVDS33 set the same bits.
# HYPOTHESIS: every bank of the board has 3.3 V, the one supply that fits all pad classes of a bank; a supply pin
# measured on the board would prove it.
LVDS_IN = {"IOTYPE": "LVDS33", "PULLMODE": "NONE", "DIFFRESISTOR": "130"}
LVDS_OUT = {"IOTYPE": "LVDS33", "PULLMODE": "NONE"}
# Slow output of 4 mA in a 3.3 V bank. The same bits as LVCMOS25 at 4 mA, which is the name that a decode prints.
OUT33_SLOW = {"IOTYPE": "LVCMOS33", "DRIVE": "4", "SLEWRATE": "SLOW", "PULLMODE": "NONE"}
