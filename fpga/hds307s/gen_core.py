# Generator core (design docs/29-generator-design, block spec docs/42), used by gen.py (the bus side):
#
#   cmd_gen_restart, gen_data / gen_jump stream words (gen.py) --> Points (point address counter)
#   phase_inc --------------------------> Timebase: ONE phase accumulator --> index
#   index + points ---------------------> Source: table (1024 points + jump info, 2 BRAM9K), interpolation in one MULT18
#   noise_lvl --------------------------> Noise: pseudo-random numbers, added to the wave by gen.py
# The MCU uploads 1024 points + clean-jump info (the jump rule is the MCU's: mcu/fpgamap gen::point). The generator
# plays the uploaded table only (the MCU uploads every shape, docs/46 §4 / §5): no wave types (square / pulse edge
# segments, DC), no square dwell holds, no power-up test sawtooth; before the first full upload the output is the mid
# code (gen.py). Verification: fpga/verify/gen/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out
from .eg4 import block_ram, mult18, read_port, write_port
from .cdc import delayed

ADDR_BITS = 13                           # table address = phase index: 1024 points x 8 interpolation steps
POINT_BITS = ADDR_BITS - 3               # point address 0..1023 (cmd_gen_restart sets it to 0)
PHASE_BITS = 40                          # phase accumulator: f x 2^40 / 125 MHz, step 114 uHz (docs/46, registers 0x84-0x86)
MID_SCALE = 0x2000                       # 14-bit DAC mid code


class Points(wiring.Component):
    """The table upload (docs/46): the MCU writes 1024 points + their clean-jump info (mcu/fpgamap gen::point).
    restart (cmd_gen_restart) sets the point address to 0;
    a jump word (gen_jump) waits for the next point and belongs to that one only;
    each written point (gen_data) goes to the table with its jump word at the address, then address + 1 (wraps).
    No busy state: a point written after the table is complete overwrites at the address.
    complete = point 1023 written since power-up (the output gate: until then the mid code, gen.py)."""
    restart: In(1)
    point_written: In(1)                     # `data` is a point ...
    jump_written: In(1)                      # ... or a jump word
    data: In(14)
    write: Out(1)                            # table write port: one clock per point
    index: Out(POINT_BITS)
    word: Out(18)                            # [13:0] point; of the segment ENDING at this point: [14] clean jump, [17:15] step position
    complete: Out(1)

    def elaborate(self, platform):
        m = Module()
        next_index = Signal(POINT_BITS)
        next_jump = Signal(4)                # [3] clean jump, [2:0] step position
        m.d.sync += self.write.eq(self.point_written)
        with m.If(self.restart):
            m.d.sync += next_index.eq(0)
        with m.Elif(self.point_written):
            m.d.sync += [self.index.eq(next_index), self.word.eq(Cat(self.data, next_jump[3], next_jump[:3])),
                         next_index.eq(next_index + 1), next_jump.eq(0)]
            with m.If(next_index == 2 ** POINT_BITS - 1):
                m.d.sync += self.complete.eq(1)
        with m.Elif(self.jump_written):
            m.d.sync += next_jump.eq(self.data[:4])
        return m


class Timebase(wiring.Component):
    """One DDS (direct digital synthesis) phase accumulator: steps by phase_inc each clock; index = the top ADDR_BITS of
    the phase. `clear` (an apply command with the restart bit, gen.py) restarts it at 0.
    Burst gate (gen_mode [0] burst, docs/42; caps gen_mod): idle holds the phase at 0 (table point 0, no output mux);
    a start (period counter borrow with `manual` 0, a `trigger` (burst command) with `manual` 1; ignored while running,
    and with count 0) plays exactly `count` carry-outs of the 40-bit add (= full table cycles from phase 0), then the
    phase is 0 again and the gate idle; `stop` (the apply command) returns it to idle and restarts the period count.
    Timing (one clock of 8 ns): the carry-out of the 40-bit add (the chain end) feeds one LUT into `zero` (D), the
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
    reload: In(32)                           # period count start value = the clocks between two starts - 1 (the MCU writes it, docs/46)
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

        # period counter: free-running down-counter, reloaded with `reload` on its borrow: a start every reload + 1 clocks
        # (reload 0 = every clock). An apply (stop, one clock later: the live reload value has changed then) reloads it
        per = Signal(32, name="burst_period_count")
        per_next = Signal(33, name="burst_period_next")       # bit 32 = borrow
        m.d.comb += per_next.eq(per - 1)
        stop_d, tick = Signal(name="burst_stop_d"), Signal(name="burst_tick")
        m.d.sync += [stop_d.eq(self.stop), tick.eq(per_next[32] & ~self.stop & ~stop_d),
                     per.eq(Mux(per_next[32] | stop_d, self.reload, per_next[:32]))]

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
    """Wave sample for a table address, 8 clocks after the index.
      1024 points with clean-jump info in two BRAM9K (even / odd points: both neighbours in one clock);
      out = p[i] + round_half_up((p[i+1] - p[i]) * weight), weight = fraction / 8, point 1023's upper neighbour = point 0;
      a clean jump (the MCU's rule, mcu/fpgamap gen::point) plays as a step at its position: weight 0 up to it, 1 after it.
      The signed difference x the weight in eighths (0..8) is one MULT18. Registers stand on both sides of it and of each
      adder."""
    index: In(ADDR_BITS)
    write: In(1)                             # table write port (Points)
    write_index: In(POINT_BITS)
    write_word: In(18)
    sample: Out(14)

    STEP_LOG2 = 3                            # a table point every 8 addresses

    def elaborate(self, platform):
        m = Module()
        S = self.STEP_LOG2
        IB = ADDR_BITS - S                   # point index bits (10)

        # Stage k = k clocks after the index.
        addr_s1 = Signal(ADDR_BITS)
        m.d.sync += addr_s1.eq(self.index)
        index, fraction = addr_s1[S:], addr_s1[:S]
        # A write and a read of one address in the same clock: the point is stored, but the word read in that clock is
        # undefined. block_ram asks yosys for no bypass (no_rw_check), and the EG4 cell promises nothing for its two ports
        # (the simulation cell returns the old word). An upload while the generator plays is no supported use: the
        # firmware applies gen_on 0 first, so the output is the mid code whatever is read
        words = {}
        for parity, raddr in (("even", index[1:] + index[0]), ("odd", index[1:])):   # point i+1 / i of an even i (9-bit
                                             # address: point 1023's upper neighbour wraps to point 0)
            m.submodules["points_" + parity] = ram = block_ram(len(self.write_word), 2 ** (IB - 1))
            wp, rp = write_port(ram, f"points_{parity}_write"), read_port(ram, f"points_{parity}_read")
            m.d.comb += [wp.addr.eq(self.write_index[1:]), wp.data.eq(self.write_word),
                         wp.en.eq(self.write & (self.write_index[0] == (parity == "odd"))), rp.addr.eq(raddr)]
            words[parity] = rp.data          # stage 2
        odd_index, fraction_s2 = Signal(name="odd_index"), Signal(S, name="fraction_s2")
        m.d.sync += [odd_index.eq(index[0]), fraction_s2.eq(fraction)]
        lower_word = Mux(odd_index, words["odd"], words["even"])
        upper_word = Mux(odd_index, words["even"], words["odd"])

        # stage 3: the two points and the jump word of the segment
        lower_s3, upper_s3 = Signal(14, name="lower_s3"), Signal(14, name="upper_s3")
        fraction_s3, jump_s3, jump_pos_s3 = Signal(S, name="fraction_s3"), Signal(name="jump_s3"), Signal(S, name="jump_pos_s3")
        m.d.sync += [lower_s3.eq(lower_word[:14]), upper_s3.eq(upper_word[:14]), fraction_s3.eq(fraction_s2),
                     jump_s3.eq(upper_word[14]), jump_pos_s3.eq(upper_word[15:])]
        # stage 4: the signed difference and its weight in eighths: the fraction (0..7), at a clean jump 0 or 8
        rise_s4, eighths_s4 = Signal(signed(15), name="rise_s4"), Signal(4, name="eighths_s4")
        after_jump = fraction_s3 > jump_pos_s3
        m.d.sync += [rise_s4.eq(upper_s3 - lower_s3), eighths_s4.eq(Mux(jump_s3, Cat(C(0, 3), after_jump), fraction_s3))]
        # stages 5 and 6 (registers inside the MULT18), stage 7: the product, -8 x 16383 .. 8 x 16383, without its bits 1:0;
        # stage 8 needs it modulo 2^15 only
        product_s6 = mult18(m, "step_mult", Cat(rise_s4, rise_s4[14].replicate(3)), Cat(eighths_s4, C(0, 14)), signed=True)
        product_s7 = Signal(15, name="product_s7")
        m.d.sync += product_s7.eq(product_s6[2:17])
        lower_s7 = delayed(m, lower_s3, 4, "sync", name="lower", first=4)
        # stage 8: lower + ((product + 4) >> 3), which rounds the wave value half up on rising and falling segments alike.
        # One carry chain: twice the lower point + 1 + product / 4, then half of it. The sum lies between the two points
        # (twice their values: 0 .. 32767), so 15 bits hold it and the sign of the product is not needed
        doubled = Signal(15, name="sample_x2")
        m.d.comb += doubled.eq(Cat(C(1, 1), lower_s7) + product_s7)
        m.d.sync += self.sample.eq(doubled[1:15])
        return m


class Noise(wiring.Component):
    """Additive noise source (gen_mode noise_lvl, docs/42). A free-running bit sequence b[n] = b[n - 47] ^ b[n - 65], 32 new
    bits per clock. Both distances are longer than a word, so a new bit is the XOR of two register bits.
    The characteristic polynomial x^65 + x^18 + 1 is primitive (fpga/verify/gen/arith_check.py proves it): the sequence
    repeats after 2^65 - 1 words (9000 years), and over a period every 32-bit word comes equally often (the word 0 once less).
    The 4 bytes of a word are summed (0..1020, an Irwin-Hall bell with sigma 148 codes), centred (- 510) and scaled by
    2^(level - 7) (arithmetic shift right by 7 - level; level 7 = +-510 codes, level 1 = +-8). Level 0 = 0,
    from the first clock after the level on. Stages (registered, no adder chain behind another): word, pair
    sums, 4-byte sum, centred value, scaled value; no multiplier."""
    level: In(3)
    noise: Out(signed(11))                   # registered, -510 .. 510 >> (7 - level)

    ORDER, TAP, WORD = 65, 18, 32            # x^ORDER + x^TAP + 1, new bits per clock
    SEED = 0x1_243F_6A88_85A3_08D3           # any mixed pattern that is not 0 (here the fraction of pi)

    def elaborate(self, platform):
        m = Module()
        assert self.TAP + self.WORD <= self.ORDER, "a new bit must not depend on a bit of its own word"
        history = Signal(self.ORDER, init=self.SEED, name="noise_history")       # bit 0 = the oldest
        m.d.sync += history.eq(Cat(history[self.WORD:], history[:self.WORD] ^ history[self.TAP:self.TAP + self.WORD]))
        word = history[-self.WORD:]
        pair_a, pair_b = Signal(9, name="noise_pair_a"), Signal(9, name="noise_pair_b")
        m.d.sync += [pair_a.eq(word[0:8] + word[8:16]),
                     pair_b.eq(word[16:24] + word[24:32])]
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
