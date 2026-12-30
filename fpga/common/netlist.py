# What the emit entries share (scope/emit.py, restore/emit.py): the check of the Amaranth install, the
# conversion of a part to Verilog with the checks of its text, and the writing of OUT/<target>.v and
# clocks.sdc. A failed check ends the emit with a line `emit ... FAILED: ...` and writes nothing.
import json, os, re, sys
from importlib import metadata

from amaranth.back import verilog
from amaranth.hdl import ClockDomain

from boards import BOARD
from .ball_check import driven_inputs
from .clock_table import sdc
from .port_check import constant_pins, foreign_ports, undriven

CHIP_MODULE = BOARD.top


def require_pinned_amaranth():
    """exit unless the installed Amaranth is the fork pinned in toolchain/amaranth_pin.txt. The fork
    reports the version of its base plus the distance in commits, so the version alone cannot tell
    it from another tree: the commit pip recorded for the install (direct_url.json of the
    distribution) has to be the pinned one as well. Upstream Amaranth orders the clock and reset
    ports of undefined clock domains by string hash and leaves some Signal names unset, so its text
    differs"""
    pin_file = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "toolchain", "amaranth_pin.txt")
    try:
        with open(pin_file) as f:
            pin = dict(l.strip().split("=", 1) for l in f if l.strip() and not l.startswith("#"))
    except OSError as e:
        sys.exit("emit FAILED: no pin file for the Amaranth fork (%s)" % e)
    import amaranth
    try:
        direct = json.loads(metadata.distribution("amaranth").read_text("direct_url.json") or "{}")
    except metadata.PackageNotFoundError:
        direct = {}
    installed = direct.get("vcs_info", {}).get("commit_id", "no vcs commit recorded")
    if amaranth.__version__ != pin["version"] or installed != pin["commit"]:
        sys.exit("emit FAILED: Amaranth %s (%s) is not the pinned fork %s (%s, commit %s).\n"
                 "install it with: pip install \"amaranth @ git+%s@%s\"\n"
                 "(pin: toolchain/amaranth_pin.txt)" % (amaranth.__version__, installed, pin["tag"], pin["version"],
                                                        pin["commit"], pin["url"], pin["commit"]))


def build_word(env):
    """the build word 0x06 of the image: HDS_BUILD (hex) of the environment, 0 when unset"""
    try:
        return int(env.get("HDS_BUILD", "0"), 16)
    except ValueError as e:
        sys.exit("emit FAILED: HDS_BUILD: %s" % e)


def refuse(target, fault, names):
    """exit when a check of the emitted text found `names`"""
    if names:
        sys.exit("emit %s FAILED: %s: %s" % (target, fault, " ".join(names)))


def verilog_text(target, part, module, ports=None, reset_less=()):
    """the Verilog of `part` with functional names: an unnamed Signal (e.g. `a, b = Signal(), Signal()`)
    is emitted as $signal, $signal$N, an unnamed memory port or other interface as
    $signature__<member>, with $N from the second one on. A clock domain
    that `part` uses and does not define becomes the ports <domain>_clk and <domain>_rst, a domain
    named in `reset_less` only the first"""
    text = verilog.convert(part, name=module, ports=ports, emit_src=False,
                           missing_domain=lambda domain: ClockDomain(domain, reset_less=domain in reset_less))
    unnamed = sorted(set(re.findall(r"\$sig(?:nal|nature)\S*", text)))
    if unnamed:
        sys.exit("emit %s FAILED: %d unnamed signals (%s); give a Signal name= (fpga/common/name_tuple_signals.py), "
                 "make a memory port with eg4.read_port / write_port"
                 % (target, len(unnamed), " ".join(unnamed[:5])))
    return text


def refuse_undriven(target, text, module, part):
    """a block input that nothing drives is a constant 0 in the text"""
    refuse(target, "undriven inputs (connect them in the part above)", undriven(text, module, part))


def chip_text(chip, source):
    """(Verilog, output pins on a constant) of a chip top with the pins of pins.py as its ports; which
    pins may be constant is the rule of the image. source = the file that defines the chip"""
    refuse("chip", "pins that drive a ball which has to be an input (INPUT_BALLS of the board)", driven_inputs(BOARD))
    text = verilog_text("chip", chip, CHIP_MODULE, chip.ports())
    refuse_undriven("chip", text, CHIP_MODULE, chip)
    refuse("chip", "ports that are no pin (a clock domain that %s does not define?)" % source,
           foreign_ports(text, CHIP_MODULE, chip.pins))
    return text, constant_pins(text, CHIP_MODULE, [pin for pin, direction in BOARD.pins.PINS if direction == "o"])


def write_netlist(out, target, entry, source, text, pll_clocks=None):
    """write OUT/<target>.v and, for a chip (pll_clocks = its list of clock_table.py), the clock
    constraints of place and route, which belong to this netlist"""
    os.makedirs(out, exist_ok=True)
    with open(os.path.join(out, target + ".v"), "w") as f:
        f.write("// generated by fpga/%s from fpga/%s (Amaranth); do not edit\n" % (entry, source) + text)
    if pll_clocks is not None:
        with open(os.path.join(out, "clocks.sdc"), "w") as f:
            f.write(sdc(pll_clocks))
    print("wrote", target + ".v", text.count("\n"), "lines")
