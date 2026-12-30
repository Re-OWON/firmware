# Memory mapping probes: do the RAM shapes of the design map onto EG4 block RAMs without extra
# logic (docs/developer/31-interfaces.md)? Usage (cwd = fpga/): python -m scope.verify.probes.mem_probes OUTDIR
# (Python with Amaranth). Writes one Verilog file per probe into OUTDIR; the run script of this
# folder synthesizes them and compares the block RAM cells with expect.tsv.
#   p_span:    1024 x 16, write core / read lcd (span RAM)
#   p_overlay: 76800 x 4, write core / read lcd (overlay)
#   p_store:   4096 x 8, write + read core (one store RAM)
import os, sys
from amaranth.hdl import *
from amaranth.back import verilog
from common.eg4 import block_ram


class DualClockRam(Elaboratable):
    def __init__(self, width, depth, rd_domain):
        self.width, self.depth, self.rd_domain = width, depth, rd_domain
        self.wr_en = Signal(); self.wr_addr = Signal(range(depth)); self.wr_data = Signal(width)
        self.rd_addr = Signal(range(depth)); self.rd_data = Signal(width)
        self.domains = [ClockDomain("core")] + ([ClockDomain(rd_domain)] if rd_domain != "core" else [])

    def elaborate(self, platform):
        m = Module()
        m.domains += self.domains
        m.submodules.ram = ram = block_ram(self.width, self.depth)
        wr = ram.write_port(domain="core")
        rd = ram.read_port(domain=self.rd_domain, transparent_for=())
        m.d.comb += [wr.en.eq(self.wr_en), wr.addr.eq(self.wr_addr), wr.data.eq(self.wr_data),
                     rd.addr.eq(self.rd_addr)]
        # registered output (docs/developer/31-interfaces.md: a RAM output feeds a register)
        m.d[self.rd_domain] += self.rd_data.eq(rd.data)
        return m


out = sys.argv[1]
os.makedirs(out, exist_ok=True)
for name, (w, d, dom) in {"p_span": (16, 1024, "lcd"), "p_overlay": (4, 76800, "lcd"), "p_store": (8, 4096, "core")}.items():
    p = DualClockRam(w, d, dom)
    # clocks as ports (else the RAM is constant and removed)
    ports = [p.wr_en, p.wr_addr, p.wr_data, p.rd_addr, p.rd_data] + [d.clk for d in p.domains]
    with open(os.path.join(out, name + ".v"), "w") as f:
        f.write(verilog.convert(p, name=name, ports=ports, emit_src=False))
    print("wrote", name)
