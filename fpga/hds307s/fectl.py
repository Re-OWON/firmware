# Front-end control + board outputs (spec docs/40): relay / gain pins as register bits, offset-DAC PWMs, the ADC input
# switch and adc_clk0 phase, buzzer tone and backlight PWM. The ser2 serial pins
# (FeSerial) stay idle (clock = data = latch = 1): no interface v3 row sends a frame (docs/40 §1).
# Clock domain: core. Ports: settings = the native fectl record (register window 0xA0-0xAF with the backlight 0xAD,
# docs/46 §4), board (Board) and ser (FeSerial) pins.
# Verification: fpga/verify/fectl/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import pwm

OFS_PWM_PERIOD = 30000              # core clocks: 4.17 kHz, high while counter < offset_ch1 / offset_ch2 (stock RTL interface, docs/09 out46/47)
TICK_CLOCKS = 12                    # core clocks per tick of the slow outputs: 125 MHz / 12 = 10.417 MHz
BACKLIGHT_PERIOD = 1001             # ticks (10.4 kHz): counter 0..1000, high while backlight > counter (stock RTL interface, docs/09 out20)
TONE_PERIOD, TONE_HIGH = 5208, 2604 # ticks: 2000.1 Hz square while buzzer bit 0 (stock RTL interface, docs/09 out16)
AUX_GATE_PERIOD, AUX_GATE_HIGH = 2315, 1204   # core clocks: out18 = dmm_aux.power only while counter < 1204 (54 kHz, stock RTL interface, docs/09 out18)


# settings record of the fectl block (what the facade hands it; table rows docs/46): one field per quantity,
# its width = the sum of the rows that carry it (low word first), signed where its row is. regrecords.check_records fails
# the emit when a name, width, sign or the order differs from the register table
class FectlSettings(data.Struct):
    ch_enable: 2
    fe_ch1: 7
    fe_ch2: 7
    offset_ch1: 16
    offset_ch2: 16
    dmm_aux: 2
    buzzer: 1
    backlight: 16


# packed W row (see regrecords.ROW_STRUCTS): sub-fields from bit 0 up, tiling the stored width; viewed with data.View(DmmAuxRow, value) at the use
class DmmAuxRow(data.Struct):
    power: 1
    pattern: 1


class FeCtl(wiring.Component):
    def __init__(self):
        super().__init__({
            "ser": Out(FeSerial),
            "board": Out(Board),
            "settings": In(FectlSettings),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- static pins: register bits, registered once in core (docs/40 §1 'relays')
        # native fe_chN (docs/46 §4, regmap_v3.FE_FIELDS): coupling (pin = its bit 0), atten relay, bw_limit, gain
        fe1, fe2, aux = data.View(FeRow, st.fe_ch1), data.View(FeRow, st.fe_ch2), data.View(DmmAuxRow, st.dmm_aux)
        m.d.sync += [self.board.coupling.eq(Cat(fe1.coupling[0], fe2.coupling[0])),
                     self.board.atten.eq(Cat(fe1.atten, fe2.atten)),
                     self.board.bw_limit.eq(Cat(fe1.bw_limit, fe2.bw_limit)),
                     self.board.gain.eq(Cat(fe1.gain, fe2.gain)),
                     self.board.aux_sw[1].eq(aux.pattern)]

        # ---- aux switch bit 0 (out18): gated by a free 0..2314 counter, high only while counter < 1204
        aux_cnt = Signal(range(AUX_GATE_PERIOD), init=0)
        aux_end = Signal(init=0)        # loaded at counter 2313, used one clock later at 2314
        m.d.sync += aux_end.eq(aux_cnt == AUX_GATE_PERIOD - 2)
        aux_high, = pwm(m, aux_cnt, AUX_GATE_PERIOD, [AUX_GATE_HIGH], end=aux_end)
        m.d.sync += self.board.aux_sw[0].eq(aux.power & aux_high)

        # ---- ADC input switch (stock simulation, ../docs/14 'What 0x27 does on the ADC side', 0x27 = 3/1/2/7; on the
        # device with both pins 0 the second ADC samples CH2 in the 250 MSa/s merge): out38 = 0 while CH2 is on, out39 = 0 while
        # CH1 is on, s64 (bit 2) takes the CH1-only values; adc_clk0 same phase only with both channels on.
        # HYPOTHESIS: the bit formula for values the FW never writes (0, 4-6)
        # native ch_enable [0] CH1, [1] CH2: the stock bit 2 (CH1-only override) has no register bit here, the MCU
        # firmware writes ch_enable = 1 for CH1 only
        ch1_on = st.ch_enable[0]
        ch2_on = st.ch_enable[1]
        m.d.sync += [self.board.adc_mux.eq(Cat(~ch2_on, ~ch1_on)),
                     self.board.adc_clk0_inv.eq(~(ch1_on & ch2_on))]

        # ---- offset-DAC PWMs (core): one counter, two compares
        ofs_cnt = Signal(range(OFS_PWM_PERIOD), init=0)
        ofs_end = Signal()
        m.d.comb += ofs_end.eq(ofs_cnt == OFS_PWM_PERIOD - 1)
        ofs_high = pwm(m, ofs_cnt, OFS_PWM_PERIOD, (st.offset_ch1, st.offset_ch2), end=ofs_end)
        m.d.sync += [self.board.ofs_pwm[ch].eq(ofs_high[ch]) for ch in range(2)]

        # ---- ser2 pins: idle (no frame source in interface v3)
        m.d.comb += [self.ser.clk.eq(1), self.ser.data.eq(1), self.ser.latch.eq(1)]

        # ---- slow outputs, counted in ticks of 12 core clocks: buzzer tone, out35 toggle (one counter for both, as the
        # stock counters both run free from 0) and backlight PWM
        tick_cnt = Signal(range(TICK_CLOCKS), init=0)
        tick = Signal(name="slow_tick")
        m.d.sync += tick.eq(tick_cnt == TICK_CLOCKS - 1)
        pwm(m, tick_cnt, TICK_CLOCKS)
        tone_cnt = Signal(range(TONE_PERIOD), init=0)
        bl_cnt = Signal(range(BACKLIGHT_PERIOD), init=0)
        with m.If(tick):
            pwm(m, tone_cnt, TONE_PERIOD)
            m.d.sync += self.board.buzzer.eq(st.buzzer[0] & (tone_cnt < TONE_HIGH))
            with m.If(tone_cnt == 0):
                m.d.sync += self.board.toggle_1k.eq(~self.board.toggle_1k)
            bl_high, = pwm(m, bl_cnt, BACKLIGHT_PERIOD, [st.backlight])      # high while counter < duty
            m.d.sync += self.board.backlight.eq(bl_high)
        return m
