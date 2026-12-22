# Verilog emit of one block, the core top or the chip top (build host only, through toolchain/gf.sh; see fpga/README.md):
#   cd fpga && $AMARANTH_PY -m hds307s.emit <block|top|chip> OUTDIR [name=int ...]
# block = a key of classes() below. name=int: constructor parameters (e.g. recorder slots=1); default = the values the
# top builds. top / chip: the image is one top.ImageSpec built here from the environment (image_spec; this CLI entry is
# the only place that reads it): HDS_REDUCED=1 (unit image: reduced core + unit test bank, clk_io.py), HDS_TEST_FLAG=1
# (caps test flag) and HDS_BUILD=<hex> (build word 0x06, 0 when unset).
# Writes OUTDIR/<block>.v; module name = the block name (chip: hds307s_fpga, the name the flow expects). A block with
# a status record is wrapped in Packed (below). The output is generated; never edit it by hand. emit_src=False:
# comments and line numbers do not reach the Verilog, Python Signal names do (testbenches and fault injection use them).
import os, re, sys

from amaranth.back import verilog
from amaranth.hdl import Cat, ClockDomain, Module
from amaranth.hdl._ir import Fragment, PortDirection
from amaranth.hdl._xfrm import DomainCollector
from amaranth.lib import wiring
from amaranth.lib.wiring import Out

from .iface import pack_words, event_fields


class Packed(wiring.Component):
    """a block with its status record replaced by the packed read words (pack_words, 16 bits per readable
    address in address order = the facade's view), so block tbs check the register formats; each event field of the
    record (iface.event_fields: one-clock pulses on no read row) is an Out(1) port of its name"""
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
                    m.d.comb += (ours.eq(theirs) if mem.flow == Out else theirs.eq(ours))   # flow seen from the block
        return m

def classes():
    """the emit targets, name -> class: the blocks of top.BLOCKS, the low-pass, the resampler, the core top and the chip top"""
    from .top import BLOCKS, Top
    from .chip import Chip
    from .lowpass import LowPass
    from .resample import Resampler
    return dict(BLOCKS, lowpass=LowPass, resample=Resampler, top=Top, chip=Chip)


def convert_block(dut, name):
    """Verilog of a block whose clock domains are not defined inside it (clk/rst of the core domain, fe_clk/fe_rst, ...):
    Amaranth creates a missing domain's clk/rst input ports in the iteration order of a set of domain NAMES (str hash =
    PYTHONHASHSEED), so the port order of a block flipped between runs. Here the missing domains are defined sorted by
    name and their clk/rst are the last ports in that order: one block = one text, any hash seed"""
    fragment = Fragment.get(dut, None)
    collector = DomainCollector()
    collector(fragment)
    domains = [ClockDomain(d) for d in sorted(collector.used_domains - collector.defined_domains - {"comb"})]
    fragment.add_domains(*domains)
    ports = {"__".join(map(str, path)): (value.as_value() if hasattr(value, "as_value") else value,
                                         PortDirection.Input if member.flow == wiring.In else PortDirection.Output)
             for path, member, value in dut.signature.flatten(dut)}
    for d in domains:
        ports[d.clk.name] = (d.clk, PortDirection.Input)
        ports[d.rst.name] = (d.rst, PortDirection.Input)
    text, _ = verilog.convert_fragment(fragment, ports, name, emit_src=False)
    return text


def image_spec(env):
    """the image of this emit (top.ImageSpec) from the environment: HDS_REDUCED=1 = unit, else HDS_TEST_FLAG=1 = test,
    else product; caps = regmap_v3.image_caps, build = HDS_BUILD (hex)"""
    from .top import ImageSpec
    from .regmap_v3 import image_caps
    reduced, test = env.get("HDS_REDUCED") == "1", env.get("HDS_TEST_FLAG") == "1"
    name = "unit" if reduced else "test" if test else "product"
    return ImageSpec(name, image_caps(reduced, test), int(env.get("HDS_BUILD", "0"), 16))


if __name__ == "__main__":
    blk, out = sys.argv[1], sys.argv[2]
    params = {k: int(v) for k, v in (a.split("=") for a in sys.argv[3:])}
    if blk in ("top", "chip"):           # the image: built once, here (the only environment read)
        params["spec"] = image_spec(os.environ)
    cls = classes()[blk](**params)
    if blk not in ("top", "chip") and "status" in cls.signature.members:
        cls = Packed(blk, cls)   # register owner name = block name
    os.makedirs(out, exist_ok=True)
    if blk == "chip":                    # chip: pins as ports, module name of the flow (hds307s_fpga)
        text = verilog.convert(cls, name="hds307s_fpga", ports=cls.ports(), emit_src=False)
    else:
        text = verilog.convert(cls, name=blk, emit_src=False) if blk == "top" else convert_block(cls, blk)
    # functional names: an unnamed Signal (e.g. `a, b = Signal(), Signal()`) would emit as $signal$N
    unnamed = sorted(set(re.findall(r"\\\$signal\$\d+", text)))
    if unnamed:
        sys.exit("emit %s FAILED: %d unnamed signals (%s); give them name= (fpga/tools/name_tuple_signals.py)"
                 % (blk, len(unnamed), " ".join(unnamed[:5])))
    with open(os.path.join(out, blk + ".v"), "w") as f:
        f.write("// generated by fpga/hds307s/emit.py from fpga/hds307s/%s.py (Amaranth); do not edit\n" % blk + text)
    print("wrote", blk + ".v", text.count("\n"), "lines")
