# Position tests of the LCD scan and the picture (fpga/scope/compose.py, fpga/restore/chip.py).


def within(x, bounds):
    """x lies in bounds = (first, last), both included"""
    return (x >= bounds[0]) & (x <= bounds[1])
