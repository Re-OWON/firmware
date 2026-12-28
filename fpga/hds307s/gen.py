# Waveform generator (spec docs/42, design docs/29-generator-design): the gen_core.py core behind
# the block interfaces. Band PWMs (gen_band_word / gen_band_ref, out28/29), gen_off pin
# (gen_output), the gen_data / gen_jump stream words; the settings, all loaded by one apply command
# (cmd_gen_apply), which also stops the burst gate and, with bit 0 of its word, restarts the phase;
# the burst trigger (cmd_gen_burst); gen_core Points / Ramp / Timebase / Source / Noise, the output
# stage (gain MULT18, gen_on, mid code before the first full upload), the DAC register in pin order
# and the switch of the DAC clock pad. Table playback only (docs/46 §4, §5): no wave-type register,
# no dwell holds, no test sawtooth. One clock: core, 125 MHz, forwarded to the DAC by pads.py.
# Ports: settings = the native gen record (register window 0x80-0x8F and the gen_ramp rows, docs/46
# §4), wstream (table points, gen_jump, gen_slope), cmd (cmd_gen_restart, cmd_gen_apply,
# cmd_gen_burst), dac (14-bit code) and dac_clk_on to the DAC pads in pads.py, pins (GenPins).
# Verification: fpga/verify/gen/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .regmap_v3 import ADDR
from .cdc import delayed
from .eg4 import mult18, pwm
from .noreset import holds
from .gen_core import Points, Ramp, Timebase, Source, Noise, MID_SCALE

# core clocks: 10 kHz, high while counter < gen_band_word / gen_band_ref (stock RTL interface,
# docs/09 out28/29)
BAND_PWM_PERIOD = 12500
# write-stream words (regmap_v3.WSTREAM, iface.stream_word): gen_data = the next table point,
# gen_jump = one-shot jump word of the next point, gen_slope = the next word of the ramp's slope
# table settings of the waveform: loaded together by the apply command (the others act at once)
APPLIED_SETTINGS = ("gen_on", "gen_phase", "gen_gain", "gen_offset", "gen_mode", "gen_burst_count", "gen_burst_period",
                    "gen_ramp_clocks", "gen_ramp_ticks", "gen_ramp_last")
# clocks for which dac_clk_on stays 1 after the applied gen_on has gone to 0. The mid code is on the
# DAC pads 3 clocks after it and the DAC takes it half a clock later; the switch acts at the pad 2
# clocks after dac_clk_on. So the DAC gets DAC_CLK_HOLD - 1 = 6 clock edges with the mid code: one
# for its input register, the others for stages behind it. The count starts full: after power-up the
# DAC gets the mid code too, before the first gen_on
DAC_CLK_HOLD = 7
# clocks from gen_on (and a complete table) to the wave: the way of a setting to the choice wave /
# mid code. The first table address made with the new phase step, restart bit and burst mode comes 1
# clock after the load; Source takes 8 clocks from there, the gain multiplier and its result
# register 3. The offset and the noise level have shorter ways
GEN_ON_DELAY = 1 + 8 + 3
# DAC pin carrying code bit k (gen_core, pad order)
PIN_OF_BIT = (0, 1, 7, 13, 6, 10, 5, 12, 4, 9, 3, 8, 2, 11)
# the DAC register starts at mid code
MID_SCALE_PINS = sum((MID_SCALE >> bit & 1) << pin for bit, pin in enumerate(PIN_OF_BIT))


# settings of the gen block, handed over by the facade. Each setting is declared here and nowhere
# else: the register table (rows_*.py) names the field and takes its width, sign and place from this
# struct
class GenSettings(data.Struct):
    gen_on: 1
    gen_output: 1
    gen_band_word: 16
    gen_band_ref: 16
    gen_phase: 40
    gen_gain: 16
    gen_offset: signed(14)
    gen_mode: 6
    gen_burst_count: 16
    gen_burst_period: 32
    gen_ramp_clocks: 16
    gen_ramp_ticks: 16
    gen_ramp_last: 7


# packed settings row, sub-fields from bit 0 up (Row.packed in the register table); viewed with
# data.View(GenModeRow, value) at the use
class GenModeRow(data.Struct):
    burst: 1
    manual: 1
    noise_lvl: 3
    ramp: 1


class Gen(wiring.Component):
    def __init__(self):
        super().__init__({
            "wstream": In(WStream),
            "dac": Out(14, init=MID_SCALE_PINS),   # DAC code in pin order
            "dac_clk_on": Out(1),                  # the DAC clock pad runs
            "pins": Out(GenPins),
            "settings": In(GenSettings),
            "cmd": In(Commands),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- band PWMs and gen_off
        band_cnt = Signal(range(BAND_PWM_PERIOD), init=0)
        band_high = pwm(m, band_cnt, band_cnt == BAND_PWM_PERIOD - 1, (st.gen_band_word, st.gen_band_ref))
        m.d.sync += [self.pins.band_pwm[k].eq(band_high[k]) for k in range(2)]
        # gen_output 1 = connected (pin 1 = off)
        m.d.sync += self.pins.gen_off.eq(~st.gen_output[0])

        # ---- settings: `load` (registered: it enables every settings register) takes all rows in
        #      one clock, so no step or
        # level is ever a mix of an old and a new word. The registers load only under `load`, so
        # they need no reset, but for the switch gen_on
        load, trigger = Signal(name="settings_load"), Signal(name="gate_trigger")
        m.d.sync += [load.eq(self.cmd.cmd_gen_apply), trigger.eq(self.cmd.cmd_gen_burst)]
        # one `If(load)` for every setting; the ramp takes its step and gain rows with `taking`
        live, taking = {}, Signal(name="settings_taking")
        for name in APPLIED_SETTINGS:
            row = getattr(st, name)
            live[name] = Signal.like(row, name="live_" + name, reset_less=name != "gen_on")
            if name != "gen_on":
                holds(live[name])
        with m.If(load):
            m.d.comb += taking.eq(1)
            m.d.sync += [live[name].eq(getattr(st, name)) for name in APPLIED_SETTINGS]
        mode = data.View(GenModeRow, live["gen_mode"])
        # high in the first clock of the new settings: the burst gate goes idle; the phase restarts
        # if bit 0 of the command word is 1 (the facade holds the word on wstream.data until the
        # next bus write)
        phase_clear, gate_stop = Signal(name="phase_clear"), Signal(name="gate_stop")
        m.d.sync += [phase_clear.eq(load & self.wstream.data[0]), gate_stop.eq(load)]

        # ---- gen_core
        m.submodules.upload = up = Points()
        m.submodules.ramp = ramp = Ramp()
        m.submodules.timebase = tb = Timebase()
        m.submodules.source = src = Source()
        m.submodules.noise = noise = Noise()
        m.d.comb += [
            up.restart.eq(self.cmd.cmd_gen_restart), up.point_written.eq(stream_word(self.wstream, ADDR["gen_data"])),
            up.jump_written.eq(stream_word(self.wstream, ADDR["gen_jump"])), up.data.eq(self.wstream.data[:14]),
            tb.clear.eq(phase_clear), tb.stop.eq(gate_stop), tb.trigger.eq(trigger), tb.burst.eq(mode.burst),
            tb.manual.eq(mode.manual), tb.count.eq(live["gen_burst_count"]), tb.reload.eq(live["gen_burst_period"]),
            ramp.restart.eq(self.cmd.cmd_gen_restart), ramp.slope_written.eq(stream_word(self.wstream, ADDR["gen_slope"])),
            ramp.data.eq(self.wstream.data), ramp.load.eq(taking), ramp.on.eq(mode.ramp),
            ramp.step_row.eq(st.gen_phase), ramp.gain_row.eq(st.gen_gain), ramp.clocks_row.eq(st.gen_ramp_clocks),
            ramp.live_step.eq(live["gen_phase"]), ramp.live_gain.eq(live["gen_gain"]),
            ramp.live_clocks.eq(live["gen_ramp_clocks"]), ramp.live_ticks.eq(live["gen_ramp_ticks"]),
            ramp.live_last.eq(live["gen_ramp_last"]),
            tb.phase_inc.eq(ramp.step),
            src.index.eq(tb.index), src.write.eq(up.write), src.write_index.eq(up.index), src.write_word.eq(up.word),
            noise.level.eq(mode.noise_lvl),
        ]

        # ---- output stage: gain, offset, gen_on, mid code until the first full upload, pin order
        wave = src.sample
        # code = clamp(((wave - 8192) x gain) >> 16 + 8192 + offset, 0..16383) (stock: wave x
        # gain >> 16 + (~gain >> 3), 14-bit wrap = this - {0, 1} at offset 0). wave - 8192 and
        # 8192 + offset = bit 13 inverted (wiring).
        # The wave goes straight into the DSP input register; the DSP output feeds `scaled`
        # (registered)
        centred = Cat(wave[:13], (~wave[13]).replicate(5))  # 18-bit two's complement, -8192..8191
        product = mult18(m, "gain_mult", centred, Cat(ramp.gain, C(0, 2)), signed=True)
        scaled = Signal(15, name="scaled")                                  # signed, -8192..8190
        m.d.sync += scaled.eq(product[16:31])
        offset = live["gen_offset"]
        bias = Cat(offset[:13], ~offset[13])                            # 8192 + offset, 0..16383
        # The bias takes the same 3 clocks to `total` as the gain (DSP input register, DSP output
        # register, `scaled`), so the gain and the offset of one apply change the code in the same
        # clock. The noise (gen_mode noise_lvl, gen_core Noise, 0 at level 0) joins the bias in the
        # last of them: a second adder in front of `total` would chain two carries
        bias_noisy = Signal(signed(16), name="bias_noisy")                  # -510 .. 16893
        m.d.sync += bias_noisy.eq(delayed(m, bias, 2, "sync", name="bias") + noise.noise)
        # two's complement, -9000..25100
        total = Signal(16, name="scaled_sum")
        m.d.comb += total.eq(scaled.as_signed() + bias_noisy)
        clamped = Mux(total[15], 0, Mux(total[14], 16383, total[:14]))
        # A switch-on waits until the wave is made with the settings of the same apply, all of them;
        # until then the mid code. A switch-off acts at once. It lasts at least two bus writes
        # (gen_on, apply), longer than the delay, so no 1 from before it is left in the delay when
        # gen_on is 1 again. up.complete never falls, so the delayed bit stands for it too
        assert 2 * WRITE_GAP_MIN > GEN_ON_DELAY
        play = Signal(name="play")
        m.d.comb += play.eq(live["gen_on"] & delayed(m, live["gen_on"] & up.complete, GEN_ON_DELAY, "sync", name="gen_on"))
        dac_code = Signal(14, init=MID_SCALE)
        m.d.sync += dac_code.eq(Mux(play, clamped, MID_SCALE))   # no test sawtooth
        dac_pins = Signal(14)
        m.d.comb += [dac_pins[pin].eq(dac_code[bit]) for bit, pin in enumerate(PIN_OF_BIT)]
        m.d.sync += self.dac.eq(dac_pins)

        # ---- DAC clock switch: on with the applied gen_on, off once the DAC has taken the mid code
        #
        # Clocks left:
        clk_hold = Signal(range(DAC_CLK_HOLD + 1), init=DAC_CLK_HOLD, name="dac_clk_hold")
        with m.If(live["gen_on"]):
            m.d.sync += clk_hold.eq(DAC_CLK_HOLD)
        with m.Elif(clk_hold != 0):
            m.d.sync += clk_hold.eq(clk_hold - 1)
        m.d.comb += self.dac_clk_on.eq(clk_hold != 0)
        return m
