# Waveform generator (spec docs/42, design docs/29-generator-design): the gen_core.py core (dac domain) behind the block
# interfaces. core: band PWMs (gen_band_word / gen_band_ref, out28/29), gen_off pin (gen_output), the gen_ptr / gen_data /
# gen_jump stream words. dac: the settings, all loaded by one apply command (cmd_gen_apply), which also stops the burst gate
# and, with bit 0 of its word, restarts the phase; the burst trigger (cmd_gen_burst); gen_core Points / Timebase / Source, the
# output stage (gain MULT18, gen_on, mid code before the first full upload) and the DAC register in pin order.
# Table playback only (docs/46 §4, §5): no wave-type register, no dwell holds, no test sawtooth.
# Clock domains: core and dac. Ports: settings = the native gen record (register window 0x80-0x8F, docs/46 §4), wstream
# (gen_ptr restart, table points, gen_jump), cmd (cmd_gen_apply, cmd_gen_burst), dac (14-bit code to the DAC pads in pads.py), pins (GenPins) (the status bit
# gen_complete went in map_rev 7: no MCU reader). Verification: fpga/verify/gen/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .regmap_v3 import ADDR
from .eg4 import mult18, pwm
from .cdc import PULSE_CLOCKS, pulse_to
from .gen_core import Points, Timebase, Source, Noise, MID_SCALE

BAND_PWM_PERIOD = 12500             # core clocks: 10 kHz, high while counter < gen_band_word / gen_band_ref (stock RTL interface, docs/09 out28/29)
# write-stream words (regmap_v3.WSTREAM, iface.stream_word): gen_ptr = restart of the table upload (point 0 next; the word's value is not
# used), gen_data = the next table point, gen_jump = one-shot jump word of the next point
# settings the dac domain works with (the others stay in core): loaded together by the apply command
DAC_SETTINGS = ("gen_on", "gen_phase", "gen_gain", "gen_offset", "gen_mode", "gen_burst_count", "gen_burst_period")
PIN_OF_BIT = (0, 1, 7, 13, 6, 10, 5, 12, 4, 9, 3, 8, 2, 11)       # DAC pin carrying code bit k (gen_core, pad order)
MID_SCALE_PINS = sum((MID_SCALE >> bit & 1) << pin for bit, pin in enumerate(PIN_OF_BIT))   # the DAC register starts at mid code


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
    gen_mode: 6
    gen_burst_count: 16
    gen_burst_period: 32


# packed W row (see regrecords.ROW_STRUCTS): sub-fields from bit 0 up, tiling the stored width; viewed with data.View(GenModeRow, value) at the use
class GenModeRow(data.Struct):
    burst: 1
    manual: 1
    reserved: 1
    noise_lvl: 3


class Gen(wiring.Component):
    def __init__(self):
        super().__init__({
            "wstream": In(WStream),
            "dac": Out(14, init=MID_SCALE_PINS),   # DAC code in pin order, rising edge (DDR pad in pads.py)
            "pins": Out(GenPins),
            "settings": In(GenSettings),
            "cmd": In(Commands),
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
        # its jump word latched in core, static while the pulse crosses: cdc.pulse_to)
        sample_word, point_jump, jump_latch = Signal(14, name="sample_word"), Signal(4, name="point_jump"), Signal(4, name="jump_latch")
        restart_ev = stream_word(self.wstream, ADDR["gen_ptr"])
        sample_ev = stream_word(self.wstream, ADDR["gen_data"])
        jump_ev = stream_word(self.wstream, ADDR["gen_jump"])
        with m.If(sample_ev):
            m.d.sync += [sample_word.eq(self.wstream.data[:14]), point_jump.eq(jump_latch), jump_latch.eq(0)]
        with m.Elif(jump_ev):
            m.d.sync += jump_latch.eq(self.wstream.data[:4])
        start_dac = pulse_to(m, "upload_start", restart_ev, "dac")
        sample_dac = pulse_to(m, "sample_written", sample_ev, "dac")

        # ---- core -> dac: settings. The facade rows are static while the apply pulse crosses; `load` (registered: it
        # enables every settings register) takes all of them in one dac clock, so no step or level is ever a mix of an old
        # and a new word. The rule for the firmware: no write of a generator row until the load is done. The bus keeps it by
        # itself: two writes are >= WRITE_GAP_MIN core clocks apart, the load is done PULSE_CLOCKS + 1 clocks after the command,
        # and at most 2 clocks later on the routed design, where a crossing path may use 2 dac periods
        # (verify/chip/cross_bound.py): 8 clocks in all.
        assert WRITE_GAP_MIN > PULSE_CLOCKS + 1 + 2, "a row written right after the apply command must miss the load"
        load, trigger = Signal(name="settings_load"), Signal(name="gate_trigger")
        m.d.dac += [load.eq(pulse_to(m, "gen_apply", self.cmd.cmd_gen_apply, "dac")),
                    trigger.eq(pulse_to(m, "gen_burst", self.cmd.cmd_gen_burst, "dac"))]
        live = {}
        for name in DAC_SETTINGS:
            row = getattr(st, name)
            live[name] = Signal.like(row, name="live_" + name)
            with m.If(load):
                m.d.dac += live[name].eq(row)
        mode = data.View(GenModeRow, live["gen_mode"])
        # high in the first clock of the new settings: the burst gate goes idle; the phase restarts if bit 0 of the command
        # word is 1. The facade holds the word of every bus write on wstream.data until the next write, so the bit
        # stands still during the load like the rows
        phase_clear, gate_stop = Signal(name="phase_clear"), Signal(name="gate_stop")
        m.d.dac += [phase_clear.eq(load & self.wstream.data[0]), gate_stop.eq(load)]

        # ---- dac: gen_core
        dac = DomainRenamer("dac")
        m.submodules.upload = up = dac(Points())
        m.submodules.timebase = tb = dac(Timebase())
        m.submodules.source = src = dac(Source())
        m.d.comb += [
            up.restart.eq(start_dac), up.written.eq(sample_dac), up.data.eq(sample_word), up.jump.eq(point_jump),
            tb.clear.eq(phase_clear), tb.stop.eq(gate_stop), tb.trigger.eq(trigger), tb.burst.eq(mode.burst),
            tb.manual.eq(mode.manual), tb.count.eq(live["gen_burst_count"]), tb.period.eq(live["gen_burst_period"]),
            tb.phase_inc.eq(live["gen_phase"]),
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
        product = mult18(gain_mult, "gain_mult", centred, Cat(live["gen_gain"], C(0, 2)), signed=True)
        m.submodules.gain_mult = DomainRenamer("dac")(gain_mult)
        scaled = Signal(15, name="scaled")                                  # signed, -8192..8190
        m.d.dac += scaled.eq(product[16:31])
        offset = live["gen_offset"]
        bias = Cat(offset[:13], ~offset[13])                            # 8192 + offset, 0..16383
        # additive noise (gen_mode noise_lvl, gen_core Noise): the noise joins the bias in its own registered stage
        # (a second adder in front of `total` would chain two carries); level 0 uses the bias itself, so the stream
        # is clock-for-clock the one without the noise path
        m.submodules.noise = noise = DomainRenamer("dac")(Noise())
        m.d.comb += noise.level.eq(mode.noise_lvl)
        bias_noisy = Signal(signed(16), name="bias_noisy")                  # -510 .. 16893
        m.d.dac += bias_noisy.eq(bias + noise.noise)
        bias_used = Signal(signed(16), name="bias_used")
        m.d.comb += bias_used.eq(Mux(mode.noise_lvl != 0, bias_noisy, bias))
        total = Signal(16, name="scaled_sum")                               # two's complement, -9000..25100
        m.d.comb += total.eq(scaled.as_signed() + bias_used)
        clamped = Mux(total[15], 0, Mux(total[14], 16383, total[:14]))
        dac_code = Signal(14, init=MID_SCALE)
        m.d.dac += dac_code.eq(Mux(live["gen_on"] & up.complete, clamped, MID_SCALE))   # no test sawtooth
        dac_pins = Signal(14)
        m.d.comb += [dac_pins[pin].eq(dac_code[bit]) for bit, pin in enumerate(PIN_OF_BIT)]
        m.d.dac += self.dac.eq(dac_pins)
        return m
