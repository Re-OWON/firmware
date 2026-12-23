# Chip tb helper (build host, cwd = the directory that holds the package hds307s, Amaranth venv; run by chip/verify.sh for every emitted chip, the
# damaged ones as well): writes held_regs.vh in OUT, included by tb_reset.vh. For every register of the core it compares the
# value with the start value (init) on each clock while the domain is held, and sets moved_<block> on the first difference.
# Left out are only the registers read under a valid bit (noreset.read_under): they may change during the reset.
# The list is the design itself (the elaborated chip), under the names the emitted Verilog has.
# A register without a reset that noreset.py does not name stops this script, as does a valid bit without a reset.
# Not seen here: the output registers of memories and of hard blocks (RAM, multiplier). They have no reset either; what
# they feed is a register with a reset or data under a valid bit.
#   HDS_IMAGE=product|debug|unit python verify/chip/mk_held_vh.py OUT
import os, sys
sys.path.insert(0, os.getcwd())

from amaranth.hdl._ast import SignalSet
from amaranth.hdl._ir import Fragment, Instance
from amaranth.hdl._xfrm import LHSMaskCollector
from amaranth.lib.cdc import FFSynchronizer

from hds307s.chip import Chip
from hds307s.emit import image_spec
from hds307s.noreset import MARKS

# domain -> its clock in the testbench
CLOCKS = {"core": "dut.u_clocks.clk_cap125_ps", "lcd": "dut.u_clocks.clk_lcd_pix"}


def registers(design):
    """(module path, register, its register bits, domain, has a reset, is a stage of a library synchronizer) for each
    register of the core. A Signal can hold registers and combinational bits (a status struct): the mask names the registers"""
    synchronizers = {fragment for part, fragment in design.elaboratables.items() if isinstance(part, FFSynchronizer)}
    clock_of = {id(domain.clk): name for name, domain in design.fragment.domains.items()}
    for fragment, info in design.fragments.items():
        if info.name[1:2] != ("u_core",):
            continue
        if isinstance(fragment, Instance):
            if fragment.type == "DFF":                       # eg4.keep_reg: a flip-flop cell without a reset
                (clock,) = fragment.ports["CLK"][0]._rhs_signals()
                for reg in fragment.ports["Q"][0]._lhs_signals():
                    yield info.parent, reg, (1 << len(reg)) - 1, clock_of[id(clock)], False, False
            continue
        for domain, statements in fragment.statements.items():
            if domain != "comb":
                driven = LHSMaskCollector()
                driven.visit_stmt(statements)
                for reg, bits in driven.lhs.items():
                    yield fragment, reg, bits, domain, not reg.reset_less, fragment in synchronizers


def verilog_name(path):
    """escaped names, because some are Verilog keywords (`table`, `event`) or hold a $"""
    return ".".join("\\" + name + " " for name in path)


chip = Chip(image_spec(os.environ))
design = Fragment.get(chip, None).prepare(ports=[(None, port, None) for port in chip.ports()], hierarchy=("dut",))
lines, seen, count, errors = {domain: [] for domain in CLOCKS}, SignalSet(), {}, []
found = list(registers(design))
no_reset = SignalSet(reg for _, reg, _, _, has_reset, _ in found if not has_reset)
for fragment, reg, bits, domain, has_reset, synchronizer in found:
    if reg in seen:                                          # one kept register = one cell per bit
        continue
    seen.add(reg)
    info = design.fragments[fragment]
    if reg not in info.signal_names:                         # nothing reads it (a cell output): it is not in the Verilog
        continue
    path = (*info.name, info.signal_names[reg])
    if has_reset:
        kind = "with a reset"
        if reg in MARKS:
            errors.append(".".join(path) + ": has a reset and a mark in noreset.py")
    elif synchronizer:                                       # both stages follow a toggle that has a reset
        kind = "hold"
    elif reg not in MARKS:
        errors.append(".".join(path) + ": no reset, and neither noreset.holds nor noreset.read_under names it")
        continue
    elif MARKS[reg] is None:
        kind = "hold"
    else:
        kind = "read under a valid bit"
        if any(valid in no_reset for valid in MARKS[reg]._rhs_signals()):
            errors.append(".".join(path) + ": its valid bit has no reset")
    count[kind] = count.get(kind, 0) + 1
    if kind != "read under a valid bit":
        block = path[2] if len(path) > 3 else "top"          # dut.u_core.<block>...
        if domain == "lcd":
            block = "scan"
        value = verilog_name(path)
        if bits != (1 << len(reg)) - 1:
            value = "(%s & %d'h%x)" % (value, len(reg), bits)
        lines[domain].append((block, value, "%d'h%x" % (len(reg), reg.init & bits), ".".join(path[2:])))
if errors:
    sys.exit("held_regs.vh FAILED:\n  " + "\n  ".join(errors))
with open(os.path.join(sys.argv[1], "held_regs.vh"), "w") as f:
    f.write("// generated by fpga/verify/chip/mk_held_vh.py from the design; do not edit\n")
    f.write("  reg %s;\n" % ", ".join("moved_%s = 0" % block for block in sorted({l[0] for ls in lines.values() for l in ls})))
    for domain, clock in CLOCKS.items():
        # not at time 0: the clock falls there (x -> 0) before the wires of the kept cells have a value
        f.write("  always @(negedge %s) if (dut.u_clocks.running === 1'b0 && $realtime > 0) begin\n" % clock)
        for block, value, start, name in lines[domain]:
            f.write("    if (!moved_%s) if (%s !== %s) begin moved_%s = 1; "
                    "$display(\"changes before the release: %s = %%h at %%0t\", %s, $realtime); end\n"
                    % (block, value, start, block, name, value))
        f.write("  end\n")
print("held_regs.vh: " + ", ".join("%d %s" % (n, kind) for kind, n in sorted(count.items())))
