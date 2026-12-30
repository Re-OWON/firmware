# Verilog emit of one block, the core top or the chip top (see fpga/README.md):
#   cd fpga && $AMARANTH_PY -m scope.emit <block|top|chip> OUTDIR [name=int ...]
# block = a key of classes() below; name=int: constructor parameters (a class whose __init__ takes
# them; default = the values the top builds). top / chip: the image is one top.ImageSpec built from
# the environment (image_spec). HDS_IMAGE=product|debug|unit (default product) and HDS_BUILD=<hex>
# (build word 0x06, 0 when unset). HDS_BOARD=<board> (fpga/boards/__init__.py). A block with a status record is wrapped in Packed (below).
# HDS_VERILOG=<store>: copies the text of the unchanged package from there (emit_store.py).
# Writes OUTDIR/<block>.v (chip: module hds307s_fpga, the name the flow expects). The output is
# generated, never edit it by hand: comments and line numbers do not reach the Verilog, names do.
import os, re, sys

from amaranth.hdl import Cat, Module
from amaranth.lib import wiring
from amaranth.lib.wiring import Out

from . import emit_store, regmap_v3
from boards import BOARD
from common.clock_table import PRODUCT
from common.netlist import build_word, chip_text, refuse, refuse_undriven, require_pinned_amaranth, verilog_text, write_netlist
from .regrecords import pack_words, event_fields


# clock domains of a converter link: a block emitted alone has them without a reset, as chip.py
LINK_DOMAINS = ("lane_word", "lane_pad", "adc_out")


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


def classes():
    """the emit targets, name -> class: the blocks of top.BLOCKS, the low-pass, the prefetch stage,
    the record capture and its three parts, the capture part and the set-up buses of the LVDS
    boards, the core top and the chip top; the link block only for a board that has its rows"""
    from .top import BLOCKS, Top
    if BOARD.has_link:
        from .link_chip import LinkChip as Chip
    else:
        from .chip import Chip
    from .lowpass import LowPass
    from .link import Link
    from .lvds_capture import LvdsCapture
    from .prefetch import Prefetch
    from .record_capture import RecordCapture
    from .record_writer import RecordWriter
    from .segment_table import SegmentTable
    from .setup_bus import SetupBus
    from .slot_manager import SlotManager
    link = {"link": Link} if BOARD.has_link else {}
    return dict(BLOCKS, **link, prefetch=Prefetch, lowpass=LowPass, lvds_capture=LvdsCapture, top=Top, chip=Chip,
                record_capture=RecordCapture, record_writer=RecordWriter, slot_manager=SlotManager, segment_table=SegmentTable,
                setup_bus=SetupBus)


def image_spec(env):
    """the image of this emit (top.ImageSpec) from the environment: HDS_IMAGE = product (default),
    debug (product + unit test bank page 1) or unit (product + the whole unit test bank, see
    testbank.py); ImageSpec refuses any other value, which ends the emit. build = HDS_BUILD (hex)"""
    from .top import ImageSpec
    try:
        return ImageSpec(env.get("HDS_IMAGE", "product"), build_word(env))
    except ValueError as e:
        sys.exit("emit FAILED: HDS_IMAGE: %s" % e)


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
    try:
        part = classes()[blk](**params)
    except ValueError as e:              # a parameter, or an image kind this board does not have
        sys.exit("emit %s FAILED: %s" % (blk, e))
    if blk == "chip":
        text, constant = chip_text(part, "chip.py")
        refuse(blk, "output pins that nothing drives (pads.py)", constant)
    else:
        if blk != "top" and "status" in part.signature.members:
            part = Packed(blk, part)     # register owner name = block name
        text = verilog_text(blk, part, blk, reset_less=LINK_DOMAINS)
        if blk == "top":
            refuse_undriven(blk, text, blk, part)
    write_netlist(out, blk, "scope/emit.py", "scope/%s.py" % blk, text, PRODUCT if blk == "chip" else None)
