# Pads of the chip (docs/43): everything between the package pins and the core `Top`, except the
# clock generation (clocks.py): the pad registers (IDDR / ODDR), the pin order tables, the LCD-on
# delay, the sleep gates of the converter clocks, the external bus with the bit 13/14 swap, the
# image ID and the ready row, the reload trigger (multiboot.py). Pad instance names are the stock
# pad sites. The chip reads an open primitive input as 1 (the OPEN-1 rule, docs/GLOSSARY.md), so
# every one is driven.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, IOBufferInstance, Instance, Module, Mux, Signal
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .cdc import cross_flag
from .iface import AdcIn, Board, Exmc, GenPins, Lcd
from .multiboot import MultibootTrigger
from . import regmap_v3

# ADC data pads (IDDR on the capture clock) by core input bit: CH1 (`adc.a`, fifo_a) = adc_d8..d15,
# CH2 (`adc.b`, fifo_b) = adc_d7 d6 d5 d4 d3 d2 d0 d1 (stock ADC input stage); the instance name is
# the pad site
ADC_IDDR = {
    0: "pad_iol4_r_x40y11_3", 1: "pad_iol4_r_x40y2_1", 2: "pad_iol4_r_x40y17_3", 3: "pad_iol4_r_x40y11_2",
    4: "pad_iol4_r_x40y17_2", 5: "pad_iol4_r_x40y14_3", 6: "pad_iol4_r_x40y20_1", 7: "pad_iol4_r_x40y23_1",
    8: "pad_iol4_r_x40y32_3", 9: "pad_iol4_r_x40y32_2", 10: "pad_iol4_r_x40y44_3", 11: "pad_iol4_r_x40y44_2",
    12: "pad_iol4_r_x40y47_3", 13: "pad_iol4_r_x40y47_2", 14: "pad_iol4_r_x40y53_3", 15: "pad_iol4_r_x40y53_0",
}
ADC_A = (8, 9, 10, 11, 12, 13, 14, 15)
ADC_B = (7, 6, 5, 4, 3, 2, 0, 1)

# LCD: RGB565 one palette bit per pin (stock LCD, ball list -> docs/09 pin names), then the sync
# pins
LCD_RGB = (3, 4, 8, 7, 14,               # B0..B4 = rgb bits 0..4
           15, 17, 16, 0, 19, 2,         # G0..G5 = rgb bits 5..10
           1, 6, 10, 5, 9)               # R0..R4 = rgb bits 11..15
LCD_HSYNC, LCD_VSYNC, LCD_DE, LCD_F8 = 12, 11, 13, 18
# lcd_18 low for this many pixel clocks after power-up (stock RTL interface, docs/09 lcd_18)
LCD_ON_DELAY = 1000

# board pins (docs/09): Board / GenPins field -> pins, bit 0 first
BOARD_PINS = {
    ("board", "coupling"): ("out45", "out31"), ("board", "atten"): ("out40", "out32"),
    ("board", "bw_limit"): ("out43", "out33"),
    ("board", "gain"): ("out42", "out41", "out44", "out37", "out36", "out34"),
    ("board", "aux_sw"): ("out18", "out19"), ("board", "ofs_pwm"): ("out46", "out47"),
    ("board", "backlight"): ("out20",), ("board", "buzzer"): ("out16",),
    ("gen_pins", "band_pwm"): ("out28", "out29"), ("gen_pins", "gen_off"): ("out30",),
    ("board", "adc_mux"): ("out38", "out39"), ("board", "toggle_1k"): ("out35",),
}
# clock, data and latch of the serial front-end bus (docs/40): idle, nothing uses it
HIGH_PINS = ("out0", "out2", "out26")

# EXMC strobe-path rows (regmap_v3.STROBE_PATH, answered here, not by the facade): 0xBE image ID
# read + multiboot write (docs/18), 0x49 fpga_ready, 0x4A pll_lock_lost; values in MCU bit order
_STROBE = {name: (a, value, key) for a, (name, value, key) in regmap_v3.STROBE_PATH.items()}
# interface v3 (docs/46 §1; the stock image reports 0x5307);
REG_ID, IMAGE_ID, MBOOT_KEY = _STROBE["image_id"]
                                                      # bits 13/14 differ, so a missing pad swap
                                                      # shows in the read; key = 0xB007 at the pads
                                                      # (the stock-image key, bit 13/14 swap)
# bit 0 = both PLLs locked and the core released
REG_READY, _, _ = _STROBE["fpga_ready"]
# bit 0 = a lock was lost since the release from reset, 1..4 = clock state
REG_LOCK_LOST, _, _ = _STROBE["pll_lock_lost"]
assert set(_STROBE) == {"image_id", "fpga_ready", "pll_lock_lost"} and MBOOT_KEY == regmap_v3.RELOAD_SLOTS["A"][0]
PAD_OF_BIT = list(range(16))
# MCU data bit 13 is on pad exmc_d14 and bit 14 on exmc_d13 (docs/09)
PAD_OF_BIT[13], PAD_OF_BIT[14] = 14, 13


# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(SleepRow, value) at the use
class SleepRow(data.Struct):
    sleep_adc: 1
    sleep_dac: 1


class Pads(wiring.Component):
    """The signature is the inner side, connected in chip.py. pins = the package side: chip pin name -> Signal (input or
    output) or IOPort (bus data), the ports of the chip itself; an IOPort cannot be a member of a signature."""
    def __init__(self, pins):
        self.pins = pins
        super().__init__({
            # core (top.py)
            "adc": Out(AdcIn), "exmc": Out(Exmc), "dac": In(14), "lcd": In(Lcd), "board": In(Board), "gen_pins": In(GenPins),
            "dac_clk_on": In(1),                         # core: the DAC clock pad runs (gen.py)
            "sleep": In(SleepRow),                       # register 0xB9
            # clocks and resets (clocks.py); the pad registers use the domains core, ps and lcd of
            # chip.py
            "clk_lcd_out": In(1),                        # goes straight to the pad lcd_pclk
            "lock": In(2),                               # PLL locks, asynchronous
            "lock_lost": In(1),                          # a lock was lost, sticky
            "ref_ran": In(1),                            # the reference clock has run, sticky
            "core_released": In(1),                      # core: the core is out of its reset
            # test bank (testbank.py); both 0 in an image without it
            "bank_rd": In(1),                            # a read of the bank is on the bus ...
            "bank_d": In(16),                            # ... and its data
        })

    def elaborate(self, platform):
        m = Module()
        p = self.pins

        # ---- ADC data pads: IDDR on the capture clock (PIPED: q0 = rising-edge sample + one more
        #      rising-edge stage; q1 unused)
        adc_q = {}
        for bit, inst in ADC_IDDR.items():
            adc_q[bit] = Signal(name="adc_d%d_q0" % bit)
            m.submodules[inst] = Instance(
                "EG_LOGIC_IDDR", p_ASYNCRST="ENABLE", p_PIPEMODE="PIPED",
                o_q1=Signal(name="adc_d%d_q1_unused" % bit), o_q0=adc_q[bit], i_clk=ClockSignal("core"),
                i_d=p["adc_d%d" % bit], i_rst=0)
        m.d.comb += [self.adc.a.eq(Cat(adc_q[b] for b in ADC_A)), self.adc.b.eq(Cat(adc_q[b] for b in ADC_B))]

        # ---- clock-forwarding pads and the DAC data pads. ODDR order, stated here once: d0 goes
        #      out after the rising edge of
        # its clock, d1 after the falling edge, so a clock pad with d1 = 1, d0 = 0 is high in the
        # second half of the clock and its rising edge lies half a period after the data pads' edge.
        # d0 0 / d1 1 are the stock values. HYPOTHESIS: this is the order of the silicon; the
        # simulation model and the chip may differ (forwarded clocks inverted), which no check here
        # can tell, and the DAC sampling point below depends on it
        def oddr(inst, pin, domain, d1, d0):
            q = Signal(name=pin + "_ddr")
            m.submodules[inst] = Instance("EG_LOGIC_ODDR", p_ASYNCRST="ENABLE", o_q=q, i_clk=ClockSignal(domain),
                                          i_d1=d1, i_d0=d0, i_rst=0)
            m.d.comb += p[pin].eq(q)

        # sleep (settings row 0xB9, power-up 0 = awake): 1 holds the converter clock pads low from
        # the next edge (both ODDR data inputs 0); the clocks inside the chip never stop. The bit of
        # the ADC is synchronised into `ps`, the clock of its pads
        adc_asleep = Signal(name="adc_asleep")
        cross_flag(m, self.sleep.sleep_adc, adc_asleep, "ps", name="adc_sleep_sync")
        adc_on = ~adc_asleep
        adc_clk0_inv = Signal(name="adc_clk0_inv")
        cross_flag(m, self.board.adc_clk0_inv, adc_clk0_inv, "ps", name="adc_clk0_inv_sync")
        oddr("pad_iol4_r_x40y35_3", "adc_clk0", "ps", ~adc_clk0_inv & adc_on, adc_clk0_inv & adc_on)
        oddr("pad_iol4_r_x40y35_1", "adc_clk1", "ps", adc_on, 0)
        # DAC: the data pads change at the rising edge of `core`; by the ODDR order above the clock
        # pad rises in the middle of the clock, so the DAC takes a word in the middle of the time it
        # stands on the pads. It stays low until the core is released: gen asks for the clock while
        # it is held in reset, when the PLL may not have locked yet
        dac_clk_run = Signal(name="dac_clk_run")         # its own register, near the pad
        m.d.core += dac_clk_run.eq(self.dac_clk_on & self.core_released & ~self.sleep.sleep_dac)
        oddr("pad_iol4_b_x17y0_2", "dac_clk", "core", dac_clk_run, 0)
        for bit in range(14):                            # the same word on both edges
            oddr("dacq_d%d" % bit, "dac_d%d" % bit, "core", self.dac[bit], self.dac[bit])
        m.d.comb += p["lcd_pclk"].eq(self.clk_lcd_out)

        # ---- LCD pins: RGB565 + syncs from the compositor, lcd_18 = LCD on flag: a down counter
        #      that starts at the release from reset, pin = registered 'counter at zero' (as in the
        #      stock simulation); no re-preset (the stock run strobe has no firmware user)
        for k, pin in enumerate(LCD_RGB):
            m.d.comb += p["lcd_%d" % pin].eq(self.lcd.rgb[k])
        m.d.comb += [p["lcd_%d" % LCD_HSYNC].eq(self.lcd.hsync), p["lcd_%d" % LCD_VSYNC].eq(self.lcd.vsync),
                     p["lcd_%d" % LCD_DE].eq(self.lcd.de)]
        lcd_on_left = Signal(range(LCD_ON_DELAY + 1), name="lcd_on_left", init=LCD_ON_DELAY)
        lcd_on = Signal(name="lcd_on", init=0)
        with m.If(lcd_on_left != 0):
            m.d.lcd += lcd_on_left.eq(lcd_on_left - 1)
        m.d.lcd += lcd_on.eq(lcd_on_left == 0)
        m.d.comb += p["lcd_%d" % LCD_F8].eq(lcd_on)

        # ---- board pins
        for (port, field), pins in BOARD_PINS.items():
            value = getattr(getattr(self, port), field)
            for k, pin in enumerate(pins):
                m.d.comb += p[pin].eq(value[k])
        m.d.comb += [p[pin].eq(1) for pin in HIGH_PINS]

        # ---- EXMC: control/address pads straight to the facade (it synchronises); data pads with
        #      the 13/14 swap; a read
        # of 0xBE drives the image ID, otherwise the facade drives the bus while its output enable
        # is set
        x = self.exmc
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        d_in = Cat(d_in_bit)
        id_rd = Signal(name="id_rd")
        m.d.comb += [x.ncs.eq(p["exmc_ne0"]), x.nwe.eq(p["exmc_nwe"]), x.noe.eq(p["exmc_noe"]), x.addr.eq(addr),
                     x.d_in.eq(d_in), id_rd.eq((addr == REG_ID) & ~p["exmc_ne0"] & ~p["exmc_noe"])]
        # fpga_ready 0x49, bit 0 = both PLLs are locked and the core is released: 1 only after a
        # core clock has taken the core out of its reset (the core really runs), and 0 at once when
        # a lock is lost, also when that stops the core clock. Answered here and not in the facade,
        # so a chip whose PLLs never lock reads 0 while 0xBE still answers and still reloads (the
        # test bank, testbank.py, answers its own rows)
        ready = self.core_released & self.lock.all()
        ready_rd = Signal(name="ready_rd")
        m.d.comb += ready_rd.eq((addr == REG_READY) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        # 0x4A: answered here for the same reason: bit 0 = a lock was lost, bits 1 to 4 = what
        # fpga_ready is made of. The locks have no synchroniser: in `ref` or `core` it would stand
        # still with its clock and show an old level. A lock that changes during a read gives its
        # old or new value, as in fpga_ready; the other three bits only ever rise
        clock_state = Cat(self.lock_lost, self.lock, self.core_released, self.ref_ran)
        lost_rd = Signal(name="lock_lost_rd")
        m.d.comb += lost_rd.eq((addr == REG_LOCK_LOST) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        # x.d_oe = every read cycle (ne0 and noe low), whichever part answers
        d_out = Mux(id_rd, IMAGE_ID, Mux(ready_rd | lost_rd, Mux(ready_rd, ready, clock_state),
                                          Mux(self.bank_rd, self.bank_d, x.d_out)))
        for bit in range(16):
            pad = PAD_OF_BIT[bit]
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(
                p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=x.d_oe)

        # ---- reload trigger 0xBE, clocked by the write strobe (multiboot.py)
        m.domains += ClockDomain("nwe", reset_less=True)
        m.d.comb += ClockSignal("nwe").eq(p["exmc_nwe"])
        m.submodules.u_mboot = mb = MultibootTrigger()
        m.d.comb += [mb.write.eq((addr == REG_ID) & ~p["exmc_ne0"]), mb.d_in.eq(d_in)]
        return m
