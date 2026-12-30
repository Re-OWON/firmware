# Front-end control + board outputs (spec docs/40): relay / gain pins as register bits, offset-DAC
# PWMs, the ADC input switch and adc_clk0 phase, buzzer tone and backlight PWM. Clock domain: core.
# Ports: settings = the native fectl record (register windows 0xA0-0xA7 and 0xFC-0xFF, base row
# 0xAD backlight; docs/developer/46-register-map.md, "Block windows"), wstream (row 0xFC display_word), board
# (Board) pins.
# Verification: fpga/scope/verify/fectl/, the serial bus of the display in fpga/scope/verify/chip/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from common.eg4 import pwm
from .regmap_v3 import ADDR

# core clocks: 4.17 kHz, high while counter < offset_ch1 / offset_ch2 (pins out46/47, docs/09)
OFS_PWM_PERIOD = 30000
# core clocks per tick of the slow outputs: 125 MHz / 12 = 10.417 MHz
TICK_CLOCKS = 12
# ticks (10.4 kHz): counter 0..1000, high while backlight > counter (pin out20, docs/09)
BACKLIGHT_PERIOD = 1001
# ticks: 2000.1 Hz square while buzzer bit 0 (pin out16, docs/09)
TONE_PERIOD, TONE_HIGH = 5208, 2604
# core clocks: out18 = dmm_aux.power only while counter < 1204 (54 kHz, pin out18, docs/09)
AUX_GATE_PERIOD, AUX_GATE_HIGH = 2315, 1204
# core clocks per half period of the display's serial clock: 125 MHz / 400 = 312.5 kHz
DISPLAY_HALF_CLOCKS = 200
# half periods of a frame: select low before the first clock edge, 16 bits, select high before the
# next frame (1.6 us; the display controller needs 400 ns)
DISPLAY_FRAME_HALVES = 1 + 2 * 16 + 1


# settings of the fectl block, handed over by the facade. Each setting is declared here and nowhere
# else: the register table (rows_*.py) names the field and takes its width, sign and place from this
# struct
class FectlSettings(data.Struct):
    ch_enable: 2
    fe_ch1: 7
    fe_ch2: 7
    offset_ch1: 16
    offset_ch2: 16
    dmm_aux: 2
    buzzer: 1
    backlight: 16


# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(DmmAuxRow, value) at the use
class DmmAuxRow(data.Struct):
    power: 1
    pattern: 1


class DisplaySender(wiring.Component):
    """Serial bus of the display controller (data sheet ST7272A, serial interface): a word written to
    the row display_word goes out as one frame, bit 15 first: write bit 0, 7-bit address, 8-bit
    value. The controller takes a bit at the rising clock edge; the data changes at the falling one.
    Not sent: a word with bit 15 set (a read: the controller would drive the data line against this
    output), an address 0x60 to 0x7F (its one-time memory), and a word written while a frame runs"""
    def __init__(self):
        super().__init__({
            "wstream": In(WStream),
            # bit 0 = clock, 1 = data, 2 = select (low during a frame); all 1 at rest
            "pins": Out(3, init=0b111),
        })

    def elaborate(self, platform):
        m = Module()
        clock, bit, select = self.pins
        word = self.wstream.data
        halves_left = Signal(range(DISPLAY_FRAME_HALVES + 1), init=0)      # 0 = no frame
        half_cnt = Signal(range(DISPLAY_HALF_CLOCKS), init=0)
        half_end = Signal()
        shift = Signal(16)
        # one clock after the write; the word stands on the stream until the next write
        start = Signal()
        m.d.sync += start.eq(stream_word(self.wstream, ADDR["display_word"]) & (halves_left == 0)
                             & ~word[15] & ~word[13:15].all())
        m.d.comb += half_end.eq(half_cnt == DISPLAY_HALF_CLOCKS - 1)
        with m.If(start):
            m.d.sync += [shift.eq(word), halves_left.eq(DISPLAY_FRAME_HALVES), select.eq(0)]
        with m.Elif(halves_left != 0):
            pwm(m, half_cnt, half_end)
            with m.If(half_end):
                m.d.sync += halves_left.eq(halves_left - 1)
                with m.If(halves_left[0]):
                    m.d.sync += clock.eq(1)
                with m.Elif(halves_left == 2):
                    m.d.sync += [select.eq(1), bit.eq(1)]
                with m.Else():
                    m.d.sync += [clock.eq(0), bit.eq(shift[-1]), shift.eq(shift << 1)]
        return m


class FeCtl(wiring.Component):
    def __init__(self):
        super().__init__({
            "board": Out(Board),
            "settings": In(FectlSettings),
            "wstream": In(WStream),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings
        m.submodules.display = display = DisplaySender()
        wiring.connect(m, wiring.flipped(self.wstream), display.wstream)
        m.d.comb += self.board.display_bus.eq(display.pins)

        # ---- static pins: register bits, registered once in core (docs/developer/40-fectl.md, "Contract",
        # 'relays')
        # native fe_chN (docs/developer/46-register-map.md, "Block windows", iface.FeRow): coupling (pin = its
        # bit 0), atten relay, bw_limit, gain
        fe1, fe2, aux = data.View(FeRow, st.fe_ch1), data.View(FeRow, st.fe_ch2), data.View(DmmAuxRow, st.dmm_aux)
        m.d.sync += [self.board.coupling.eq(Cat(fe1.coupling[0], fe2.coupling[0])),
                     self.board.atten.eq(Cat(fe1.atten, fe2.atten)),
                     self.board.bw_limit.eq(Cat(fe1.bw_limit, fe2.bw_limit)),
                     self.board.gain.eq(Cat(fe1.gain, fe2.gain)),
                     self.board.aux_sw[1].eq(aux.pattern)]

        # ---- aux switch bit 0 (out18): gated by a free 0..2314 counter, high only while counter <
        #      1204
        aux_cnt = Signal(range(AUX_GATE_PERIOD), init=0)
        aux_end = Signal(init=0)        # loaded at counter 2313, used one clock later at 2314
        m.d.sync += aux_end.eq(aux_cnt == AUX_GATE_PERIOD - 2)
        aux_high, = pwm(m, aux_cnt, aux_end, [AUX_GATE_HIGH])
        m.d.sync += self.board.aux_sw[0].eq(aux.power & aux_high)

        # ---- ADC input switch: out38 = 0 while CH2 is on, out39 = 0 while CH1 is on. With both
        # pins 0 the second ADC samples CH2 in the 250 MSa/s merge. adc_clk0 has the same phase
        # only with both channels on.
        # HYPOTHESIS: with ch_enable = 0 (both channels off) the levels 1 / 1 harm nothing on the
        # board; the ADC switch traced on the board would prove it. CH1 alone needs no override
        # bit: it records right on the unit with ch_enable = 1
        ch1_on = st.ch_enable[0]
        ch2_on = st.ch_enable[1]
        m.d.sync += [self.board.adc_mux.eq(Cat(~ch2_on, ~ch1_on)),
                     self.board.adc_clk0_inv.eq(~(ch1_on & ch2_on))]

        # ---- offset-DAC PWMs (core): one counter, two compares
        ofs_cnt = Signal(range(OFS_PWM_PERIOD), init=0)
        ofs_end = Signal()
        m.d.comb += ofs_end.eq(ofs_cnt == OFS_PWM_PERIOD - 1)
        ofs_high = pwm(m, ofs_cnt, ofs_end, (st.offset_ch1, st.offset_ch2))
        m.d.sync += [self.board.ofs_pwm[ch].eq(ofs_high[ch]) for ch in range(2)]

        # ---- slow outputs, counted in ticks of 12 core clocks: buzzer tone, out35 toggle (one
        # counter for both, running free from 0) and backlight PWM
        tick_cnt = Signal(range(TICK_CLOCKS), init=0)
        tick = Signal(name="slow_tick")
        m.d.sync += tick.eq(tick_cnt == TICK_CLOCKS - 1)
        pwm(m, tick_cnt, tick_cnt == TICK_CLOCKS - 1)
        tone_cnt = Signal(range(TONE_PERIOD), init=0)
        bl_cnt = Signal(range(BACKLIGHT_PERIOD), init=0)
        with m.If(tick):
            pwm(m, tone_cnt, tone_cnt == TONE_PERIOD - 1)
            m.d.sync += self.board.buzzer.eq(st.buzzer[0] & (tone_cnt < TONE_HIGH))
            with m.If(tone_cnt == 0):
                m.d.sync += self.board.toggle_1k.eq(~self.board.toggle_1k)
            # high while counter < duty
            bl_high, = pwm(m, bl_cnt, bl_cnt == BACKLIGHT_PERIOD - 1, [st.backlight])
            m.d.sync += self.board.backlight.eq(bl_high)
        return m
