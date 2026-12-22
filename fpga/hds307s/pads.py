# Pads of the chip (docs/43): everything between the package pins and the core `Top`, except the clock generation
# (clocks.py): the pad registers (IDDR / ODDR), the pin order tables, the LCD-on delay, the sleep gates of the converter
# clocks, the external bus with the bit 13/14 swap, the image ID and the ready row, the reload trigger (multiboot.py).
# Pad instance names are the stock pad sites. The chip reads an open primitive input as 1, so every one is driven.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, IOBufferInstance, Instance, Module, Mux
from amaranth.hdl import Signal
from amaranth.lib.cdc import FFSynchronizer

from .multiboot import REG_SLEEP, MultibootTrigger, SleepBits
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
# write (docs/18), 0x49 fpga_ready, 0x4A pll_lock_lost; values in MCU bit order
_STROBE = {name: (a, value, key) for a, (name, value, key) in regmap_v3.STROBE_PATH.items()}
REG_ID, IMAGE_ID, MBOOT_KEY = _STROBE["image_id"]    # interface v3 (docs/46 §1; the stock image reports 0x5307);
                                                      # bits 13/14 differ, so a missing pad swap shows in the read;
                                                      # key = 0xB007 at the pads (the stock-image key, bit 13/14 swap)
REG_READY, _, _ = _STROBE["fpga_ready"]               # bit 0 = both PLLs locked
REG_LOCK_LOST, _, _ = _STROBE["pll_lock_lost"]        # bit 0 = a lock was lost since the start of PLL0
assert set(_STROBE) == {"image_id", "fpga_ready", "pll_lock_lost"} and MBOOT_KEY == regmap_v3.RELOAD_SLOTS["A"][0]
PAD_OF_BIT = list(range(16))
PAD_OF_BIT[13], PAD_OF_BIT[14] = 14, 13  # MCU data bit 13 is on pad exmc_d14 and bit 14 on exmc_d13 (docs/09)


class Pads(Elaboratable):
    def __init__(self, pins, core, clk):
        self.pins = pins                                 # chip pin name -> Signal (in / out) or IOPort (bus data)
        self.core = core                                 # the core (top.Top) whose ports go to the pins
        self.clk = clk                                   # global clocks by net name (clocks.Clocks.clk)
        self.lock = Signal(2)                            # in: PLL locks, asynchronous (clocks.Clocks.lock)
        self.lock_lost = Signal()                        # in: a lock was lost, sticky (clocks.Clocks.lock_lost)
        self.bank_rd = Signal()                          # in: a read of the test bank is on the bus ...
        self.bank_d = Signal(16)                         # ... and its data; both 0 in an image without the bank

    def elaborate(self, platform):
        m = Module()
        p, core = self.pins, self.core
        net = dict(self.clk)

        def n(name, width=1):
            if name not in net:
                net[name] = Signal(width, name=name)
            return net[name]

        for name, clk in (("lcdpad", "clk_lcd_pix"), ("dacpad", "clk_dac125_ps"), ("adcpad", "clk_125_pll0ref")):
            m.domains += ClockDomain(name, local=True, reset_less=True)
            m.d.comb += ClockSignal(name).eq(n(clk))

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

        # sleep (0xB9, SleepBits, caps sleep): each bit 2-FF synchronised into the clock of the pads it holds
        # low (adcpad / dacpad never stop); [1] = 1 -> both ODDR data inputs 0 = the pad low from the next edge
        sleep_present = regmap_v3.has_row(REG_SLEEP, core.caps)
        adc_awake = Signal(2, name="adc_sleep_s")        # sleep_adc synchronised into the ADC pad clock
        dac_awake = Signal(2, name="dac_sleep_s")        # sleep_dac synchronised into the DAC pad clock
        if sleep_present:
            m.submodules.u_sleep = slp = SleepBits()
            m.d.adcpad += adc_awake.eq(Cat(slp.adc, adc_awake[0]))
            m.d.dacpad += dac_awake.eq(Cat(slp.dac, dac_awake[0]))
        adc_on = ~adc_awake[1]
        adc_clk0_inv = Signal(2, name="adc_clk0_inv")    # board.adc_clk0_inv synchronised into the ADC pad clock
        m.d.adcpad += adc_clk0_inv.eq(Cat(core.board.adc_clk0_inv, adc_clk0_inv[0]))
        oddr("pad_iol4_r_x40y35_3", "adc_clk0", n("clk_125_pll0ref"), ~adc_clk0_inv[1] & adc_on, adc_clk0_inv[1] & adc_on)
        oddr("pad_iol4_r_x40y35_1", "adc_clk1", n("clk_125_pll0ref"), adc_on, 0)
        dac_clk_on = Signal(2, name="dac_clk_on")        # gen_on bit 0 synchronised into the DAC pad clock
        m.d.dacpad += dac_clk_on.eq(Cat(core.gen_on, dac_clk_on[0]))
        oddr("pad_iol4_b_x17y0_2", "dac_clk", n("clk_dac125_ps"), dac_clk_on[1] & ~dac_awake[1], 0)
        for bit in range(14):                            # the same word on both edges
            oddr("dacq_d%d" % bit, "dac_d%d" % bit, n("clk_dac125_ps"), core.dac[bit], core.dac[bit])
        m.d.comb += p["lcd_pclk"].eq(n("clk_lcd_out"))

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
                m.d.comb += p[pin].eq(value[k])

        # ---- EXMC: control/address pads straight to the facade (it synchronises); data pads with the 13/14 swap; a read
        # of 0xBE drives the image ID, otherwise the facade drives the bus while its output enable is set
        x = core.exmc
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        d_in = Cat(d_in_bit)
        id_rd = Signal(name="id_rd")
        m.d.comb += [x.ncs.eq(p["exmc_ne0"]), x.nwe.eq(p["exmc_nwe"]), x.noe.eq(p["exmc_noe"]), x.addr.eq(addr),
                     x.d_in.eq(d_in), id_rd.eq((addr == REG_ID) & ~p["exmc_ne0"] & ~p["exmc_noe"])]
        # fpga_ready 0x49, bit 0 = both PLLs are locked: 1 only after two core clocks with both locks high (the core
        # really runs), and 0 at once when a lock is lost, also when that stops the core clock. Answered here and not in
        # the facade, so a chip whose PLLs never lock reads 0 while 0xBE still answers and still reloads
        # (the test bank, testbank.py, answers its own rows)
        locked = Signal(name="pll_locked")
        m.submodules.lock_sync = FFSynchronizer(self.lock.all(), locked, o_domain="core")
        ready = locked & self.lock.all()
        ready_rd = Signal(name="ready_rd")
        m.d.comb += ready_rd.eq((addr == REG_READY) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        # 0x4A: answered here for the same reason; the bit only ever rises, so a read needs no synchroniser
        lost_rd = Signal(name="lock_lost_rd")
        m.d.comb += lost_rd.eq((addr == REG_LOCK_LOST) & ~p["exmc_ne0"] & ~p["exmc_noe"])
        d_out = Mux(id_rd, IMAGE_ID, Mux(ready_rd | lost_rd, Mux(ready_rd, ready, self.lock_lost),
                                          Mux(self.bank_rd, self.bank_d, x.d_out)))
        for bit in range(16):
            pad = PAD_OF_BIT[bit]
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(
                p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=id_rd | ready_rd | lost_rd | self.bank_rd | x.d_oe)

        # ---- registers clocked by the write strobe (multiboot.py): reload trigger 0xBE, sleep bits 0xB9
        m.domains += ClockDomain("nwe", local=True, reset_less=True)
        m.d.comb += ClockSignal("nwe").eq(p["exmc_nwe"])
        m.submodules.u_mboot = mb = MultibootTrigger()
        m.d.comb += [mb.write.eq((addr == REG_ID) & ~p["exmc_ne0"]), mb.d_in.eq(d_in)]
        if sleep_present:
            m.d.comb += [slp.write.eq((addr == REG_SLEEP) & ~p["exmc_ne0"]), slp.d_in.eq(d_in)]
        return m
