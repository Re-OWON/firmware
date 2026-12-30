# Pads of the chip (docs/43): everything between the package pins and the core `Top`, except the
# clock generation (clocks.py): the pad registers (IDDR / ODDR), the LCD-on delay,
# the sleep gates of the converter clocks, the external bus with the bit 13/14 swap, the
# image ID and the ready row, the reload trigger (multiboot.py). Pad instance names are the pad
# site names of the package. The chip reads an unconnected primitive input as 1 (docs/GLOSSARY.md),
# so every one is driven.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, IOBufferInstance, Instance, Module, Mux, Signal
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from boards import BOARD
from common.strobe_rows import IMAGE_ID, REG_ID, REG_LOCK_LOST, REG_READY
from common.cdc import cross_flag
from .iface import AdcIn, Board, Exmc, GenPins, Lcd
from common.multiboot import MultibootTrigger

board_pins = BOARD.board_pins
converter_pads = BOARD.converter_pads
lcd_timing = BOARD.lcd_timing

# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(SleepRow, value) at the use
class SleepRow(data.Struct):
    sleep_adc: 1
    sleep_dac: 1


class Pads(wiring.Component):
    """The signature is the inner side, connected in chip.py. pins = the package side: chip pin
    name -> Signal (input or output) or IOPort (bus data), the ports of the chip itself; an IOPort
    cannot be a member of a signature."""
    def __init__(self, pins):
        self.pins = pins
        super().__init__({
            # core (top.py)
            **self.converter_members(), "exmc": Out(Exmc), "dac": In(14), "lcd": In(Lcd), "board": In(Board), "gen_pins": In(GenPins),
            "dac_clk_on": In(1),                         # core: the DAC clock pad runs (gen.py)
            "sleep": In(SleepRow),                       # register 0xB9
            # clocks and resets (clocks.py); pad registers use domains core, ps and lcd of chip.py
            "clk_lcd_out": In(1),                        # goes straight to the pad lcd_pclk
            "lock": In(2),                               # PLL locks, asynchronous
            "lock_lost": In(1),                          # a lock was lost, sticky
            "ref_ran": In(1),                            # the reference clock has run, sticky
            "core_released": In(1),                      # core: the core is out of its reset
            # test bank (testbank.py); both 0 in an image without it
            "bank_rd": In(1),                            # a read of the bank is on the bus ...
            "bank_d": In(16),                            # ... and its data
        })

    def converter_members(self):
        """the members of the signature for the ADC side; with add_adc and locks_of_ready what a chip
        with another ADC interface replaces (link_pads.py)"""
        return {"adc": Out(AdcIn)}

    def locks_of_ready(self):
        """the PLL locks that fpga_ready waits for"""
        return self.lock

    def oddr(self, m, inst, pin, domain, d1, d0, rst=0):
        """An output pad with a register for both clock edges, the instance `inst` on the pin `pin`.
        ODDR order, stated here once: d0 goes out after the rising edge of its clock, d1 after the
        falling edge, so a clock pad with d1 = 1, d0 = 0 is high in the second half of the clock and
        its rising edge lies half a period after the data pads' edge.
        HYPOTHESIS: this is the order of the silicon; a measurement of a forwarded clock edge
        against its data pad edge on the chip would prove it. The simulation model and the chip
        may differ here (forwarded clocks inverted), which no check here can tell, and the DAC
        sampling point below depends on it.
        rst = 1 holds the pad low, at once and without a clock (link_pads.py)."""
        q = Signal(name=pin + "_ddr")
        m.submodules[inst] = Instance("EG_LOGIC_ODDR", p_ASYNCRST="ENABLE", o_q=q, i_clk=ClockSignal(domain),
                                      i_d1=d1, i_d0=d0, i_rst=rst)
        m.d.comb += self.pins[pin].eq(q)

    def add_adc(self, m):
        """the ADC data and clock pads"""
        p = self.pins
        # ---- ADC data pads: IDDR on the capture clock (PIPED: q0 = rising-edge sample + one more
        #      rising-edge stage; q1 unused)
        adc_q = {}
        for bit, inst in converter_pads.ADC_IDDR.items():
            adc_q[bit] = Signal(name="adc_d%d_q0" % bit)
            m.submodules[inst] = Instance(
                "EG_LOGIC_IDDR", p_ASYNCRST="ENABLE", p_PIPEMODE="PIPED",
                o_q1=Signal(name="adc_d%d_q1_unused" % bit), o_q0=adc_q[bit], i_clk=ClockSignal("core"),
                i_d=p["adc_d%d" % bit], i_rst=0)
        m.d.comb += [self.adc.a.eq(Cat(adc_q[b] for b in converter_pads.ADC_A)), self.adc.b.eq(Cat(adc_q[b] for b in converter_pads.ADC_B))]

        # sleep (settings row 0xB9, power-up 0 = awake): 1 holds the converter clock pads low from
        # the next edge (both ODDR data inputs 0); the clocks inside the chip never stop. The bit of
        # the ADC is synchronised into `ps`, the clock of its pads
        adc_asleep = Signal(name="adc_asleep")
        cross_flag(m, self.sleep.sleep_adc, adc_asleep, "ps", name="adc_sleep_sync")
        adc_on = ~adc_asleep
        adc_clk0_inv = Signal(name="adc_clk0_inv")
        cross_flag(m, self.board.adc_clk0_inv, adc_clk0_inv, "ps", name="adc_clk0_inv_sync")
        self.oddr(m, converter_pads.CLOCK_PADS["adc_clk0"], "adc_clk0", "ps", ~adc_clk0_inv & adc_on, adc_clk0_inv & adc_on)
        self.oddr(m, converter_pads.CLOCK_PADS["adc_clk1"], "adc_clk1", "ps", adc_on, 0)

    def elaborate(self, platform):
        m = Module()
        p = self.pins

        self.add_adc(m)

        # ---- DAC clock and data pads
        # DAC: the data pads change at the rising edge of `core`; by the ODDR order at oddr() the clock
        # pad rises in the middle of the clock, so the DAC takes a word in the middle of the time it
        # stands on the pads. It stays low until the core is released: gen asks for the clock while
        # it is held in reset, when the PLL may not have locked yet
        dac_clk_run = Signal(name="dac_clk_run")         # its own register, near the pad
        m.d.core += dac_clk_run.eq(self.dac_clk_on & self.core_released & ~self.sleep.sleep_dac)
        self.oddr(m, converter_pads.CLOCK_PADS["dac_clk"], "dac_clk", "core", dac_clk_run, 0)
        for bit in range(14):                            # the same word on both edges
            self.oddr(m, "dacq_d%d" % bit, "dac_d%d" % bit, "core", self.dac[bit], self.dac[bit])
        m.d.comb += p["lcd_pclk"].eq(self.clk_lcd_out)

        # ---- LCD pins: RGB565 + syncs from the compositor, lcd_18 = LCD on flag: a down counter
        #      that starts at the release from reset, pin = registered 'counter at zero'; it is
        #      not preset again after that
        for k, pin in enumerate(board_pins.LCD_RGB):
            m.d.comb += p["lcd_%d" % pin].eq(self.lcd.rgb[k])
        m.d.comb += [p["lcd_%d" % board_pins.LCD_HSYNC].eq(self.lcd.hsync), p["lcd_%d" % board_pins.LCD_VSYNC].eq(self.lcd.vsync),
                     p["lcd_%d" % board_pins.LCD_DE].eq(self.lcd.de)]
        lcd_on_left = Signal(range(lcd_timing.LCD_ON_DELAY + 1), name="lcd_on_left", init=lcd_timing.LCD_ON_DELAY)
        lcd_on = Signal(name="lcd_on", init=0)
        with m.If(lcd_on_left != 0):
            m.d.lcd += lcd_on_left.eq(lcd_on_left - 1)
        m.d.lcd += lcd_on.eq(lcd_on_left == 0)
        m.d.comb += p["lcd_%d" % board_pins.LCD_F8].eq(lcd_on)

        # ---- board pins
        for (port, field), pins in board_pins.BOARD_PINS.items():
            value = getattr(getattr(self, port), field)
            if (port, field) in board_pins.INVERTED:
                value = ~value
            for k, pin in enumerate(pins):
                m.d.comb += p[pin].eq(value[k])

        # ---- EXMC: control/address pads straight to the facade (it synchronises); data pads with
        #      the 13/14 swap; a read of 0xBE drives the image ID, otherwise the facade drives the
        #      bus while its output enable is set
        x = self.exmc
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        d_in = Cat(d_in_bit)
        id_rd = Signal(name="id_rd")
        m.d.comb += [x.ncs.eq(p["exmc_ne0"]), x.nwe.eq(p["exmc_nwe"]), x.noe.eq(p["exmc_noe"]), x.addr.eq(addr),
                     x.d_in.eq(d_in), id_rd.eq((addr == REG_ID) & ~p["exmc_ne0"] & ~p["exmc_noe"])]
        # fpga_ready 0x49, bit 0 = the PLLs are locked (locks_of_ready) and the core is released: 1 only after a
        # core clock has taken the core out of its reset (the core really runs), and 0 at once when
        # a lock is lost, also when that stops the core clock. Answered here and not in the facade,
        # so a chip whose PLLs never lock reads 0 while 0xBE still answers and still reloads (the
        # test bank, testbank.py, answers its own rows)
        ready = self.core_released & self.locks_of_ready().all()
        ready_rd = Signal(name="ready_rd")
        m.d.comb += ready_rd.eq((addr == REG_READY) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        # 0x4A: answered here for the same reason: bit 0 = a lock was lost, bits 1 to 4 = what
        # fpga_ready is made of. The locks have no synchroniser: in `ref` or `core` it would stand
        # still with its clock and show an earlier level. A lock that changes during a read gives
        # its earlier or later value, as in fpga_ready; the other three bits only ever rise
        clock_state = Cat(self.lock_lost, self.lock, self.core_released, self.ref_ran)
        lost_rd = Signal(name="lock_lost_rd")
        m.d.comb += lost_rd.eq((addr == REG_LOCK_LOST) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        # x.d_oe = every read cycle (ne0 and noe low), whichever part answers
        d_out = Mux(id_rd, IMAGE_ID, Mux(ready_rd | lost_rd, Mux(ready_rd, ready, clock_state),
                                          Mux(self.bank_rd, self.bank_d, x.d_out)))
        for bit in range(16):
            pad = board_pins.PAD_OF_BIT[bit]
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(
                p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=x.d_oe)

        # ---- reload trigger 0xBE, clocked by the write strobe (multiboot.py)
        m.domains += ClockDomain("nwe", reset_less=True)
        m.d.comb += ClockSignal("nwe").eq(p["exmc_nwe"])
        m.submodules.u_mboot = mb = MultibootTrigger()
        m.d.comb += [mb.write.eq((addr == REG_ID) & ~p["exmc_ne0"]), mb.d_in.eq(d_in)]
        return m
