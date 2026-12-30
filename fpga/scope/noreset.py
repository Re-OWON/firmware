# Registers of the core blocks without a reset (rule: docs/developer/43-top.md, "Which core registers have a
# reset"): each reset_less register is named here in its class, next to its declaration. The marks
# do not change the design. The chip testbench is built from them (scope/verify/chip/mk_held_vh.py): a
# register without a reset and without a mark stops that generator.
from amaranth.hdl import Value
from amaranth.hdl._ast import SignalDict

MARKS = SignalDict()        # register -> None (it holds) or its valid bit


def holds(*regs):
    """regs load only under an enable that is 0 for any pad input while the registers with a reset
    are at their reset values. The chip testbench checks that they keep their start value during
    the reset"""
    for reg in regs:
        MARKS[Value.cast(reg)] = None


def read_under(valid, *regs):
    """regs may change during the reset: they are read only under `valid`, a register with a reset
    or a combination of such registers"""
    for reg in regs:
        MARKS[Value.cast(reg)] = Value.cast(valid)
