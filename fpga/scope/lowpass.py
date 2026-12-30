# Acquisition low-pass (spec docs/32), used by frontend.py: two cascaded moving sums ("boxcars") of
# 2^k samples each, k = log2_samples 1..4 (5..7 = 4); k = 0 passes the samples through without a
# clock of delay. single = 0: two channels, each lane filtered on its own at 125 MSa/s. single = 1:
# both lanes carry one channel at 250 MSa/s in the order lane 0, lane 1, lane 0, ..; the sums run
# over that merged sequence. Latency: LATENCY clocks, then the group delay of L - 1 samples
# (L = 2^k); a new k or mode is settled after 2 + LATENCY + 2 L clocks. Arithmetic: see LowPass.
# Clock domain: sync. Verification: fpga/scope/verify/frontend/ (tb_lowpass.v).
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from common.eg4 import lut_ram, read_port, write_port

# A sum of 2^k samples = k stages; the stage with distance d adds the sample d samples back to the
# running value. The stages with d >= 2^k add the value to itself instead, so every k has the same
# gain of 16 and needs no output shifter. Longest distance first: the deepest delay lines then hold
# the narrowest values.
DISTANCES = (8, 4, 2, 1)
LATENCY = 2 * len(DISTANCES)        # one register per stage
MAX_LENGTH = 1 << len(DISTANCES)    # longest boxcar: 2^k samples at k = 4 (k = 5..7 = 4)
# settling: 2 setting registers, the stage registers, two boxcars (see the module header)
SETTLE_CLOCKS = 2 + LATENCY + 2 * MAX_LENGTH
RAM_DEPTH = 16                      # delay lines of 4 and 8 clocks: LUT RAM of its native depth


# Arithmetic (L = 2^k, x = input, S1 = sum of the last L x):
#   u = (4 S1 + 2 L) >> k        first boxcar in units of 1/4 code, plus 1/2 code for the rounding
#                                of the output
#   out = (sum of the last L u) >> (k + 2)
class LowPass(wiring.Component):
    def __init__(self):
        super().__init__({
            "log2_samples": In(3),
            "single": In(1),
            "sample": In(signed(8)).array(2),
            "filtered": Out(signed(8)).array(2),
        })

    def elaborate(self, platform):
        m = Module()
        # settings: registered, then decoded into registers
        log2_samples = Signal(3)
        single_in = Signal()
        enable = Signal()
        single = Signal()
        # bit i: the stage with distance 2^i adds an older sample
        adds = Signal(len(DISTANCES))
        m.d.sync += [
            log2_samples.eq(self.log2_samples),
            single_in.eq(self.single),
            enable.eq(log2_samples != 0),
            single.eq(single_in),
            adds.eq(Cat(log2_samples > i for i in range(len(DISTANCES)))),
        ]

        # one write pointer and one read pointer per distance, shared by all LUT RAM delay lines. In
        # single mode a distance of d samples is d / 2 clocks.
        write_ptr = Signal(range(RAM_DEPTH))
        m.d.sync += write_ptr.eq(write_ptr + 1)
        read_ptr = {}
        for distance in DISTANCES[:-2]:     # the distances 2 and 1 are registers (`older`)
            read_ptr[distance] = Signal(range(RAM_DEPTH), name=f"read_ptr_{distance}")
            # + 1: this register is one clock behind the write pointer it starts from
            m.d.sync += read_ptr[distance].eq(
                write_ptr + Mux(single, RAM_DEPTH + 1 - distance // 2, RAM_DEPTH + 1 - distance))

        def older(name, lanes, distance):
            """the two lanes `distance` samples back"""
            if distance in read_ptr:
                found = []
                for lane, value in enumerate(lanes):
                    line = lut_ram(value.shape(), RAM_DEPTH)
                    m.submodules[f"{name}_line{lane}"] = line
                    write = write_port(line, f"{name}_line{lane}_write")
                    read = read_port(line, f"{name}_line{lane}_read", domain="comb")
                    m.d.comb += [write.en.eq(1), write.addr.eq(write_ptr), write.data.eq(value),
                                 read.addr.eq(read_ptr[distance])]
                    found.append(read.data)
                return found
            back1 = [Signal(value.shape(), name=f"{name}_back1_{lane}") for lane, value in enumerate(lanes)]
            m.d.sync += [back1[lane].eq(value) for lane, value in enumerate(lanes)]
            if distance == 1:
                # single mode: before lane 0 comes lane 1 of the last clock, before lane 1 comes
                # lane 0 of this clock
                return [Mux(single, back1[1], back1[0]), Mux(single, lanes[0], back1[1])]
            back2 = [Signal(value.shape(), name=f"{name}_back2_{lane}") for lane, value in enumerate(lanes)]
            m.d.sync += [back2[lane].eq(back1[lane]) for lane in range(2)]
            return [Mux(single, back1[lane], back2[lane]) for lane in range(2)]

        def boxcar(name, lanes):
            """16 x the mean of the last 2^k samples of `lanes`, 4 bits wider than the input"""
            for distance in DISTANCES:
                past = older(f"{name}_{distance}", lanes, distance)
                sums = []
                for lane, value in enumerate(lanes):
                    total = Signal(signed(len(value) + 1), name=f"{name}_{distance}_sum{lane}")
                    m.d.sync += total.eq(value + Mux(adds[distance.bit_length() - 1], past[lane], value))
                    sums.append(total)
                lanes = sums
            return lanes

        # input 2 x + 1: units of 1/2 code, plus 1/2 code. First sums: 13 bits in units of 1/32
        # code, cut to 1/4 code. Second sums: 14 bits in units of 1/64 code.
        doubled = [Cat(Const(1, 1), self.sample[lane]).as_signed() for lane in range(2)]
        first = boxcar("first", doubled)
        second = boxcar("second", [total[3:].as_signed() for total in first])
        for lane in range(2):
            m.d.comb += self.filtered[lane].eq(Mux(enable, second[lane][6:].as_signed(), self.sample[lane]))
        return m
