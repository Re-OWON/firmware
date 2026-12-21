# Pull probe of the unused balls (on-device test images only, HDS_REDUCED=1; spec docs/44 'Rev 7'): finds out which
# balls the board leaves floating. The 73 user-IO balls with no setting in the stock decode (no
# MODE; the dedicated JTAG / config balls done tms tdo tdi tck init_b program_b are left out) become chip input ports
# (chip.py), read through the unit test bank (clk_io.py, unittest.py). Inputs only, never driven: the image never drives
# a pad the stock design leaves undriven. Pull per ball: PULL_SET 0 = even index PULLUP / odd PULLDOWN, PULL_SET 1 the
# swapped set -> a ball whose level follows both pulls floats, the same level in both = tied / driven.
# IOTYPE = the decode name its bank carries most in stock (bank 4 LVCMOS33, the others LVCMOS18; IO standard names
# as decoded, not measured voltages).
PROBE_BALLS = (     # (ball, bank) in bank order (toolchain/bitstream/eg4_pins.py --all on the stock bitstream decode)
    ("K11", 1), ("P14", 1), ("P15", 1), ("R15", 1), ("R16", 1), ("T12", 1), ("T15", 1), ("E12", 2),
    ("F12", 2), ("G11", 2), ("G12", 2), ("H11", 2), ("J11", 2), ("D9", 3), ("F9", 3), ("F10", 3),
    ("C6", 4), ("C8", 4), ("D6", 4), ("D8", 4), ("E8", 4), ("F7", 4), ("E2", 5), ("F2", 5),
    ("F5", 5), ("F6", 5), ("G1", 5), ("G5", 5), ("G6", 5), ("H4", 5), ("H5", 6), ("J6", 6),
    ("K5", 6), ("K6", 6), ("L5", 6), ("M1", 6), ("M5", 6), ("N3", 6), ("N4", 6), ("P1", 6),
    ("P2", 6), ("R1", 6), ("R2", 6), ("L7", 7), ("L8", 7), ("M6", 7), ("M7", 7), ("M9", 7),
    ("N6", 7), ("N8", 7), ("P5", 7), ("P6", 7), ("P7", 7), ("P8", 7), ("R5", 7), ("R7", 7),
    ("T4", 7), ("T5", 7), ("T6", 7), ("T8", 7), ("L10", 8), ("M10", 8), ("M11", 8), ("M12", 8),
    ("N9", 8), ("N11", 8), ("N12", 8), ("P9", 8), ("P11", 8), ("P12", 8), ("R9", 8), ("T9", 8),
    ("T11", 8),
)
PULL_SET = 1        # the swapped set (the first probe image used PULL_SET 0)
# ball P14 = FPGA suspend: the own bitgen writes no suspend option, so suspend-off is unproven -> P14 keeps PULLDOWN in
# every set (a PULLUP could suspend the FPGA and the MCU app waits on register 0x49 forever = no USB recovery)
PULL_FIXED = {"P14": "PULLDOWN"}
BANK_IOTYPE = {4: "LVCMOS33"}


def probe_port(ball):
    return "probe_%s" % ball.lower()


def probe_pins():
    """(port, ball, IOTYPE, PULLMODE) per probe ball, bit i of the bank words = PROBE_BALLS[i]"""
    return [(probe_port(b), b, BANK_IOTYPE.get(bank, "LVCMOS18"), PULL_FIXED.get(b, ("PULLUP", "PULLDOWN")[(i + PULL_SET) % 2]))
            for i, (b, bank) in enumerate(PROBE_BALLS)]
