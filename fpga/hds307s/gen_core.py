# Generator core (dac domain; design docs/29-generator-design, block spec docs/42), used by gen.py (the bus side):
#
#   gen_ptr / gen_data / gen_jump stream words (gen.py) --> Points (point address counter)
#   phase_inc --------------------------> Timebase: ONE phase accumulator --> index
#   index + points ---------------------> Source: table (1024 points + jump info, 2 BRAM9K), interpolation by shift and add
# The MCU uploads 1024 points + clean-jump info (the jump rule is the MCU's: mcu/fpgamap gen::point). The generator
# plays the uploaded table only (the MCU uploads every shape, docs/46 §4 / §5): no wave types (square / pulse edge
# segments, DC), no square dwell holds, no power-up test sawtooth; before the first full upload the output is the mid
# code (gen.py). Verification: fpga/verify/gen/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out
from .eg4 import block_ram, read_port, write_port
from .cdc import delayed

ADDR_BITS = 13                           # table address = phase index: 1024 points x 8 interpolation steps
POINT_BITS = ADDR_BITS - 3               # point address 0..1023 (gen_ptr restarts it at 0)
PHASE_BITS = 40                          # phase accumulator: f x 2^40 / 125 MHz, step 114 uHz (docs/46, registers 0x84-0x86)
MID_SCALE = 0x2000                       # 14-bit DAC mid code


class Points(wiring.Component):
    """The table upload (docs/46): the MCU writes 1024 points + their clean-jump info (mcu/fpgamap gen::point).
    restart (any gen_ptr 0x8D write; the value is not used, docs/46) sets the point address to 0;
    each written point (gen_data) is stored with its jump word at the address, then address + 1 (wraps).
    No busy state: a point written after the table is complete overwrites at the address.
    complete = point 1023 written since power-up (the output gate: until then the mid code, gen.py)."""
    restart: In(1)
    written: In(1)
    data: In(14)                             # gen_data latch
    jump: In(4)                              # [3] clean jump, [2:0] step position, of the segment ENDING at this point
    point: Out(1)                            # one clock: (index, point_data, point_jump) is final
    index: Out(POINT_BITS)
    point_data: Out(14)
    point_jump: Out(4)
    complete: Out(1)

    def elaborate(self, platform):
        m = Module()
        next_index = Signal(POINT_BITS)
        m.d.sync += self.point.eq(0)
        with m.If(self.restart):
            m.d.sync += next_index.eq(0)
        with m.Elif(self.written):
            m.d.sync += [self.point.eq(1), self.index.eq(next_index), self.point_data.eq(self.data),
                         self.point_jump.eq(self.jump), next_index.eq(next_index + 1)]
            with m.If(next_index == 2 ** POINT_BITS - 1):
                m.d.sync += self.complete.eq(1)
        return m


class Timebase(wiring.Component):
    """One DDS (direct digital synthesis) phase accumulator: steps by phase_inc each clock; index = the top ADDR_BITS of
    the phase. `clear` (an apply command with the restart bit, gen.py) restarts it at 0.
    Burst gate (gen_mode [0] burst, docs/42; caps gen_mod): idle holds the phase at 0 (table point 0, no output mux);
    a start (period counter borrow with `manual` 0, a `trigger` (burst command) with `manual` 1; ignored while running,
    and with count 0) plays exactly `count` carry-outs of the 40-bit add (= full table cycles from phase 0), then the
    phase is 0 again and the gate idle; `stop` (the apply command) returns it to idle and restarts the period count.
    Timing (DAC clock, 8 ns): the carry-out of the 40-bit add (the chain end) feeds one LUT into `zero` (D), the
    `remaining` / `last` clock enable and nothing else; `zero` is a register: in a clock with zero = 1 the index is
    forced to 0 (13-bit mux, registered select, into Source's address register) and the phase loads 0 at the edge.
    So the clock after the final carry plays point 0 exactly (the phase holds the residue there one clock, unseen),
    without a reset mux behind the adder in the carry-out clock. `last` = (remaining == 1), registered with the count."""
    clear: In(1)
    stop: In(1)
    trigger: In(1)
    burst: In(1)
    manual: In(1)
    count: In(16)
    period: In(32)
    phase_inc: In(PHASE_BITS)
    index: Out(ADDR_BITS)

    def elaborate(self, platform):
        m = Module()
        phase = Signal(PHASE_BITS)
        zero = Signal(name="phase_zero")          # 1: index 0 now, phase 0 next clock
        phase_next = Signal(PHASE_BITS + 1)
        m.d.comb += phase_next.eq(phase + self.phase_inc)
        cycle_end = phase_next[PHASE_BITS]        # carry-out: a full table cycle ends with this sample
        m.d.comb += self.index.eq(Mux(zero, 0, phase[-ADDR_BITS:]))
        m.d.sync += phase.eq(Mux(zero, 0, phase_next[:PHASE_BITS]))

        # period counter: free-running down-counter, reload = period - 1 on its borrow (a start every `period` clocks);
        # an apply (stop, one clock later: the reload register holds the new period then) reloads it
        reload = Signal(32, name="burst_reload")
        m.d.sync += reload.eq(self.period - 1)
        per = Signal(32, name="burst_period_count")
        per_next = Signal(33, name="burst_period_next")       # bit 32 = borrow
        m.d.comb += per_next.eq(per - 1)
        stop_d, tick = Signal(name="burst_stop_d"), Signal(name="burst_tick")
        m.d.sync += [stop_d.eq(self.stop), tick.eq(per_next[32] & ~self.stop & ~stop_d),
                     per.eq(Mux(per_next[32] | stop_d, reload, per_next[:32]))]

        # the gate. count flags registered from the setting (stable for >= 1 clock before any start: a new count
        # comes with a stop)
        count_nz, count_one = Signal(name="burst_count_nz"), Signal(name="burst_count_one")
        m.d.sync += [count_nz.eq(self.count != 0), count_one.eq(self.count == 1)]
        running, last, remaining = Signal(name="burst_running"), Signal(name="burst_last"), Signal(16, name="burst_remaining")
        start = Signal(name="burst_start")
        m.d.comb += start.eq(self.burst & ~running & count_nz & ~self.stop & Mux(self.manual, self.trigger, tick))
        with m.If(self.stop | ~self.burst):
            m.d.sync += running.eq(0)
        with m.Elif(start):
            m.d.sync += [running.eq(1), remaining.eq(self.count), last.eq(count_one)]
        with m.Elif(running & cycle_end):
            m.d.sync += [remaining.eq(remaining - 1), last.eq(remaining == 2)]
            with m.If(last):
                m.d.sync += running.eq(0)
        # zero next = clear, or idle next: burst & (stop | not starting from idle | final carry); the carry-out
        # enters one AND-OR at the end (start implies not running)
        zero_early = self.clear | (self.burst & (self.stop | (~start & ~running)))
        m.d.sync += zero.eq(zero_early | (self.burst & running & last & cycle_end))
        return m


class Source(wiring.Component):
    """Wave sample for a table address, SOURCE_LATENCY clocks after the index.
      1024 points with clean-jump info in two BRAM9K (even / odd points: both neighbours in one clock);
      out = p[i] + round_half_up((p[i+1] - p[i]) * weight), weight = fraction / 8, point 1023's upper neighbour = point 0;
      a clean jump (the MCU's rule, mcu/fpgamap gen::point) plays as a step at its position.
      The weight has 9 values (0..8 eighths): |p[i+1] - p[i]| x eighths is the sum of up to three shifted copies, the sign
      is applied after."""
    index: In(ADDR_BITS)
    point: In(1)                             # Points outputs
    point_index: In(POINT_BITS)
    point_data: In(14)
    point_jump: In(4)
    sample: Out(14)

    STEP_LOG2 = 3                            # a table point every 8 addresses

    def elaborate(self, platform):
        m = Module()
        S = self.STEP_LOG2
        IB = ADDR_BITS - S                   # point index bits (10)

        point_word = Cat(self.point_data, self.point_jump[3], self.point_jump[:3])   # {jump info, point}: a BRAM9K word

        # point RAMs, written one clock after the point
        write_word, write_data, write_index = Signal(name="write_word"), Signal(len(point_word), name="write_data"), Signal(IB, name="write_index")
        m.d.sync += [write_word.eq(self.point), write_data.eq(point_word), write_index.eq(self.point_index)]

        # ---- playback. Stage k = k clocks after the index.
        addr_s1 = Signal(ADDR_BITS)
        m.d.sync += addr_s1.eq(self.index)
        index, fraction = addr_s1[S:], addr_s1[:S]
        words = {}
        for parity, raddr in (("even", index[1:] + index[0]), ("odd", index[1:])):   # point i+1 / i of an even i (9-bit
                                             # address: point 1023's upper neighbour wraps to point 0)
            m.submodules["points_" + parity] = ram = block_ram(len(point_word), 2 ** (IB - 1))
            wp, rp = write_port(ram, f"points_{parity}_write"), read_port(ram, f"points_{parity}_read")
            m.d.comb += [wp.addr.eq(write_index[1:]), wp.data.eq(write_data),
                         wp.en.eq(write_word & (write_index[0] == (parity == "odd"))), rp.addr.eq(raddr)]
            words[parity] = rp.data          # stage 2
        odd_index, fraction_s2 = Signal(name="odd_index"), Signal(S, name="fraction_s2")
        m.d.sync += [odd_index.eq(index[0]), fraction_s2.eq(fraction)]
        lower_word = Mux(odd_index, words["odd"], words["even"])
        upper_word = Mux(odd_index, words["even"], words["odd"])

        # stage 3 points, stage 4 |difference|, sign and weight, stage 5 partial products, stages 6 and 7 their sum, stage 8 step,
        # stage 9 sums, stage 10 sample (SOURCE_LATENCY = 10 clocks from the index)
        lower_s3, upper_s3 = Signal(14, name="lower_s3"), Signal(14, name="upper_s3")
        fraction_s3, jump_s3, jump_pos_s3 = Signal(S, name="fraction_s3"), Signal(name="jump_s3"), Signal(S, name="jump_pos_s3")
        m.d.sync += [lower_s3.eq(lower_word[:14]), upper_s3.eq(upper_word[:14]), fraction_s3.eq(fraction_s2),
                     jump_s3.eq(upper_word[14]), jump_pos_s3.eq(upper_word[15:])]
        rise_s3, fall_s3 = Signal(15, name="point_rise"), Signal(14, name="point_fall")
        m.d.comb += [rise_s3.eq(upper_s3 - lower_s3),    # bit 14 = borrow: falling segment
                     fall_s3.eq(lower_s3 - upper_s3)]
        # weight in eighths: the fraction (0..7), or at a clean jump 0 up to its position and 8 (the full step) after it
        after_jump = fraction_s3 > jump_pos_s3
        falling_s4, magnitude_s4 = Signal(name="falling_s4"), Signal(14, name="magnitude_s4")
        eighths_s4 = Signal(4, name="eighths_s4")
        m.d.sync += [falling_s4.eq(rise_s3[14]), magnitude_s4.eq(Mux(rise_s3[14], fall_s3, rise_s3[:14])),
                     eighths_s4.eq(Mux(jump_s3, Cat(C(0, 3), after_jump), fraction_s3))]
        # the lower point and the segment sign ride along each stage up to their use (lower_s8, falling_s7 / _s9)
        lower_s6 = delayed(m, lower_s3, 3, "sync", name="lower", first=4)
        falling_s6 = delayed(m, falling_s4, 2, "sync", name="falling", first=5)

        # |difference| x eighths, one carry chain per clock: stage 5 the partial products x1, x2 and x4 (x8 = the x4 one
        # doubled; eighths is 8 or at most 7, never both), stage 6 x1 + x2, stage 7 the product, 0 .. 8 x 16383
        part1_s5, part2_s5 = Signal(14, name="part1_s5"), Signal(14, name="part2_s5")
        part4_s5, part4_s6 = Signal(15, name="part4_s5"), Signal(15, name="part4_s6")
        sum12_s6, product_s7 = Signal(16, name="sum12_s6"), Signal(17, name="product_s7")
        m.d.sync += [
            part1_s5.eq(Mux(eighths_s4[0], magnitude_s4, 0)), part2_s5.eq(Mux(eighths_s4[1], magnitude_s4, 0)),
            part4_s5.eq(Mux(eighths_s4[3], magnitude_s4 << 1, Mux(eighths_s4[2], magnitude_s4, 0))),
            sum12_s6.eq(part1_s5 + (part2_s5 << 1)), part4_s6.eq(part4_s5),
            product_s7.eq(sum12_s6 + (part4_s6 << 2)),
        ]
        lower_s7, falling_s7 = delayed(m, lower_s6, 1, "sync", "lower", 7), delayed(m, falling_s6, 1, "sync", "falling", 7)
        # table: lower +- the step rounded half up (rising: (product + 4) >> 3, falling: (product + 3) >> 3)
        # = product >> 3 plus a round bit: rising bit 2, falling bit 2 and bits 1:0 != 0
        round_up = product_s7[2] & (~falling_s7 | product_s7[:2].any())
        # stage 8: step size registered
        step_size_s8 = Signal(14, name="step_size_s8")
        m.d.sync += step_size_s8.eq(product_s7[3:] + round_up)
        lower_s8, falling_s8 = delayed(m, lower_s7, 1, "sync", "lower", 8), delayed(m, falling_s7, 1, "sync", "falling", 8)
        # stage 9: add and subtract as two parallel carry chains, then the mux (-step as its own increment chain in
        # front of the adder = two chains in one cycle missed timing on the DAC clock)
        # stage 9 registers both chains, stage 10 muxes (chain -> 2 muxes -> sample took 10.2 ns on the DAC clock)
        table_up_s9, table_down_s9 = Signal(14, name="table_up_s9"), Signal(14, name="table_down_s9")
        m.d.sync += [table_up_s9.eq(lower_s8 + step_size_s8), table_down_s9.eq(lower_s8 - step_size_s8)]
        falling_s9 = delayed(m, falling_s8, 1, "sync", "falling", 9)
        m.d.sync += self.sample.eq(Mux(falling_s9, table_down_s9, table_up_s9))
        return m


class Noise(wiring.Component):
    """Additive noise source (gen_mode noise_lvl, docs/42): a free-running 32-bit LFSR (Galois, x^32 + x^22 + x^2 + x + 1)
    advanced 32 steps per clock (a fixed XOR network: every clock a fresh 32-bit word, successive samples uncorrelated),
    its 4 byte slices summed (0..1020, an Irwin-Hall bell with sigma ~148 codes), centred (- 510) and scaled by
    2^(level - 7) (arithmetic shift right by 7 - level; level 7 = +-510 codes, level 1 = +-8). level 0 = 0 and the
    consumer (gen.py) bypasses the noise path. Stages (registered, no adder chain behind another): LFSR word, pair
    sums, 4-slice sum, centred value, scaled value; no multiplier. Timing: an XOR output bit is a function of up to
    21 state bits (3 LUT levels, register to register)."""
    level: In(3)
    noise: Out(signed(11))                   # registered, -510 .. 510 >> (7 - level)

    TAPS = 0x80200003                        # Galois feedback mask (bits 31, 21, 1, 0)

    @classmethod
    def jump_matrix(cls):
        """the state after 32 Galois steps as one XOR mask over the old state per new bit (exact GF(2) algebra)"""
        rows = [1 << i for i in range(32)]   # bit i of the state = XOR of the old bits in rows[i]
        for _ in range(32):
            old = rows
            rows = [(old[i + 1] if i < 31 else 0) ^ (old[0] if cls.TAPS >> i & 1 else 0) for i in range(32)]
        return rows

    def elaborate(self, platform):
        m = Module()
        state = Signal(32, init=0xACE1_5EED, name="noise_lfsr")      # any non-zero seed
        m.d.sync += state.eq(Cat(*[Cat(*[state[b] for b in range(32) if mask >> b & 1]).xor()
                                   for mask in self.jump_matrix()]))
        pair_a, pair_b = Signal(9, name="noise_pair_a"), Signal(9, name="noise_pair_b")
        m.d.sync += [pair_a.eq(state[0:8] + state[8:16]),
                     pair_b.eq(state[16:24] + state[24:32])]
        total = Signal(10, name="noise_sum")
        m.d.sync += total.eq(pair_a + pair_b)
        centred = Signal(signed(11), name="noise_centred")
        m.d.sync += centred.eq(total - 510)
        with m.Switch(self.level):
            for level in range(1, 8):
                with m.Case(level):
                    m.d.sync += self.noise.eq(centred >> (7 - level))
            with m.Default():
                m.d.sync += self.noise.eq(0)
        return m
