# Verilog emit of one block, the core top or the chip top (see fpga/README.md):
#   cd fpga && $AMARANTH_PY -m hds307s.emit <block|top|chip> OUTDIR [name=int ...]
# block = a key of classes() below; name=int: constructor parameters (a class whose __init__ takes
# them; default = the values the top builds). top / chip: the image is one top.ImageSpec built from
# the environment (image_spec). HDS_IMAGE=product|debug|unit (default product) and HDS_BUILD=<hex>
# (chip only: HDS_IMAGE=restore = the restore chip, restore.py)
# (build word 0x06, 0 when unset). A block with a status record is wrapped in Packed (below).
# HDS_VERILOG=<store>: copies the text of the unchanged package from there (emit_store.py).
# Writes OUTDIR/<block>.v (chip: module hds307s_fpga, the name the flow expects). The output is
# generated, never edit it by hand: comments and line numbers do not reach the Verilog, names do.
import json, os, re, sys
from importlib import metadata

from amaranth.back import verilog
from amaranth.hdl import Cat, Module
from amaranth.lib import wiring
from amaranth.lib.wiring import Out

from . import emit_store, regmap_v3
from .regrecords import pack_words, event_fields


class Packed(wiring.Component):
    """a block with its status record replaced by the packed read words (pack_words, 16 bits per
    readable address in address order = the facade's view), so block tbs check the register
    formats; each event field of the record (regrecords.event_fields: one-clock pulses on no read
    row) is an Out(1) port of its name"""
    def __init__(self, blk, dut):
        self.blk, self.dut = blk, dut
        self.n = len(pack_words(blk, dut.status))
        self.events = event_fields(blk)
        members = {k: v for k, v in dut.signature.members.items() if k != "status"}
        assert not set(self.events) & set(members), "event field name = a block port"
        super().__init__(dict(members, status=Out(16 * self.n), **{f: Out(1) for f in self.events}))

    def elaborate(self, platform):
        m = Module()
        m.submodules.dut = self.dut
        for name, member in self.dut.signature.members.items():
            if name == "status":
                words = pack_words(self.blk, self.dut.status)
                m.d.comb += self.status.eq(Cat(*(words[a] for a in sorted(words))))
                m.d.comb += [getattr(self, f).eq(getattr(self.dut.status, f)) for f in self.events]
            elif member.is_port:
                ours, theirs = getattr(self, name), getattr(self.dut, name)
                m.d.comb += (ours.eq(theirs) if member.flow == Out else theirs.eq(ours))
            else:
                for path, mem, theirs in member.signature.flatten(getattr(self.dut, name)):
                    ours = getattr(self, name)
                    for p in path:
                        ours = ours[p] if isinstance(p, int) else getattr(ours, p)
                    # flow seen from the block
                    m.d.comb += (ours.eq(theirs) if mem.flow == Out else theirs.eq(ours))
        return m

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


def classes():
    """the emit targets, name -> class: the blocks of top.BLOCKS, the low-pass, the prefetch stage,
    the record capture and its three parts, the core top and the chip top"""
    from .top import BLOCKS, Top
    from .chip import Chip
    from .lowpass import LowPass
    from .prefetch import Prefetch
    from .record_capture import RecordCapture
    from .record_writer import RecordWriter
    from .segment_table import SegmentTable
    from .slot_manager import SlotManager
    return dict(BLOCKS, prefetch=Prefetch, lowpass=LowPass, top=Top, chip=Chip,
                record_capture=RecordCapture, record_writer=RecordWriter, slot_manager=SlotManager, segment_table=SegmentTable)


def image_spec(env):
    """the image of this emit (top.ImageSpec) from the environment: HDS_IMAGE = product (default),
    debug (product + unit test bank page 1) or unit (product + the whole unit test bank, see
    testbank.py) or restore (the chip of restore.py); ImageSpec refuses any other value, which ends the emit. build = HDS_BUILD (hex)"""
    from .top import ImageSpec
    try:
        return ImageSpec(env.get("HDS_IMAGE", "product"), int(env.get("HDS_BUILD", "0"), 16))
    except ValueError as e:
        sys.exit("emit FAILED: HDS_IMAGE / HDS_BUILD: %s" % e)


if __name__ == "__main__":
    require_pinned_amaranth()
    if len(sys.argv) < 3 or sys.argv[1] not in classes() or not all(re.fullmatch(r"\w+=-?\d+", a) for a in sys.argv[3:]):
        sys.exit("emit FAILED: arguments are <block> OUTDIR [name=int ...], block one of: " + " ".join(classes()))
    blk, out = sys.argv[1], sys.argv[2]
    params = {k: int(v) for k, v in (a.split("=") for a in sys.argv[3:])}
    if blk in ("top", "chip"):           # the image: built once, here (the only environment read)
        params["spec"] = image_spec(os.environ)
    if os.environ.get("HDS_VERILOG") and len(sys.argv) == 3:
        if emit_store.take(os.environ["HDS_VERILOG"], emit_store.key(blk, params.get("spec")), out):
            print("took", blk + ".v", "from HDS_VERILOG")
            sys.exit()
    # the register table and the record structs of the blocks agree
    regmap_v3.check()
    from .top import RESTORE
    restore = blk in ("top", "chip") and params["spec"].kind == RESTORE
    if restore and blk == "top":
        sys.exit("emit FAILED: HDS_IMAGE=restore has no core, emit chip")
    if restore:
        from .restore import RestoreChip
        cls = RestoreChip(params["spec"].build)
    else:
        cls = classes()[blk](**params)
    if blk not in ("top", "chip") and "status" in cls.signature.members:
        cls = Packed(blk, cls)   # register owner name = block name
    os.makedirs(out, exist_ok=True)
    # chip: pins as ports, module name of the flow (hds307s_fpga)
    if blk == "chip":
        text = verilog.convert(cls, name="hds307s_fpga", ports=cls.ports(), emit_src=False)
    else:
        text = verilog.convert(cls, name=blk, emit_src=False)
    # functional names: an unnamed Signal (e.g. `a, b = Signal(), Signal()`) is emitted as $signal,
    # $signal$N, an unnamed memory port or other interface as $signature__<member>, with $N from the
    # second one on
    unnamed = sorted(set(re.findall(r"\$sig(?:nal|nature)\S*", text)))
    if unnamed:
        sys.exit("emit %s FAILED: %d unnamed signals (%s); give a Signal name= (fpga/tools/name_tuple_signals.py), "
                 "make a memory port with eg4.read_port / write_port"
                 % (blk, len(unnamed), " ".join(unnamed[:5])))
    # a block input that nothing drives is a constant 0 in the text
    if blk in ("top", "chip"):
        from .port_check import constant_pins, foreign_ports, undriven
        loose = undriven(text, "hds307s_fpga" if blk == "chip" else blk, cls)
        if loose:
            sys.exit("emit %s FAILED: undriven inputs (connect them in top.py or chip.py): %s" % (blk, " ".join(loose)))
    if blk == "chip":                    # every port is a pin of the pin table (pins.py)
        from .pins import PINS
        foreign = foreign_ports(text, "hds307s_fpga", cls.pins)
        if foreign:
            sys.exit("emit chip FAILED: ports that are no pin (a clock domain that chip.py does not define?): " + " ".join(foreign))
        # every output pin has a driver; the restore image holds the pins of its table on constants
        stuck = constant_pins(text, "hds307s_fpga", [pin for pin, direction in PINS if direction == "o"])
        if restore:
            stuck = sorted(set(stuck) ^ set(cls.constant_pins))
            if stuck:
                sys.exit("emit chip FAILED: constant output pins against LEVELS (restore.py): " + " ".join(stuck))
        elif stuck:
            sys.exit("emit chip FAILED: output pins that nothing drives (pads.py): " + " ".join(stuck))
    with open(os.path.join(out, blk + ".v"), "w") as f:
        f.write("// generated by fpga/hds307s/emit.py from fpga/hds307s/%s.py (Amaranth); do not edit\n" % ("restore" if restore else blk) + text)
    # the clock constraints of place and route belong to this netlist
    if blk == "chip":
        from .clock_table import PLL_CLOCKS, RESTORE_PLL_CLOCKS, sdc
        with open(os.path.join(out, "clocks.sdc"), "w") as f:
            f.write(sdc(RESTORE_PLL_CLOCKS if restore else PLL_CLOCKS))
    print("wrote", blk + ".v", text.count("\n"), "lines")
