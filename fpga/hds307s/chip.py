# Chip top hds307s_fpga (docs/43): what place and route builds into the bitstream. One top-level port per chip pin
# (pins.py), named as the pin. Four parts side by side, each with a signature; all connections between them are here:
#   u_clocks    PLLs, global clock buffers, capture phase stepper (clocks.py, clock_table.py)
#   u_pads      pad registers, pin order, external bus pads, sleep gates and reload trigger (pads.py, multiboot.py)
#   u_core      the oscilloscope itself (top.py), the same in every image
#   u_testbank  on-device self-tests (testbank.py), only in the test and unit images
# Chip(spec): the image (top.ImageSpec, built by emit.py). The unit image also gets the pull-probe input pins (probe.py).
# Emit: `python -m hds307s.emit chip OUTDIR` (module name hds307s_fpga, plus the clock constraints clocks.sdc).
# Verification: fpga/verify/chip/verify.sh (chip testbench + budget synthesis), fpga/verify/chip/pnr.sh (place and route).
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Elaboratable, IOPort, Module, ResetSignal, Signal
from amaranth.lib.wiring import connect

from . import regmap_v3
from .clock_table import DOMAIN_CLOCK
from .iface import DOMAINS
from .clocks import Clocks
from .pads import Pads
from .pins import PINS
from .probe import probe_pins
from .testbank import LOCAL_DOMAINS, REG_UT_FIRST, UnitTestBank
from .top import ImageSpec, Top


class Chip(Elaboratable):
    def __init__(self, spec):
        if not isinstance(spec, ImageSpec):
            raise TypeError("Chip(spec): an ImageSpec (built by emit.py), not %r" % (spec,))
        self.spec = spec
        self.pins = {}
        for name, direction in PINS:
            self.pins[name] = IOPort(1, name=name) if direction == "io" else Signal(name=name)
        self.probe = [port for port, *_ in probe_pins()] if spec.unit else []   # pull-probe inputs (probe.py)
        for name in self.probe:
            self.pins[name] = Signal(name=name)

    def ports(self):
        return [self.pins[name] for name, direction in PINS if direction != "io"] + [self.pins[n] for n in self.probe]

    def elaborate(self, platform):
        m = Module()
        m.submodules.u_clocks = clocks = Clocks()
        m.submodules.u_core = core = Top(self.spec, own_domains=False)
        m.submodules.u_pads = pads = Pads(self.pins)
        self.blocks = {"u_clocks": clocks, "u_core": core, "u_pads": pads}      # read by port_check.py, as is `tied`
        self.tied = ()
        m.d.comb += [core.clk[domain].eq(clocks.clk[DOMAIN_CLOCK[domain]]) for domain in DOMAINS]
        # The shared clock domains belong here: a domain that one part defines does not exist in the parts beside it, and
        # its clock and reset would become two more ports of the chip there (port_check.py foreign_ports refuses that)
        for domain, net in DOMAIN_CLOCK.items():
            # `core` has no domain reset: with some 7000 flip-flops its reset needs a register per block (top.py)
            m.domains += ClockDomain(domain, reset_less=domain == "core")
            m.d.comb += ClockSignal(domain).eq(clocks.clk[net])
            if domain != "core":
                m.d.comb += ResetSignal(domain).eq(~clocks.released[domain])
        m.d.comb += [
            clocks.clk_in.eq(self.pins["clk_in"]),
            clocks.cap_phase.eq(core.top_settings.cap_phase), clocks.cmd_cap_phase.eq(core.cmd.cmd_cap_phase),
            core.released.eq(clocks.released["core"]), pads.core_released.eq(clocks.released["core"]),
            pads.lock.eq(clocks.lock), pads.lock_lost.eq(clocks.pll_lock_lost), pads.clk_lcd_out.eq(clocks.clk_lcd_out),
            pads.dac.eq(core.dac), pads.gen_on.eq(core.gen_on), pads.sleep.eq(core.top_settings.sleep),
        ]
        connect(m, pads.adc, core.adc)
        connect(m, pads.exmc, core.exmc)
        connect(m, core.lcd, pads.lcd)
        connect(m, core.board, pads.board)
        connect(m, core.gen_pins, pads.gen_pins)

        if regmap_v3.has_row(REG_UT_FIRST, self.spec.kind):
            m.submodules.u_testbank = bank = UnitTestBank(self.spec.kind)
            m.d.comb += [getattr(bank, net).eq(clocks.clk[net]) for net in LOCAL_DOMAINS.values()]
            m.d.comb += [bank.core_count.eq(core.timebase), bank.pll_lock.eq(clocks.lock),
                         bank.psdone.eq(clocks.pll0_psdone), bank.psstep.eq(clocks.pll0_psstep),
                         bank.addr.eq(pads.exmc.addr), bank.ncs.eq(pads.exmc.ncs), bank.noe.eq(pads.exmc.noe),
                         pads.bank_rd.eq(bank.rd), pads.bank_d.eq(bank.d_out)]
            if self.probe:
                m.d.comb += bank.probe.eq(Cat(self.pins[name] for name in self.probe))
            self.blocks["u_testbank"] = bank
        else:                            # no bank on the bus: these inputs keep their reset value 0
            self.tied = ("u_pads.bank_rd", "u_pads.bank_d")
        return m
