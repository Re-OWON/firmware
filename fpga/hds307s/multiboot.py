# Clock-free latches on the external bus: the reload trigger (register 0xBE, docs/18) and the sleep bits (register 0xB9).
# They work with every FPGA clock stopped. Cell: eg4_latch (eg4_async.v). Used by pads.py.
from amaranth.hdl import Cat, Const, Elaboratable, Instance, Module, Mux, Signal

from . import regmap_v3

REG_SLEEP = regmap_v3.ADDR["sleep"]                  # pad-latched W row (regmap_v3.PAD_WRITES; caps sleep)
SLEEP_FIELDS = {f: lsb for f, lsb, _ in regmap_v3.FIELDS[REG_SLEEP]}
assert set(regmap_v3.PAD_WRITES) == {REG_SLEEP} and set(SLEEP_FIELDS) == {"sleep_adc", "sleep_dac"}


class MultibootTrigger(Elaboratable):
    """The 0xBE reload trigger (docs/18 'Reload'; slots = regmap_v3.RELOAD_SLOTS: name -> (key, address)).

    Clock-free like the single mb_l latch it replaces (docs/43 'multiboot': a clock-free latch): eg4_latch cells, all
    transparent while `write` (a write to 0xBE or to a pad-latched row, regmap_v3.PAD_WRITES, on the bus) holds, all on
    that one enable net, shared with SleepLatch (prjeagle.sta.analyze judges ONE bus-strobed latch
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
        self.write = Signal(name="mb_dec")       # a write to 0xBE or a PAD_WRITES row is on the bus (address & !NE0 & !NWE, pads.py)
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
