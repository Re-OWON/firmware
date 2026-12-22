# Waveform generator (spec docs/42, design docs/29-generator-design): the gen_core.py core (dac domain) behind the block
# interfaces. core: band PWMs (gen_band_word / gen_band_ref, out28/29), gen_off pin (gen_output), the gen_ptr / gen_data /
# gen_jump stream words and the settings as hand-overs to dac; dac: the atomic phase step, phase clear on a settings arrival (unless keep phase), the burst gate (gen_core Timebase), gen_core Points /
# Timebase / Source, the output stage (gain MULT18, gen_on, mid code before the first full upload) and the DAC register
# in pin order.
# Table playback only (docs/46 §4, §5): no wave-type register, no dwell holds, no test sawtooth.
# Clock domains: core and dac. Ports: settings = the native gen record (register window 0x80-0x8F, docs/46 §4), wstream
# (gen_ptr restart, table points, gen_jump), dac (14-bit code to the DAC pads in pads.py), pins (GenPins) (the status bit
# gen_complete went in map_rev 7: no MCU reader). Verification: fpga/verify/gen/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .regmap_v3 import ADDR
from .eg4 import mult18, pwm
from .cdc import handover_words, event_to
from .gen_core import Points, Timebase, Source, Noise, MID_SCALE

BAND_PWM_PERIOD = 12500             # core clocks: 10 kHz, high while counter < gen_band_word / gen_band_ref (stock RTL interface, docs/09 out28/29)
# write-stream words (regmap_v3.WSTREAM, iface.stream_word): gen_ptr = restart of the table upload (point 0 next; the word's value is not
# used), gen_data = the next table point, gen_jump = one-shot jump word of the next point
PIN_OF_BIT = (0, 1, 7, 13, 6, 10, 5, 12, 4, 9, 3, 8, 2, 11)       # DAC pin carrying code bit k (gen_core, pad order)


# settings record of the gen block (what the facade hands it; table rows docs/46): one field per quantity,
# its width = the sum of the rows that carry it (low word first), signed where its row is. regrecords.check_records fails
# the emit when a name, width, sign or the order differs from the register table
class GenSettings(data.Struct):
    gen_on: 1
    gen_output: 1
    gen_band_word: 16
    gen_band_ref: 16
    gen_phase: 40
    gen_gain: 16
    gen_offset: signed(14)
    gen_mode: 7
    gen_burst_count: 16
    gen_burst_period: 32


# packed W row (see regrecords.ROW_STRUCTS): sub-fields from bit 0 up, tiling the stored width; viewed with data.View(GenModeRow, value) at the use
class GenModeRow(data.Struct):
    burst: 1
    manual: 1
    keep: 1
    trig: 1
    noise_lvl: 3


class Gen(wiring.Component):
    def __init__(self):
        super().__init__({
            "wstream": In(WStream),
            "dac": Out(14),                  # DAC code in pin order, rising edge (DDR pad in pads.py)
            "pins": Out(GenPins),
            "settings": In(GenSettings),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- core: band PWMs and gen_off
        band_cnt = Signal(range(BAND_PWM_PERIOD), init=0)
        band_high = pwm(m, band_cnt, BAND_PWM_PERIOD, (st.gen_band_word, st.gen_band_ref))
        m.d.sync += [self.pins.band_pwm[k].eq(band_high[k]) for k in range(2)]
        m.d.sync += self.pins.gen_off.eq(~st.gen_output[0])     # gen_output 1 = connected (pin 1 = off)

        # ---- core -> dac: upload events (gen_ptr restart, gen_data point, gen_jump one-shot; the point and
        # its jump word latched in core, stable until the next write, >= WRITE_GAP_MIN clocks later)
        assert WRITE_GAP_MIN >= 4, "event_to: events >= 4 clocks apart"
        sample_word, point_jump, jump_latch = Signal(14, name="sample_word"), Signal(4, name="point_jump"), Signal(4, name="jump_latch")
        restart_ev = stream_word(self.wstream, ADDR["gen_ptr"])
        sample_ev = stream_word(self.wstream, ADDR["gen_data"])
        jump_ev = stream_word(self.wstream, ADDR["gen_jump"])
        with m.If(sample_ev):
            m.d.sync += [sample_word.eq(self.wstream.data[:14]), point_jump.eq(jump_latch), jump_latch.eq(0)]
        with m.Elif(jump_ev):
            m.d.sync += jump_latch.eq(self.wstream.data[:4])
        start_dac = event_to(m, "upload_start", restart_ev, "dac")
        sample_dac = event_to(m, "sample_written", sample_ev, "dac")

        # ---- core -> dac: settings hand-over (docs/31 §6), word-serial (8 x 16 bit instead of a 128-bit hold + change
        # detect); one refresh = 8 round trips (~70 dac clocks). Words: 0-2 phase step (word 2 = phase [39:32], gen_mode,
        # gen_on), gain, offset, burst count, burst period lo / hi. The phase step (a COMMIT group: its 40 bits change in
        # one core clock) goes atomically: words 1-2 send a core snapshot of phase [39:16] taken when the sender loads
        # word 0 (live phase [15:0] in that clock); the dac side loads the live step `phase_live` after word 2 arrived.
        # gen_mode [3] (trigger toggle) does not count as a changed word (change_mask): its change is a trigger event.
        taps = {}
        phase_snap = Signal(24, name="phase_snap")
        word2_layout = data.StructLayout({"phase_hi": 8, "mode": len(st.gen_mode), "on": len(st.gen_on)})   # lsb first
        word2_core = struct_cat(word2_layout, phase_hi=phase_snap[16:24], mode=st.gen_mode, on=st.gen_on)
        word_of = {"phase_lo": st.gen_phase[:16], "phase_mid": phase_snap[:16], "word2": word2_core,
                   "gain": st.gen_gain, "offset": st.gen_offset, "burst_count": st.gen_burst_count,
                   "period_lo": st.gen_burst_period[:16], "period_hi": st.gen_burst_period[16:]}   # hand-over order
        index_of = {name: i for i, name in enumerate(word_of)}
        toggle_bit = word2_layout["mode"].offset + GenModeRow.as_shape()["trig"].offset   # gen_mode trig (toggle) in word 2
        dac_set, word_changed = handover_words(m, list(word_of.values()), "dac", change_pulse=True,
                                               change_mask={index_of["word2"]: 0xFFFF & ~(1 << toggle_bit)}, taps=taps)   # all 16 copy bits but the toggle
        with m.If(taps["first"]):
            m.d.sync += phase_snap.eq(st.gen_phase[16:])
        w = lambda name: dac_set[index_of[name]]     # the dac copy of a hand-over word
        word2 = data.View(word2_layout, w("word2")[:word2_layout.size])         # the dac copy of word 2, by field
        s_mode, s_gen_on = word2.mode, word2.on
        s_gain, s_offset = w("gain"), w("offset")[:len(st.gen_offset)]
        s_count, s_period = w("burst_count"), Cat(w("period_lo"), w("period_hi"))
        mode_f = data.View(GenModeRow, s_mode)
        s_burst, s_manual, s_keep, s_toggle = mode_f.burst, mode_f.manual, mode_f.keep, mode_f.trig
        # live step: loaded the clock after word 2's copy write (words 0-1 arrived before it in this refresh); a changed
        # phase word 0 / 1 marks the step `phase_dirty`, its settings change counts at the load (never a mixed step)
        phase_live, phase_dirty = Signal(40, name="phase_live"), Signal(name="phase_dirty")
        phase_load = taps["wrote"] & (taps["wrote_index"] == index_of["word2"])
        with m.If(phase_load):
            m.d.dac += [phase_live.eq(Cat(w("phase_lo"), w("phase_mid"), word2.phase_hi)), phase_dirty.eq(0)]
        with m.Elif(word_changed & (taps["wrote_index"] < index_of["word2"])):
            m.d.dac += phase_dirty.eq(1)
        toggle_d = Signal(name="toggle_d")
        m.d.dac += toggle_d.eq(s_toggle)
        toggle_ev = s_toggle ^ toggle_d          # the clock after word 2's copy write, like the change pulse
        # settings change: a changed word (gain / offset / gen_on / mode / burst rows at once, the phase step at its
        # load), or a trigger toggle without manual trigger. Registered (one clock): restart the phase unless keep phase
        # (gen_mode [2]); the burst gate goes idle; a trigger toggle with manual = trigger event
        settings_change = ((word_changed & (taps["wrote_index"] > index_of["word2"])) | (phase_load & (phase_dirty | word_changed))
                           | (toggle_ev & ~s_manual))
        phase_clear, gate_stop, trigger = Signal(name="phase_clear"), Signal(name="gate_stop"), Signal(name="gate_trigger")
        m.d.dac += [phase_clear.eq(settings_change & ~s_keep), gate_stop.eq(settings_change), trigger.eq(toggle_ev & s_manual)]

        # ---- dac: gen_core
        dac = DomainRenamer("dac")
        m.submodules.upload = up = dac(Points())
        m.submodules.timebase = tb = dac(Timebase())
        m.submodules.source = src = dac(Source())
        m.d.comb += [
            up.restart.eq(start_dac), up.written.eq(sample_dac), up.data.eq(sample_word), up.jump.eq(point_jump),
            tb.clear.eq(phase_clear), tb.stop.eq(gate_stop), tb.trigger.eq(trigger), tb.burst.eq(s_burst),
            tb.manual.eq(s_manual), tb.count.eq(s_count), tb.period.eq(s_period), tb.phase_inc.eq(phase_live),
            src.index.eq(tb.index), src.point.eq(up.point), src.point_index.eq(up.index), src.point_data.eq(up.point_data),
            src.point_jump.eq(up.point_jump),
        ]

        # ---- dac: output stage: gain, offset, gen_on, mid code until the first full upload, pin order
        wave = src.sample
        # code = clamp(((wave - 8192) x gain) >> 16 + 8192 + offset, 0..16383) (stock: wave x gain >> 16
        # + (~gain >> 3), 14-bit wrap = this - {0, 1} at offset 0). wave - 8192 and 8192 + offset = bit 13 inverted (wiring).
        # The wave goes straight into the DSP input register; the DSP output feeds `scaled` (registered)
        gain_mult = Module()                 # the MULT18 clock = this module's sync -> dac
        centred = Cat(wave[:13], (~wave[13]).replicate(5))                  # 18-bit two's complement, -8192..8191
        product = mult18(gain_mult, "gain_mult", centred, Cat(s_gain, C(0, 2)), signed=True)
        m.submodules.gain_mult = DomainRenamer("dac")(gain_mult)
        scaled = Signal(15, name="scaled")                                  # signed, -8192..8190
        m.d.dac += scaled.eq(product[16:31])
        bias = Cat(s_offset[:13], ~s_offset[13])                            # 8192 + offset, 0..16383
        # additive noise (gen_mode noise_lvl, gen_core Noise): the noise joins the bias in its own registered stage
        # (a second adder in front of `total` would chain two carries); level 0 uses the bias itself, so the stream
        # is clock-for-clock the one without the noise path
        m.submodules.noise = noise = DomainRenamer("dac")(Noise())
        m.d.comb += noise.level.eq(mode_f.noise_lvl)
        bias_noisy = Signal(signed(16), name="bias_noisy")                  # -510 .. 16893
        m.d.dac += bias_noisy.eq(bias + noise.noise)
        bias_used = Signal(signed(16), name="bias_used")
        m.d.comb += bias_used.eq(Mux(mode_f.noise_lvl != 0, bias_noisy, bias))
        total = Signal(16, name="scaled_sum")                               # two's complement, -9000..25100
        m.d.comb += total.eq(scaled.as_signed() + bias_used)
        clamped = Mux(total[15], 0, Mux(total[14], 16383, total[:14]))
        dac_code = Signal(14, init=MID_SCALE)
        m.d.dac += dac_code.eq(Mux(s_gen_on & up.complete, clamped, MID_SCALE))   # no test sawtooth
        dac_pins = Signal(14)
        m.d.comb += [dac_pins[pin].eq(dac_code[bit]) for bit, pin in enumerate(PIN_OF_BIT)]
        m.d.dac += self.dac.eq(dac_pins)
        return m
