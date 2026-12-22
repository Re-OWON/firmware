# Registers written by the external bus itself: the reload trigger (register 0xBE, docs/18) and the sleep bits (register
# 0xB9). They are flip-flops clocked by the rising edge of the write strobe NWE (domain `nwe`, made in pads.py from the
# pad exmc_nwe), so they work with every PLL stopped. Used by pads.py.
# Timing at the pads (mcu/fw/src/fpga_bus.rs): address, NE0 and data are stable before the rising edge of NWE and stay
# for one bus clock (8.3 ns) after it. The clock constraint of the strobe is in clock_table.py (BUS_CLOCKS).
from amaranth.hdl import Const, Elaboratable, Instance, Module, Signal

from . import regmap_v3

REG_SLEEP = regmap_v3.ADDR["sleep"]                  # written here, not in the facade (regmap_v3.PAD_WRITES; caps sleep)
SLEEP_FIELDS = {f: lsb for f, lsb, _ in regmap_v3.FIELDS[REG_SLEEP]}
assert set(regmap_v3.PAD_WRITES) == {REG_SLEEP} and set(SLEEP_FIELDS) == {"sleep_adc", "sleep_dac"}


class MultibootTrigger(Elaboratable):
    """The reload trigger 0xBE. Two flip-flops: `slot` (0 = A, 1 = B; drives the address of the image) and `rebootn`
    (low = reload). Each slot has a key (regmap_v3.RELOAD_SLOTS: slot -> (key, address)); power-up: rebootn high, slot A.
    A write of
    - a key of the other slot selects that slot when rebootn is high, rebootn is high after it; while rebootn is low it
      only ends the reload pulse and the slot stays (the address never moves in the clock edge in which rebootn rises);
    - the key of the selected slot takes rebootn low = the reload starts;
    - any other value (the firmware writes 0) takes rebootn high; the slot stays.
    So the key written twice reloads its slot from either state, and the falling edge of rebootn comes at the earliest one
    whole bus write after the address has changed. Both outputs come straight from flip-flops (no gate that could
    glitch); the data bus is sampled once per write, at its end, so a transient during a write has no effect.

    HYPOTHESIS (EG_LOGIC_MBOOT DYNAMIC timing): docs/18 Summary (TD manual 7.3.2) says a low pulse on rebootn reloads
    from {address, 16'h0000}; when the configuration controller samples dynamic_addr is not documented there. With the
    sequence key, key, 0 the address is stable from one write before the falling edge until after the rising edge, so
    every sample point reads the right slot. Unit check: different images in both slots, console `RELOAD B`, then
    register 0x06 (build) reads the value of the slot B image.
    """

    def __init__(self):
        self.write = Signal(name="mb_write")     # the address is 0xBE and NE0 is low (at the rising edge of NWE)
        self.d_in = Signal(16, name="mb_d")      # bus data, MCU bit order
        self.rebootn = Signal(init=1, name="mb_rebootn")     # flip-flop, low = reload
        self.address = Signal(8, name="mb_address")          # flash address of the selected slot, bits 23:16

    def elaborate(self, platform):
        m = Module()
        (code_a, address_a), (code_b, address_b) = regmap_v3.RELOAD_SLOTS["A"], regmap_v3.RELOAD_SLOTS["B"]
        assert set(regmap_v3.RELOAD_SLOTS) == {"A", "B"} and address_a == 0      # slot A = the power-up value
        slot = Signal(name="mb_slot")
        key = Signal(name="mb_key")                      # the bus data is one of the two keys ...
        key_b = Signal(name="mb_key_b")                  # ... the one of slot B
        m.d.comb += [key_b.eq(self.d_in == code_b), key.eq((self.d_in == code_a) | key_b)]
        with m.If(self.write):
            m.d.nwe += self.rebootn.eq(~(key & (key_b == slot)))
            with m.If(key & self.rebootn):               # the address stays while the reload pulse is low
                m.d.nwe += slot.eq(key_b)
        m.d.comb += self.address.eq(slot.replicate(8) & address_b)
        m.submodules.mboot = Instance("EG_LOGIC_MBOOT", p_ADDR_SOURCE_SEL="DYNAMIC", p_STATIC_ADDR=Const(0, 8),
                                      i_rebootn=self.rebootn, i_dynamic_addr=self.address)
        return m


class SleepBits(Elaboratable):
    """The sleep row 0xB9 (caps sleep), power-up 0 = awake. pads.py synchronises each bit into the clock of the pads it
    holds low. Bit 2 (core clock stop) is not built: neither the timing analysis nor the simulation models the clock
    enable of a global buffer (EG_PHY_CSB)."""

    def __init__(self):
        self.write = Signal(name="sleep_write")  # the address is 0xB9 and NE0 is low
        self.d_in = Signal(16)                   # bus data, MCU bit order
        self.adc = Signal(name="sleep_adc")      # ADC clock pads low
        self.dac = Signal(name="sleep_dac")      # DAC clock pad low

    def elaborate(self, platform):
        m = Module()
        with m.If(self.write):
            m.d.nwe += [self.adc.eq(self.d_in[SLEEP_FIELDS["sleep_adc"]]),
                        self.dac.eq(self.d_in[SLEEP_FIELDS["sleep_dac"]])]
        return m
