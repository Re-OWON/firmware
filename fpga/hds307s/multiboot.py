# Registers written by the external bus itself: the reload trigger (register 0xBE, docs/18) and the sleep bits (register
# 0xB9). They are flip-flops clocked by the rising edge of the write strobe NWE (domain `nwe`, made in pads.py from the
# pad exmc_nwe), so they work with every PLL stopped. Used by pads.py.
# Timing at the pads (mcu/fw/src/fpga_bus.rs): address, NE0 and data are stable before the rising edge of NWE and stay
# for one bus clock (8.3 ns) after it. The clock constraint of the strobe is in clock_table.py (BUS_CLOCKS).
from amaranth.hdl import Const, Elaboratable, Instance, Module, Signal

from . import regmap_v3

REG_RELOAD = next(a for a, (name, _, _) in regmap_v3.STROBE_PATH.items() if name == "image_id")
REG_SLEEP = regmap_v3.ADDR["sleep"]                  # written here, not in the facade (regmap_v3.PAD_WRITES; caps sleep)
SLEEP_FIELDS = {f: lsb for f, lsb, _ in regmap_v3.FIELDS[REG_SLEEP]}
assert set(regmap_v3.PAD_WRITES) == {REG_SLEEP} and set(SLEEP_FIELDS) == {"sleep_adc", "sleep_dac"}


class MultibootTrigger(Elaboratable):
    """The reload trigger: a key written to 0xBE starts the low pulse on rebootn, the next write of any other value (the
    firmware writes 0) ends it. The key selects the flash address of the image (regmap_v3.RELOAD_SLOTS: slot -> (key,
    address)); power-up state: rebootn high, slot A.

    The data bus is sampled once per write, at its end, so a transient during a write has no effect.
    - key_a / key_b: the reload of that slot is requested. A key counts only while no other key is active, so of
      key_a, key_b and slot at most two bits change on one edge: one key bit is set and `slot` takes its value.
    - slot: 0 = A, 1 = B; changes only together with a key, holds through the release and every other write.
    - rebootn = ~(key_a & ~slot | key_b & slot) falls only after both the key and its slot have arrived at the gate, in
      either order: the path passes only from inactive states to the one active state, so it cannot glitch. A release
      changes one input of the gate. Without the rule for key_a / key_b above, key B written while key A is active would
      change three inputs at once, and rebootn could rise and fall again within the edge.
    The slot goes to the multiboot cell directly and to rebootn through the gate, so the cell has the address first.

    HYPOTHESIS (EG_LOGIC_MBOOT DYNAMIC timing): docs/18 Summary (TD manual 7.3.2) says a low pulse on rebootn reloads
    from {address, 16'h0000}; when the configuration controller samples dynamic_addr is not documented there. The
    address is stable from before the falling edge until the next key, so every sample point before the fabric reset
    reads the right slot. Unit check: different images in both slots, console `RELOAD B`, then register 0x06 (build)
    reads the value of the slot B image.
    """

    def __init__(self):
        self.write = Signal(name="mb_write")     # the address is 0xBE and NE0 is low (at the rising edge of NWE)
        self.d_in = Signal(16, name="mb_d")      # bus data, MCU bit order
        self.rebootn = Signal(init=1, name="mb_rebootn")
        self.address = Signal(8, name="mb_address")

    def elaborate(self, platform):
        m = Module()
        (code_a, address_a), (code_b, address_b) = regmap_v3.RELOAD_SLOTS["A"], regmap_v3.RELOAD_SLOTS["B"]
        assert set(regmap_v3.RELOAD_SLOTS) == {"A", "B"} and address_a == 0      # slot A = the power-up value
        key_a, key_b, slot = Signal(name="mb_key_a"), Signal(name="mb_key_b"), Signal(name="mb_slot")
        start_a, start_b = Signal(name="mb_start_a"), Signal(name="mb_start_b")
        m.d.comb += [start_a.eq((self.d_in == code_a) & ~key_b), start_b.eq((self.d_in == code_b) & ~key_a)]
        with m.If(self.write):
            m.d.nwe += [key_a.eq(start_a), key_b.eq(start_b)]
            with m.If(start_a | start_b):
                m.d.nwe += slot.eq(start_b)
        m.d.comb += [self.address.eq(slot.replicate(8) & address_b),
                     self.rebootn.eq(~((key_a & ~slot) | (key_b & slot)))]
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
