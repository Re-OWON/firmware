# Clock / IO layer of the chip (spec docs/43), submodule u_clk_io of chip.py. It owns everything between the package
# pins and the core `Top` (top.py, instance u_core): the two PLLs, the global clock buffers, the pad registers
# (IDDR / ODDR), the EXMC data pads with the bit 13/14 swap and the image-ID word, the multiboot latch, the PLL0 phase
# stepper (cap_phase / cmd_cap_phase), two research features (BW-2: DAC clock phase stepper ets_dac_phase, out38
# toggler toggle_ctl / toggle_half; built only where their rows 0xA6-0xA8 exist, caps bw2), the LCD-on delay and the
# unit test bank (unittest.py; page 1 with caps page1). Clock domains: the core's four (core, dac, lcd, fe; DOMAIN_CLOCK) plus
# local pad domains (ps, lcdpad, dacpad, adcpad, ut_*). spec.reduced (ImageSpec "unit", top.py) builds the on-device test image.
# PLL parameters and pad / PLL / GCLK instance names are the stock design's (as in the recovered stock layer
# ../fpga/amaranth/hds307s/clk_io.py), because the flow and its clock constraints
# (toolchain/nextpnr_eg4/hds_clocks.sdc) address them by name. Verification: fpga/verify/chip/.
#
# OPEN-1 rule: the chip reads an open primitive input as 1, so every used primitive input is driven; PLL di / daddr
# stay 0; pll0 psclksel = 1 (C1 = clk_cap125_ps steps) at rest, as in the stock bitstream
# (stock fpga.bin decode: that input is left open = 1), 2 (C2 = DAC) only during a DAC phase step
# (ets_dac_phase).
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, IOBufferInstance, Instance, Module, Mux
from amaranth.hdl import ResetSignal, Signal, signed

from .iface import DOMAINS
from .top import ImageSpec, Top
from .probe import PROBE_BALLS, probe_port
from .unittest import UnitTestBank, REG_UT_FIRST
from .eg4 import carry
from . import regmap_v3

# ADC data pads (IDDR on the capture clock) by core input bit: CH1 (`adc.a`, fifo_a) = adc_d8..d15, CH2 (`adc.b`, fifo_b) =
# adc_d7 d6 d5 d4 d3 d2 d0 d1 (../docs/14 'ADC input stage'); the instance name is the pad site
ADC_IDDR = {
    0: "pad_iol4_r_x40y11_3", 1: "pad_iol4_r_x40y2_1", 2: "pad_iol4_r_x40y17_3", 3: "pad_iol4_r_x40y11_2",
    4: "pad_iol4_r_x40y17_2", 5: "pad_iol4_r_x40y14_3", 6: "pad_iol4_r_x40y20_1", 7: "pad_iol4_r_x40y23_1",
    8: "pad_iol4_r_x40y32_3", 9: "pad_iol4_r_x40y32_2", 10: "pad_iol4_r_x40y44_3", 11: "pad_iol4_r_x40y44_2",
    12: "pad_iol4_r_x40y47_3", 13: "pad_iol4_r_x40y47_2", 14: "pad_iol4_r_x40y53_3", 15: "pad_iol4_r_x40y53_0",
}
ADC_A = (8, 9, 10, 11, 12, 13, 14, 15)
ADC_B = (7, 6, 5, 4, 3, 2, 0, 1)

# LCD: RGB565 one palette bit per pin (../docs/14 'LCD', ball list -> docs/09 pin names), then the sync pins
LCD_RGB = (3, 4, 8, 7, 14,               # B0..B4 = rgb bits 0..4
           15, 17, 16, 0, 19, 2,         # G0..G5 = rgb bits 5..10
           1, 6, 10, 5, 9)               # R0..R4 = rgb bits 11..15
LCD_HSYNC, LCD_VSYNC, LCD_DE, LCD_F8 = 12, 11, 13, 18
LCD_ON_DELAY = 1000                      # lcd_18 low for this many pixel clocks after power-up (stock RTL interface, docs/09 lcd_18)

# board pins (docs/09 FACT rows): Board / FeSerial / GenPins field -> pins, bit 0 first
BOARD_PINS = {
    ("board", "coupling"): ("out45", "out31"), ("board", "atten"): ("out40", "out32"),
    ("board", "bw_limit"): ("out43", "out33"),
    ("board", "gain"): ("out42", "out41", "out44", "out37", "out36", "out34"),
    ("board", "aux_sw"): ("out18", "out19"), ("board", "ofs_pwm"): ("out46", "out47"),
    ("board", "backlight"): ("out20",), ("board", "buzzer"): ("out16",),
    ("ser", "clk"): ("out0",), ("ser", "data"): ("out2",), ("ser", "latch"): ("out26",),
    ("gen_pins", "band_pwm"): ("out28", "out29"), ("gen_pins", "gen_off"): ("out30",),
    ("board", "adc_mux"): ("out38", "out39"), ("board", "toggle_1k"): ("out35",),
}

# EXMC strobe-path rows (regmap_v3.STROBE_PATH, answered here, not by the facade): 0xBE image ID read + multiboot
# write (docs/18), 0x49 fpga_ready; values in MCU bit order
_STROBE = {name: (a, value, key) for a, (name, value, key) in regmap_v3.STROBE_PATH.items()}
REG_ID, IMAGE_ID, MBOOT_KEY = _STROBE["image_id"]    # interface v3 (docs/46 §1; the stock image reports 0x5307);
                                                      # bits 13/14 differ, so a missing pad swap shows in the read;
                                                      # key = 0xB007 at the pads (the stock-image key, bit 13/14 swap)
REG_READY, READY_VALUE, _ = _STROBE["fpga_ready"]     # const 1, no core clock needed
assert set(_STROBE) == {"image_id", "fpga_ready"} and MBOOT_KEY == regmap_v3.RELOAD_SLOTS["A"][0]
REG_SLEEP = regmap_v3.ADDR["sleep"]                  # pad-latched W row (regmap_v3.PAD_WRITES; caps sleep)
SLEEP_FIELDS = {f: lsb for f, lsb, _ in regmap_v3.FIELDS[REG_SLEEP]}
assert set(regmap_v3.PAD_WRITES) == {REG_SLEEP} and set(SLEEP_FIELDS) == {"sleep_adc", "sleep_dac"}


class MultibootTrigger(Elaboratable):
    """The 0xBE reload trigger (docs/18 'Reload'; slots = regmap_v3.RELOAD_SLOTS: name -> (key, address)).

    Clock-free like the single mb_l latch it replaces (docs/43 'multiboot': a clock-free latch): eg4_latch cells, all
    transparent while `write` (a write to 0xBE or to a pad-latched row, regmap_v3.PAD_WRITES, on the bus) holds, all on
    that one enable net, shared with SleepLatch (toolchain/nextpnr_eg4/timing/sta_dec.py judges ONE bus-strobed latch
    enable net, P14m3). `own` = the address is 0xBE: during a write to another row on the net every latch holds (its
    own output is its data term, as mb_addr<k> below); never driven (init 1) = every `write` is an 0xBE write.
    - mb_key_<slot>: the last 0xBE write was that slot's key (value at the end of the write, as mb_l).
    - mb_addr<k> (one latch per address bit that is 1 in some slot): set by a key of a slot whose address has bit k,
      cleared only by a key of a slot whose address has not, held through every other 0xBE write (d = set | q & ~clear,
      the latch's own output in its data term). So dynamic_addr = the last written key's slot address, from that key
      write on, unchanged by the release write (whatever the data bus shows during it) and after it.
    - rebootn is low while a key latch is set AND the address shows that key's slot (the address is an input of the
      rebootn gate, so it is settled at the falling edge): a key write starts the low pulse, the next 0xBE write of any
      other value (fw: 0) ends it, the release = the rising edge. Power-up: INIT 0 = rebootn high, slot A.
    Residual: a data-bus transient that decodes as another slot's key while a write to 0xBE is on the bus moves the
    address there (the held address bit has no end-of-write recovery); with two slots that is a reload of slot A
    instead of B (the power-on image; the reload result reads A's build word 0x06).

    HYPOTHESIS (EG_LOGIC_MBOOT DYNAMIC timing): docs/18 Summary (TD manual 7.3.2) says a low pulse on rebootn reloads
    from {address, 16'h0000}; when the configuration controller samples dynamic_addr (at the falling edge, during the
    low level, at the rising edge or later) is not documented in our docs. This trigger holds the address from before
    the falling edge until the next key, so any of those sample points reads the slot's address, unless the sample is
    taken after the fabric is reset (latches back to INIT 0 = slot A). Unit observable that settles it: with distinct
    images in slot A and slot B (D11 order), console `RELOAD B` -> loaded, and register 0x06 (build) reads the slot B
    image's value (slot A's value = dynamic_addr not used / sampled after the fabric reset; `no trigger` = rebootn).
    """

    def __init__(self, slots=None):
        self.slots = dict(regmap_v3.RELOAD_SLOTS if slots is None else slots)
        self.write = Signal(name="mb_dec")       # a write to 0xBE or a PAD_WRITES row is on the bus (address & !NE0 & !NWE, clk_io)
        self.own = Signal(init=1, name="mb_sel")  # the address is 0xBE (the write is the trigger's)
        self.d_in = Signal(16, name="mb_d")      # bus data, MCU bit order
        self.rebootn = Signal(init=1, name="mb_rebootn")
        self.address = Signal(8, name="mb_address")

    def elaborate(self, platform):
        m = Module()
        hit = lambda keys: Cat(*[self.d_in == key for key in keys]).any() if keys else Const(0, 1)
        bits = []
        for k in range(8):
            ones = [key for key, a in self.slots.values() if a >> k & 1]
            zeros = [key for key, a in self.slots.values() if not a >> k & 1]
            if not ones:
                bits.append(Const(0, 1))
                continue
            q = Signal(name="mb_addr%d" % k)
            m.submodules["mb_addr%d" % k] = Instance("eg4_latch", p_INIT=0, i_en=self.write,
                                                     i_d=Mux(self.own, hit(ones) | (q & ~hit(zeros)), q), o_q=q)
            bits.append(q)
        m.d.comb += self.address.eq(Cat(*bits))
        pulse = []
        for s, (key, a) in sorted(self.slots.items()):
            q = Signal(name="mb_key_%s" % s.lower())
            m.submodules["mb_key_%s" % s.lower()] = Instance("eg4_latch", p_INIT=0, i_en=self.write,
                                                             i_d=Mux(self.own, self.d_in == key, q), o_q=q)
            pulse.append(q & (self.address == a))
        m.d.comb += self.rebootn.eq(~Cat(*pulse).any())
        m.submodules.mboot = Instance("EG_LOGIC_MBOOT", p_ADDR_SOURCE_SEL="DYNAMIC", p_STATIC_ADDR=Const(0, 8),
                                      i_rebootn=self.rebootn, i_dynamic_addr=self.address)
        return m


class SleepLatch(Elaboratable):
    """The 0xB9 sleep row (regmap_v3 row "sleep", caps sleep; review 2026-12-20-ni10-fable D2): one eg4_latch per field
    bit (regmap_v3.FIELDS: sleep_adc bit 0, sleep_dac bit 1), power-up 0 (awake). Clock-free like MultibootTrigger and on
    its enable net (`write`, one bus-strobed latch enable net, P14m3): transparent while a write is on the bus AND the
    address is 0xB9 (`own`), else the latch's own output is its data term (holds through 0xBE writes). So a write of 0
    clears the bits with every FPGA clock stopped; the pad layer synchronises each bit into the clock of the pads it
    gates (adcpad / dacpad, both PLL outputs that the latch never stops).
    Bit 2 (core clock stop) is not built: the fork encodes the EG_PHY_CSB ce bits (toolchain/nextpnr_eg4/eg4_bitgen.py
    EG_PHY_CSB branch, eg4_chipdb.py _bank_clocks) but propagates no clock through the CSB cell
    (toolchain/nextpnr_eg4/sleepdeep/hds_clocks_sleep_dac.sdc header) and toolchain/sim/eg4_prims.v has no EG_PHY_CSB
    model, so neither STA nor the chip tb could judge a gated core clock."""

    def __init__(self):
        self.write = Signal()                    # the shared bus-latch enable (MultibootTrigger.write)
        self.own = Signal(name="sleep_sel")      # the address is 0xB9
        self.d_in = Signal(16)                   # bus data, MCU bit order
        self.adc = Signal(name="sleep_adc")      # field sleep_adc: ADC clock pads low
        self.dac = Signal(name="sleep_dac")      # field sleep_dac: DAC clock pad low

    def elaborate(self, platform):
        m = Module()
        for f, q in (("sleep_adc", self.adc), ("sleep_dac", self.dac)):
            m.submodules["%s_l" % f] = Instance("eg4_latch", p_INIT=0, i_en=self.write,
                                                i_d=Mux(self.own, self.d_in[SLEEP_FIELDS[f]], q), o_q=q)
        return m


# unit test bank entries 1..8 (unittest.py): the domain of each global clock, in GCLKS order
UT_CLOCKS = ("fe", "ps", "ut_adc125", "ut_lcd_out", "lcd", "ut_pll0_fb", "core", "dac")
PAD_OF_BIT = list(range(16))
PAD_OF_BIT[13], PAD_OF_BIT[14] = 14, 13  # MCU data bit 13 is on pad exmc_d14 and bit 14 on exmc_d13 (docs/09)

# the unit-test hardware (docs/44: TDC rows 0xB0..0xB8 + capture arms, pull probe rows 0xD0..0xD9) is built only in
# on-device test images (spec.reduced, which also selects the reduced core of top.py); the bank page 1 0x91..0x9F in
# test-flag and unit images (caps page1); the strobe-path 0x49 answer and the 0xBE image ID in every image (Q-D6)

PS_GAP = 8                              # psclk clocks per phase step (H-s7-top-ps; the PLL simulation model takes >= 3)
TOGGLE_HALF_DEFAULT = 1024                # fe_toggle_half 0 -> half period 1024 DAC clocks (period 2048)
TOGGLE_PIN = "out38"                     # the only toggled pin (single-mode ADC input select from ch_enable, board.adc_mux bit 0)

PLL3_PARAMS = dict(        # FIN 10 MHz; C0 10 MHz feedback, C1 / C3 125 MHz, C2 / C4 6.4935 MHz (C2 phase-shifted)
    CLKC0_CPHASE=49, CLKC0_DIV=50, CLKC0_ENABLE="ENABLE", CLKC0_FPHASE=0,
    CLKC1_CPHASE=3, CLKC1_DIV=4, CLKC1_ENABLE="ENABLE", CLKC1_FPHASE=0,
    CLKC2_CPHASE=18, CLKC2_DIV=77, CLKC2_ENABLE="ENABLE", CLKC2_FPHASE=2,
    CLKC3_CPHASE=3, CLKC3_DIV=4, CLKC3_ENABLE="ENABLE", CLKC3_FPHASE=0,
    CLKC4_CPHASE=76, CLKC4_DIV=77, CLKC4_ENABLE="ENABLE", CLKC4_FPHASE=0,
    FBCLK_DIV=1, FEEDBK_PATH="CLKC0_EXT", FIN="10.000", FREQ_LOCK_ACCURACY=2, GMC_GAIN=0, GMC_TEST=14,
    ICP_CURRENT=9, KVCO=2, LPF_CAPACITOR=2, LPF_RESISTOR=8, PLLRST_ENA="ENABLE", REFCLK_DIV=1,
    SYNC_ENABLE="DISABLE", STDBY_ENABLE="DISABLE")

PLL0_PARAMS = dict(        # FIN 125 MHz; C0 feedback, C1 capture, C2 DAC (all 125 MHz), dynamic phase shift on
    CLKC0_CPHASE=7, CLKC0_DIV=8, CLKC0_ENABLE="ENABLE", CLKC0_FPHASE=0,
    CLKC1_CPHASE=7, CLKC1_DIV=8, CLKC1_ENABLE="ENABLE", CLKC1_FPHASE=0,
    CLKC2_CPHASE=7, CLKC2_DIV=8, CLKC2_ENABLE="ENABLE", CLKC2_FPHASE=0,
    CLKC3_CPHASE=7, CLKC3_DIV=8, CLKC3_ENABLE="ENABLE", CLKC3_FPHASE=0,
    CLKC4_CPHASE=1, CLKC4_DIV=1, CLKC4_FPHASE=0,
    DPHASE_SOURCE="ENABLE", FBCLK_DIV=1, FEEDBK_PATH="CLKC0_EXT", FIN="125.000", FREQ_LOCK_ACCURACY=2, GMC_GAIN=6,
    GMC_TEST=15, ICP_CURRENT=13, KVCO=4, LPF_CAPACITOR=1, LPF_RESISTOR=2, PLLRST_ENA="ENABLE", REFCLK_DIV=1,
    SYNC_ENABLE="DISABLE", STDBY_ENABLE="DISABLE")

# on-device test images (HDS_REDUCED=1, docs/44 'Rev 7'): no test PLLs (earlier bank revisions had them, their device
# checks are done); the bank's rev 7 arms run on `ps` and on clk_cap125_ps (local domains ut_core / ut_core_n)

# global clock buffers: instance (stock site name) -> (input net, output net)
GCLKS = (
    ("gclk_clk_10m", "clk_10m_pre", "clk_10m"),                       # `fe`, PLL3 feedback
    ("gclk_clk_125_pll0ref", "clk_125_pll0ref_pre", "clk_125_pll0ref"),   # PLL0 reference, psclk (`ps`)
    ("gclk_clk_adc125", "clk_adc125_pre", "clk_adc125"),              # ADC clock pads
    ("gclk_clk_lcd_out", "clk_lcd_out_pre", "clk_lcd_out"),           # lcd_pclk pad
    ("gclk_clk_lcd_pix", "clk_lcd_pix_pre", "clk_lcd_pix"),           # `lcd`
    ("gclk_pll0_fb", "pll0_fb_pre", "pll0_fb"),                       # PLL0 feedback
    ("gclk_clk_cap125_ps", "clk_cap125_ps_pre", "clk_cap125_ps"),     # `core` (capture)
    ("gclk_clk_dac125_ps", "clk_dac125_ps_pre", "clk_dac125_ps"),     # `dac`
)
DOMAIN_CLOCK = {"core": "clk_cap125_ps", "dac": "clk_dac125_ps", "lcd": "clk_lcd_pix", "fe": "clk_10m"}
REG_ETS_DAC_PHASE = regmap_v3.ADDR["ets_dac_phase"]          # first BW-2 row (caps bw2)


class ClkIO(Elaboratable):
    def __init__(self, pins, spec):
        if not isinstance(spec, ImageSpec):
            raise TypeError("ClkIO(pins, spec): an ImageSpec (built by emit.py), not %r" % (spec,))
        self.pins = pins            # chip pin name -> Signal (in / out) or IOPort (EXMC data bus)
        self.spec = spec            # the image (top.ImageSpec): caps, build word, unit (reduced) image or not

    def elaborate(self, platform):
        m = Module()
        p = self.pins
        net = {}

        def n(name, width=1):
            if name not in net:
                net[name] = Signal(width, name=name)
            return net[name]

        # ---- clock input, PLLs, global buffers
        # PLL3 reference = the 10 MHz pad itself, pad-direct (y71 PIO2PLL route class; locks on the device). The stock
        # pll3 takes REFCLK_11 from GCLK1; the pad-direct REFCLK_10 route is silicon-validated only for pad T7 into
        # X40Y71 (an earlier test image, docs/44 rev 6, added gclk_clk_in on the same pad with fabric loads = TD's
        # REFCLK_10 class).
        # every unused PLL control input (DRP daddr/di/dclk/dcs/dwe, stdby, ps*) const 0, as in the stock pll3/pll0;
        # left open, the PLL never locked on the device (the OPEN-1 rule above: an open primitive input reads 1);
        # fpga/verify/chip/pll_post.py fails an open control pin
        ctl0 = lambda **used: {**dict(i_daddr=Const(0, 6), i_dclk=0, i_dcs=0, i_di=Const(0, 8), i_dwe=0, i_stdby=0,
                                      i_psclk=0, i_psclksel=Const(0, 3), i_psdown=0, i_psstep=0), **used}
        m.d.comb += n("clk_in_pad").eq(p["clk_in"])
        m.submodules.pll3 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in PLL3_PARAMS.items()},
            o_clkc=Cat(n("clk_10m_pre"), n("clk_adc125_pre"), n("clk_lcd_out_pre"), n("clk_125_pll0ref_pre"),
                       n("clk_lcd_pix_pre")),
            o_extlock=n("pll3_lock"),
            **ctl0(i_fbclk=n("clk_10m"), i_refclk=n("clk_in_pad"), i_reset=0))
        m.submodules.pll0 = Instance(
            "EG_PHY_PLL", **{"p_" + k: v for k, v in PLL0_PARAMS.items()},
            o_clkc=Cat(n("pll0_fb_pre"), n("clk_cap125_ps_pre"), n("clk_dac125_ps_pre"), n("pll0_c3_unused"),
                       n("pll0_c4_unused")),
            o_extlock=n("pll0_lock"), o_psdone=n("pll0_psdone"),
            **ctl0(i_fbclk=n("pll0_fb"), i_psclk=n("clk_125_pll0ref"), i_psclksel=n("pll0_psclksel", 3),
                   i_psdown=n("pll0_psdown"), i_psstep=n("pll0_psstep"), i_refclk=n("clk_125_pll0ref"), i_reset=0))
        for inst, clki, clko in GCLKS:
            m.submodules[inst] = Instance("EG_PHY_GCLK", i_clki=n(clki), o_clko=n(clko))

        # ---- the core and its clocks (power-up values only: domain resets tied 0)
        m.submodules.u_core = core = Top(self.spec)   # reduced core in on-device test images (top.py)
        unit = self.spec.reduced
        # BW-2 research logic (DAC phase stepper, out38 toggler) only where its rows 0xA6-0xA8 exist (caps bw2); page 1
        # clock domains only with the bank's page 1 (caps page1)
        bw2 = regmap_v3.has_row(REG_ETS_DAC_PHASE, core.caps)
        page1 = regmap_v3.has_row(REG_UT_FIRST, core.caps)
        for d in DOMAINS:
            m.d.comb += [core.clk[d].eq(n(DOMAIN_CLOCK[d])), ResetSignal(d).eq(0)]
        local = (("ps", "clk_125_pll0ref"), ("lcdpad", "clk_lcd_pix"), ("dacpad", "clk_dac125_ps"), ("adcpad", "clk_adc125"))
        page1_local = (("ut_adc125", "clk_adc125"), ("ut_lcd_out", "clk_lcd_out"), ("ut_pll0_fb", "pll0_fb"))   # page 1 counters
        ut_local = (("ut_core", "clk_cap125_ps"),)               # test-bank TDC captures (docs/44 rev 7)
        for name, clk in local + (page1_local if page1 else ()) + (ut_local if unit else ()):
            m.domains += ClockDomain(name, local=True, reset_less=True)
            m.d.comb += ClockSignal(name).eq(n(clk))
        if unit:                                   # falling-edge capture arm (slice CLKMUX INV, toolchain/nextpnr_eg4/cells_map.v)
            m.domains += ClockDomain("ut_core_n", clk_edge="neg", local=True, reset_less=True)
            m.d.comb += ClockSignal("ut_core_n").eq(n("clk_cap125_ps"))

        # ---- ADC data pads: IDDR on the capture clock (PIPED: q0 = rising-edge sample + one more rising-edge stage, H-p16s2-iddr; q1 unused)
        adc_q = {}
        for bit, inst in ADC_IDDR.items():
            adc_q[bit] = n("adc_d%d_q0" % bit)
            m.submodules[inst] = Instance(
                "EG_LOGIC_IDDR", p_ASYNCRST="ENABLE", p_PIPEMODE="PIPED",
                o_q1=n("adc_d%d_q1_unused" % bit), o_q0=adc_q[bit], i_clk=n("clk_cap125_ps"),
                i_d=p["adc_d%d" % bit], i_rst=0)
        m.d.comb += [core.adc.a.eq(Cat(adc_q[b] for b in ADC_A)), core.adc.b.eq(Cat(adc_q[b] for b in ADC_B))]

        # ---- clock-forwarding pads (ODDR d0 0 / d1 1 = the stock values) and the DAC data pads
        def oddr(inst, pin, clk, d1, d0):
            m.submodules[inst] = Instance("EG_LOGIC_ODDR", p_ASYNCRST="ENABLE", o_q=n(pin + "_ddr"), i_clk=clk,
                                          i_d1=d1, i_d0=d0, i_rst=0)
            m.d.comb += p[pin].eq(n(pin + "_ddr"))

        # sleep (0xB9, SleepLatch, caps sleep): each latch bit 2-FF synchronised into the clock of the pads it holds
        # low (adcpad / dacpad never stop); [1] = 1 -> both ODDR data inputs 0 = the pad low from the next edge
        sleep_present = regmap_v3.has_row(REG_SLEEP, core.caps)
        adc_awake = Signal(2, name="adc_sleep_s")        # sleep_adc synchronised into the ADC pad clock
        dac_awake = Signal(2, name="dac_sleep_s")        # sleep_dac synchronised into the DAC pad clock
        if sleep_present:
            m.submodules.u_sleep = slp = SleepLatch()
            m.d.adcpad += adc_awake.eq(Cat(slp.adc, adc_awake[0]))
            m.d.dacpad += dac_awake.eq(Cat(slp.dac, dac_awake[0]))
        adc_on = ~adc_awake[1]
        adc_clk0_inv = Signal(2, name="adc_clk0_inv")    # board.adc_clk0_inv synchronised into the ADC pad clock
        m.d.adcpad += adc_clk0_inv.eq(Cat(core.board.adc_clk0_inv, adc_clk0_inv[0]))
        oddr("pad_iol4_r_x40y35_3", "adc_clk0", n("clk_adc125"), ~adc_clk0_inv[1] & adc_on, adc_clk0_inv[1] & adc_on)
        oddr("pad_iol4_r_x40y35_1", "adc_clk1", n("clk_adc125"), adc_on, 0)
        dac_clk_on = Signal(2, name="dac_clk_on")        # gen_on bit 0 synchronised into the DAC pad clock
        m.d.dacpad += dac_clk_on.eq(Cat(core.gen_on, dac_clk_on[0]))
        oddr("pad_iol4_b_x17y0_2", "dac_clk", n("clk_dac125_ps"), dac_clk_on[1] & ~dac_awake[1], 0)
        for bit in range(14):                            # the same word on both edges
            oddr("dacq_d%d" % bit, "dac_d%d" % bit, n("clk_dac125_ps"), core.dac[bit], core.dac[bit])
        m.d.comb += p["lcd_pclk"].eq(n("clk_lcd_out"))

        # ---- PLL0 phase stepper (cap_phase absolute phase value, cmd_cap_phase apply; H-s7-top-ps).
        # The firmware writes an ABSOLUTE value (cap_phase[8] = direction, [7:0] = count) and re-applies
        # it with bare cmd_cap_phase writes; stock resets PLL0 on its apply write and steps from the power-up phase. OWN: no PLL0
        # reset (it would stop the core clock that takes the write), the stepper walks from its position to the target
        ps_req = Signal(name="ps_req")                   # core: toggles per cmd_cap_phase write
        ps_sync = Signal(3, name="ps_sync")              # ps: 2-FF synchroniser + previous value
        ps_target = Signal(signed(9), name="ps_target")  # absolute target, steps from the power-up phase (-255..+255)
        ps_pos = Signal(signed(9), name="ps_pos")        # net steps issued since configuration (power-up phase = 0)
        ps_away = Signal(name="ps_away")                 # registered ps_pos != ps_target (9-bit compares)
        ps_up = Signal(name="ps_up")                     # registered ps_pos < ps_target
        ps_gap = Signal(range(PS_GAP), name="ps_gap")
        # DAC clock phase stepper (research feature for equivalent-time sampling): a second absolute target for
        # C2 = clk_dac125_ps, OWN register ets_dac_phase (interface v3 0xA6; format of cap_phase: bit 8 = direction,
        # [7:0] = count; the write itself applies it, an equal
        # value = no change). One step engine, one position counter per output (ps_pos = C1 capture, dac_ps_pos = C2 DAC):
        # a step moves only its own output's count, so ets_dac_phase = 0 restores the DAC phase exactly and no DAC step
        # moves the capture phase. psclksel = 1 (C1) unless a DAC step is due: ets_dac_phase never written = today's
        # stepper (psclksel constant 1, same step cadence). Capture first: a FW cap_phase walk waits at most one step.
        # HYPOTHESIS H-bw-ets-c2: psclksel 2 moves C2 by one VCO eighth (125 ps), as the eg_dphase_sel model
        # (toolchain/sim/eg4_prims.v); a per-step sine phase fit on the device decides. psclksel changes only at ps_gap == PS_SEL_AT: >= 2 ps clocks before the
        # next psstep (gap 7, 0) and >= 5 after the last one (the PLL takes psclksel 3 ps clocks after psstep rises, model
        # phr[1] & ~phr[2]); ps_gap runs on to its wrap after the last step, so psclksel returns to 1 at rest.
        PS_SEL_AT = PS_GAP - 2
        dac_ps_prev = Signal(9, name="dac_ps_prev")      # core: ets_dac_phase[8:0] one clock ago
        dac_ps_changed = Signal(name="dac_ps_changed")   # core: registered ets_dac_phase[8:0] != previous (9-bit compare)
        dac_ps_req = Signal(name="dac_ps_req")           # core: toggles per ets_dac_phase change
        dac_ps_sync = Signal(3, name="dac_ps_sync")      # ps: 2-FF synchroniser + previous value
        dac_ps_target = Signal(signed(9), name="dac_ps_target")   # absolute DAC target, steps from the power-up phase
        dac_ps_pos = Signal(signed(9), name="dac_ps_pos")         # net DAC steps issued since configuration
        dac_ps_away = Signal(name="dac_ps_away")         # registered dac_ps_pos != dac_ps_target
        dac_ps_up = Signal(name="dac_ps_up")             # registered dac_ps_pos < dac_ps_target
        ps_sel_dac = Signal(name="ps_sel_dac")           # ps: 1 = psclksel 2 (C2 DAC), 0 = psclksel 1 (C1 capture)
        # Without caps bw2 (product image) the DAC side is not built: dac_ps_req / dac_ps_sync / dac_ps_away /
        # ps_sel_dac keep their power-up 0, so psclksel is constant 1 and only cap_phase steps (the capture stepper alone).
        m.d.comb += n("pll0_psclksel", 3).eq(Mux(ps_sel_dac, 2, 1))
        dv = core.top_settings.ets_dac_phase             # 9 bit, static since its write (v3 register 0xA6)
        if bw2:
            m.d.core += [dac_ps_prev.eq(dv[0:9]), dac_ps_changed.eq(dv[0:9] != dac_ps_prev)]
            with m.If(dac_ps_changed):
                m.d.core += dac_ps_req.eq(~dac_ps_req)
            m.d.ps += [dac_ps_sync.eq(Cat(dac_ps_req, dac_ps_sync[:2])),
                       dac_ps_away.eq(dac_ps_pos != dac_ps_target), dac_ps_up.eq(dac_ps_pos < dac_ps_target)]
        with m.If(core.cmd.cmd_cap_phase):
            m.d.core += ps_req.eq(~ps_req)
        m.d.ps += ps_sync.eq(Cat(ps_req, ps_sync[:2]))
        m.d.ps += [n("pll0_psstep").eq(0), ps_away.eq(ps_pos != ps_target), ps_up.eq(ps_pos < ps_target)]
        sv = core.top_settings.cap_phase                 # 9 bit, static since its write (v3 register 0xE0)
        cap_load = ps_sync[1] != ps_sync[2]              # a new cmd_cap_phase replaces the target, also mid-run
        dac_load = dac_ps_sync[1] != dac_ps_sync[2]      # a new ets_dac_phase value replaces the DAC target, also mid-run
        with m.If(cap_load):
            m.d.ps += ps_target.eq(Mux(sv[8], -sv[0:8], sv[0:8]))
        if bw2:
            with m.If(dac_load):
                m.d.ps += dac_ps_target.eq(Mux(dv[8], -dv[0:8], dv[0:8]))
        with m.If(cap_load | dac_load):
            # load point: the away / up flags follow 2 clocks later; ps_gap 1 -> first step >= PS_GAP - 1 clocks later
            m.d.ps += ps_gap.eq(1)
        with m.Elif(ps_away | dac_ps_away | (ps_gap != 0)):
            m.d.ps += ps_gap.eq(Mux(ps_gap == PS_GAP - 1, 0, ps_gap + 1))
            if bw2:
                with m.If(ps_gap == PS_SEL_AT):          # output of the next step (flags settled since the last one)
                    m.d.ps += ps_sel_dac.eq(~ps_away & dac_ps_away)
            with m.If((ps_gap == 0) & ~ps_sel_dac & ps_away):     # >= PS_GAP clocks after the last step
                m.d.ps += [n("pll0_psstep").eq(1), n("pll0_psdown").eq(~ps_up),
                           ps_pos.eq(Mux(ps_up, ps_pos + 1, ps_pos - 1))]
            if bw2:
                with m.If((ps_gap == 0) & ps_sel_dac & dac_ps_away):
                    m.d.ps += [n("pll0_psstep").eq(1), n("pll0_psdown").eq(~dac_ps_up),
                               dac_ps_pos.eq(Mux(dac_ps_up, dac_ps_pos + 1, dac_ps_pos - 1))]

        # ---- out38 toggler (research feature): coherent toggler on ONE pin, out38 = the single-mode ADC input select
        # (ch_enable; ADC core B samples CH2 at 0, CH1 at 1, seen on the device; CH1 only -> out38 1).
        # No gain-select or relay pin. Solid-state switch = HYPOTHESIS H-bw-out38-ss (no doc names it a relay; unproven;
        # a clean-edge check on the device decides). dacpad domain (= clk_dac125_ps): moves with the DAC phase stepper.
        # OWN toggle_ctl (0xA7): bit 0 run, [15:4] burst = periods (0 = continuous while run); toggle_half (0xA8): half
        # period in DAC clocks [11:0] (0 = 1024 = period 2048 = 8.2 us half period). OFF by default: out38 = the fectl value
        # exactly (flip 0); a write of either register (re)starts from its first, inverted half; run 0 stops at once.
        # (caps bw2 only; without it out38 = the fectl value)
        if bw2:
            tg_ctl, tg_half = core.top_settings.toggle_ctl, core.top_settings.toggle_half   # 16 / 12 bit
            tg_prev = Signal(28, name="tg_prev")             # core: both registers one clock ago
            tg_changed = Signal(2, name="tg_changed")        # core: registered per-register change (16 / 12-bit compares)
            tg_req = Signal(name="tg_req")                   # core: toggles per change
            m.d.core += [tg_prev.eq(Cat(tg_ctl, tg_half)),
                         tg_changed.eq(Cat(tg_ctl != tg_prev[0:16], tg_half != tg_prev[16:28]))]
            with m.If(tg_changed.any()):
                m.d.core += tg_req.eq(~tg_req)
            tg_sync = Signal(3, name="tg_sync")              # dacpad: 2-FF synchroniser + previous value
            tg_run = Signal(name="tg_run")                   # dacpad: toggling
            tg_inv = Signal(name="tg_inv")                   # dacpad: current half inverted
            tg_endless = Signal(name="tg_endless")           # dacpad: burst 0 = continuous while run
            tg_half_q = Signal(12, name="tg_half_q")         # dacpad: half period - 1 (latched at the load)
            tg_cnt = Signal(12, name="tg_cnt")               # dacpad: clocks left in this half - 1
            tg_left = Signal(12, name="tg_left")             # dacpad: periods left after this one
            tg_flip = Signal(name="tg_flip")                 # dacpad: out38 = fectl value ^ tg_flip
            m.d.dacpad += tg_sync.eq(Cat(tg_req, tg_sync[:2]))
            half_m1 = carry(m, "tg_half_m1", tg_half - 1, 13)          # borrow = 0 -> default half 1024 (load path, static value)
            burst_m1 = carry(m, "tg_burst_m1", tg_ctl[4:16] - 1, 13)   # borrow = burst 0 -> continuous
            cnt_dec = carry(m, "tg_cnt_dec", tg_cnt - 1, 13)           # borrow = this half over
            left_dec = carry(m, "tg_left_dec", tg_left - 1, 13)        # borrow = last period over
            with m.If(tg_sync[1] != tg_sync[2]):             # load point: values static since the write (>= 2 dac clocks)
                m.d.dacpad += [tg_run.eq(tg_ctl[0]), tg_inv.eq(1), tg_endless.eq(burst_m1[12]), tg_left.eq(burst_m1[0:12]),
                               tg_half_q.eq(Mux(half_m1[12], TOGGLE_HALF_DEFAULT - 1, half_m1[0:12])),
                               tg_cnt.eq(Mux(half_m1[12], TOGGLE_HALF_DEFAULT - 1, half_m1[0:12]))]
            with m.Elif(tg_run):
                with m.If(cnt_dec[12]):
                    m.d.dacpad += tg_cnt.eq(tg_half_q)
                    with m.If(tg_inv):                       # inverted half over -> normal half
                        m.d.dacpad += tg_inv.eq(0)
                    with m.Elif(~tg_endless & left_dec[12]):  # normal half of the last period over -> stop
                        m.d.dacpad += tg_run.eq(0)
                    with m.Else():                           # next period
                        m.d.dacpad += tg_inv.eq(1)
                        with m.If(~tg_endless):
                            m.d.dacpad += tg_left.eq(left_dec[0:12])
                with m.Else():
                    m.d.dacpad += tg_cnt.eq(cnt_dec[0:12])
            m.d.dacpad += tg_flip.eq(tg_run & tg_inv)

        # ---- LCD pins: RGB565 + syncs from the compositor, lcd_18 = LCD on flag: a down counter preset at power-up, pin =
        #      registered 'counter at zero' (as the stock disp_lcd_ctl_h lcd_on / disp_lcd_rb_h, stock simulation
        #      ../docs/14); no re-preset (the stock run strobe has no firmware user, docs/46 §5)
        for k, pin in enumerate(LCD_RGB):
            m.d.comb += p["lcd_%d" % pin].eq(core.lcd.rgb[k])
        m.d.comb += [p["lcd_%d" % LCD_HSYNC].eq(core.lcd.hsync), p["lcd_%d" % LCD_VSYNC].eq(core.lcd.vsync),
                     p["lcd_%d" % LCD_DE].eq(core.lcd.de)]
        lcd_on_left = Signal(range(LCD_ON_DELAY + 1), name="lcd_on_left", init=LCD_ON_DELAY)
        lcd_on = Signal(name="lcd_on", init=0)
        with m.If(lcd_on_left != 0):
            m.d.lcdpad += lcd_on_left.eq(lcd_on_left - 1)
        m.d.lcdpad += lcd_on.eq(lcd_on_left == 0)
        m.d.comb += p["lcd_%d" % LCD_F8].eq(lcd_on)

        # ---- board pins
        for (port, field), pins in BOARD_PINS.items():
            value = getattr(getattr(core, port), field)
            for k, pin in enumerate(pins):
                # out38 toggler (caps bw2; flip 0 = off)
                m.d.comb += p[pin].eq(value[k] ^ tg_flip if pin == TOGGLE_PIN and bw2 else value[k])

        # ---- EXMC: control/address pads straight to the facade (it synchronises); data pads with the 13/14 swap; a read
        # of 0xBE drives the image ID, otherwise the facade drives the bus while its output enable is set
        x = core.exmc
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        d_in = Cat(d_in_bit)
        id_rd = Signal(name="id_rd")
        m.d.comb += [x.ncs.eq(p["exmc_ne0"]), x.nwe.eq(p["exmc_nwe"]), x.noe.eq(p["exmc_noe"]), x.addr.eq(addr),
                     x.d_in.eq(d_in), id_rd.eq((addr == REG_ID) & ~p["exmc_ne0"] & ~p["exmc_noe"])]
        # unit test bank (unittest.py, rows = regmap_v3.TEST_ROWS of the image caps): 0x91..0x9F (caps page1; + 0xB0..0xB8
        # / 0xD0..0xD9 in unit images) and fpga_ready 0x49 (const 1; the facade has no term for it) are answered here too, so a dead core clock does
        # not fail the MCU's 0x49 check and the bank still reads out
        m.submodules.u_unittest = ut = UnitTestBank(UT_CLOCKS, core.caps)
        m.d.comb += ut.core_count.eq(core.timebase)    # the bank's `core` clock row reads the core's timebase (top.py)
        ready_rd = Signal(name="ready_rd")
        m.d.comb += [ut.addr.eq(addr), ut.ncs.eq(p["exmc_ne0"]), ut.noe.eq(p["exmc_noe"]),
                     ut.pll_lock.eq(Cat(n("pll3_lock"), n("pll0_lock"))), ut.psdone.eq(n("pll0_psdone")),
                     ut.psstep.eq(n("pll0_psstep")), ready_rd.eq((addr == REG_READY) & ~p["exmc_ne0"] & ~p["exmc_noe"])]
        if unit:
            m.d.comb += ut.probe.eq(Cat(*[p[probe_port(b)] for b, _ in PROBE_BALLS]))   # pull probe (inputs only, probe.py)
        d_out = Mux(id_rd, IMAGE_ID, Mux(ready_rd, READY_VALUE, Mux(ut.rd, ut.d_out, x.d_out)))
        for bit in range(16):
            pad = PAD_OF_BIT[bit]
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(
                p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=id_rd | ready_rd | ut.rd | x.d_oe)

        # ---- multiboot (MultibootTrigger): a slot key written to 0xBE starts the rebootn low pulse, the next 0xBE
        # write releases it; the key picks the reload address (regmap_v3.RELOAD_SLOTS), the release write does not (the address latches hold)
        # one bus-strobed latch enable net (mb_dec) for the trigger and the sleep latches (P14m3): a write to 0xBE, or
        # to 0xB9 in an image with caps sleep; each latch group holds unless the address is its own
        m.submodules.u_mboot = mb = MultibootTrigger()
        own_sleep = (addr == REG_SLEEP) if sleep_present else Const(0, 1)
        m.d.comb += [mb.own.eq(addr == REG_ID), mb.d_in.eq(d_in),
                     mb.write.eq(((addr == REG_ID) | own_sleep) & ~p["exmc_ne0"] & ~p["exmc_nwe"])]
        if sleep_present:
            m.d.comb += [slp.own.eq(own_sleep), slp.write.eq(mb.write), slp.d_in.eq(d_in)]
        return m
