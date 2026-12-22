"""Stimulus and expected outputs of tb_replay.v for one block of the recorder, made by the record model (docs/47, sections 10
and 10.6).

    python3 replay.py BLOCK DIR         BLOCK = record_writer or record_capture

DIR/<row>.<n>.vec    the vectors of the model
DIR/bench.txt        one line per clock:  row clock INPUTS EXPECTED
DIR/ports.vh         how the bits of INPUTS and EXPECTED go to the ports of the block, made from its signature in iface.py

The rows are all vector rows of selftest.py and the rows below. These drive the model where the others do not reach a
block; the comment of each names the rule it is for. A row starts at clock 0 with the power-up state. INPUTS and EXPECTED
are one hexadecimal number each, every signal in whole digits. An undefined digit of an input gets a random value, one of
an output is written as z = not compared.
The last line printed is `RESULT checks=<n>`: the checks of the undamaged run, the number for checks.tsv.
"""
import os
import random
import sys

sys.path[:0] = [os.path.join(os.path.dirname(os.path.abspath(__file__)), *path) for path in ((), ("..", ".."))]
import selftest
from amaranth.hdl import Shape
from amaranth.lib import data
from amaranth.lib.wiring import In
from hds307s.iface import READERS, RecordCapturePorts, RecordWriterPorts
from record_model import DUAL, HOST, IDX_MASK, LIVE, NEXT, PEAK, SINGLE, SINGLE_SWEEP, TRIG_AHEAD, TRIG_LATENCY, Rules, capacity

# block: (its signature, the instance of the record writer in the bench)
BLOCKS = {"record_writer": (RecordWriterPorts, "dut"), "record_capture": (RecordCapturePorts, "dut.writer")}
# the blocks with a store write at their ports: the rule "no `we` into a ring that a reader owns" (owned_ring_rule) watches them
OWNED_RING = ("record_capture",)
# the names of the vector files for the signals that have another name at the port of a block
WRITER_CONTROL = {f"control.{name}": f"writer.{name}" for name in ("start", "drop", "finish", "stop", "ring", "mode")}
TRACE = {"trace.finish": "writer.finish", "trace.index": "trace", "trace.record.extent": "progress.extent",
         "trace.record.n": "writer.mode",                       # the lowest field of RecordMode
         "trace.record.ring": "writer.ring"}
COLUMNS = WRITER_CONTROL | TRACE
# these stand still from one start to the next, also while they are undefined: one random value per row, not per clock
STEADY = ("writer.ring", "writer.mode")


def bench(**settings):
    return selftest.Bench(Rules(), run=True, **settings)


def full_ring():
    """section 3: PRE also ends when the ring is full; then `start` is the next write position. Section 2: ring size and
    base for every n, in 2 and in 4 byte elements. The records run over the end of their ring"""
    for n, fmt in ((0, DUAL), (0, PEAK), (1, PEAK), (2, PEAK), (3, DUAL), (3, PEAK), (4, SINGLE), (4, PEAK)):
        b = bench(n=n, sequence=n > 1, fmt=fmt, pre=capacity(n, fmt) - 1, post=20, wait=12, idx=IDX_MASK - 500)
        b.finished(1, 40000)
        if n > 1:                       # a ring with another number
            b.set.pre = 10
            b.finished(3)


def arm_limit():
    """section 3: armed with pre + TRIG_LATENCY elements, or with a full ring; both meet at the same element for 0"""
    size = capacity(4, PEAK)
    for more in (-1, 0, 1):
        bench(n=4, sequence=True, fmt=PEAK, pre=size - TRIG_LATENCY + more, post=8, wait=0).finished(1)


def small_post():
    """section 3: at or past the end. Each `post` around each distance of the event, with and without an element in the
    clock of the event"""
    for period in (1, 2, 3):
        b = bench(pre=4, post=0, period=period, fmt=SINGLE, lane=1)
        count = 0
        for behind in range(0 if period == 1 else -TRIG_AHEAD, TRIG_LATENCY + 1):
            for post in range(TRIG_LATENCY + 3):
                for wait in range(period):
                    b.behind, b.set.post, b.wait = behind, post, wait
                    count += 1
                    b.finished(count)


def meet_event():
    """section 4.2: drop and stop win over the event and the element of their clock. Section 3: change of the format. Each
    command and a new format in every clock from the first arm to the end of the record, in each mode"""
    for mode in (dict(n=1), dict(n=0), dict(n=1, sequence=True), dict(n=0, roll=True)):
        for period, behind in ((1, 2), (2, -TRIG_AHEAD)):
            for command in ("stop", "run", "arm", "fmt"):
                for delay in range(16):
                    b = bench(pre=4, post=6, wait=4, period=period, behind=behind, lane=1, **mode)
                    if b.set.roll:
                        b.until(lambda: b.rec.live, 200, "live")
                    else:
                        b.until(lambda: b.out.arm, 200, "armed")
                    b.run(delay)
                    if command == "stop":
                        b.set.stop = True
                    elif command == "run":
                        b.set.run = False
                    elif command == "fmt":
                        b.fmt = PEAK
                    b.step(arm=command == "arm")
                    b.run(20)


def roll_ring():
    """section 2: a roll record goes round its ring for ever and is never armed. Section 4.2: a frozen one looks at no
    element, also not at the format"""
    for n in (0, 1):
        b = bench(n=n, roll=True, fmt=PEAK, pre=0, post=6)
        b.run(capacity(n, PEAK) + 100)
        b.set.stop = True
        b.run(20)
        b.fmt = DUAL
        b.run(20)


def index_wrap():
    """section 1: idx is modulo 2^17. The wrap at each place of a record, also between trigger element and event"""
    for distance in range(40, 90):
        bench(pre=8, post=10, wait=2, behind=TRIG_LATENCY, idx=IDX_MASK - distance).finished(1)


def both_rings_owned():
    """section 4, START: each reader owns one of the two rings, so no record begins although elements come.
    The host gives the first record back and asks again, so it waits for the second one, which lies in the other ring. Its
    lines are driven by hand"""
    b = bench(pre=3000, post=10, xy_on=True)
    b.step(toggle=True)
    b.until(lambda: b.out.arm, 4000, "first record armed")
    b.set.pre = 10
    b.finished(1, 300)
    port = b.m.ports[HOST]
    port.want, port.kind = True, NEXT
    b.until(lambda: port.grant, 10, "the host has the first record")
    port.want = False
    b.run(3)
    port.want = True
    b.finished(2, 300)
    b.run(50)
    selftest.check(b.xy.state == "READ" and b.rec.state == "IDLE" and len(b.rec.log) == 2, "no record while both rings are owned")


def single_hold():
    """section 4, FINISH: the recorder holds after one record in SINGLE, until the next restart"""
    b = bench(pre=10, post=10, sweep=SINGLE_SWEEP)
    b.finished(1)
    b.run(200)
    selftest.check(b.out.stopped and len(b.rec.log) == 1, "one record")
    b.step(arm=True)
    b.finished(2)


def stopped_roll_live():
    """section 4, LIVE: a stop request freezes a roll record, and a reader still takes it as LIVE (progress.live stays 1). The
    frozen record is not written while the reader has it; `arm` ends it, the reader lets it go and stops asking. Each ring
    layout, deep (n 0) and two slots (n 1), with the stop in the clock of the first element and 40 elements later; at the end
    the stop request falls, which starts a new record. The lines of the reader are driven by hand"""
    for n in (0, 1):
        for elements in (0, 40):
            b = bench(n=n, roll=True, fmt=PEAK, pre=0, post=6)
            b.until(lambda: b.rec.live, 300, "the roll record is live")
            b.run(elements)
            b.set.stop = True
            b.run(20)
            port = b.m.ports[HOST]
            port.want, port.kind = True, LIVE
            b.until(lambda: port.grant, 10, "the frozen record")
            b.run(40)                                           # the owner of the ring and a frozen record: no write
            port.want = False
            b.step(arm=True)
            b.run(20)
            b.set.stop = False
            b.run(30)


ROWS = (both_rings_owned, single_hold, stopped_roll_live, full_ring, arm_limit, small_post, meet_event, roll_ring, index_wrap)


def width(shape):
    return Shape.cast(shape).width


def leaves(name, shape):
    """[(name, first bit, width)] of the values that the bench compares one by one: the fields of a structure"""
    if not isinstance(shape, data.StructLayout):
        return [(name, 0, width(shape))]
    return [(leaf, field.offset + first, bits) for key, field in shape
            for leaf, first, bits in leaves(f"{name}.{key}", field.shape)]


class Side:
    """the inputs or the outputs of the block: which columns of a vector file they are and where their bits lie in the one
    number of a line. The first signal has the lowest digits"""

    def __init__(self, bus):
        self.bus, self.digits = bus, 0
        self.columns = []               # (column, digits taken from it)
        self.hookup = []                # port connections of the block
        self.fields = []                # (name, first bit in the number, width)

    def add(self, path, shape):
        name = ".".join(path)
        parts = [(name, shape)]
        if name == "trace.record":      # no column of its own: put together from three
            parts = [(f"{name}.{key}", field.shape) for key, field in shape]
        slices = []
        for part, part_shape in parts:
            first = 4 * self.digits
            slices.append(f"{self.bus}[{first} +: {width(part_shape)}]")
            self.fields += [(leaf, first + bit, bits) for leaf, bit, bits in leaves(part, part_shape)]
            count = (width(part_shape) + 3) // 4
            self.columns.append((COLUMNS.get(part, part), count))
            self.digits += count
        self.hookup.append(f".{'__'.join(path)}({{{', '.join(reversed(slices))}}})")


def ports(block):
    """(inputs, outputs) of the block"""
    signature, _ = BLOCKS[block]
    inputs, outputs = Side("in"), Side("out")
    for path, member, _ in signature.flatten(signature.create()):
        (inputs if member.flow == In else outputs).add(path, member.shape)
    return inputs, outputs


def ports_header(block, inputs, outputs):
    """ports.vh"""
    checks = [f'check({number}, "{name}", out[{first} +: {bits}], want[{first} +: {bits}]);'
              for number, (name, first, bits) in enumerate(outputs.fields)]
    lines = [f"// made by fpga/verify/model/replay.py {block}", f"`define IN_BITS {4 * inputs.digits}",
             f"`define OUT_BITS {4 * outputs.digits}", f"`define FIELDS {len(checks)}",
             rules_header(block),
             f"`define DUT {block} dut(.clk(clk), .rst(rst), \\\n  " + ", \\\n  ".join(inputs.hookup + outputs.hookup) + ");",
             "`define CHECKS \\\n  " + " \\\n  ".join(checks)]
    return "\n".join(lines) + "\n"


def rules_header(block):
    """the checkers of recorder/port_rules.v on the signals inside the block: `RULES = their instances and error counts,
    `RULE_ERRORS = the sum of the counts"""
    writer = BLOCKS[block][1]
    counts = ["rule_errors_writer"]
    wires = ["wire [31:0] rule_errors_writer;"]
    instances = [f"port_rules rules(.clk(clk), .rst(rst), .start({writer}.control__start), .drop({writer}.control__drop), "
                 f".finish({writer}.control__finish), .ring({writer}.control__ring), .mode({writer}.control__mode), "
                 f".busy({writer}.progress__busy), .ended({writer}.progress__ended), .extent({writer}.progress__extent), "
                 f".errors(rule_errors_writer));"]
    if block in OWNED_RING:
        for reader in READERS:
            wires.append(f"wire [31:0] rule_errors_{reader};")
            counts.append(f"rule_errors_{reader}")
            instances.append(f"owned_ring_rule own_{reader}(.clk(clk), .rst(rst), .want(dut.take_{reader}__want), "
                             f".kind(dut.take_{reader}__kind), .done(dut.take_{reader}__done), "
                             f".record(dut.take_{reader}__record), .start({writer}.control__start), .we(dut.store_wr__we), "
                             f".addr(dut.store_wr__addr), .errors(rule_errors_{reader}));")
    return ("`define RULES \\\n  " + " \\\n  ".join(wires + instances) + "\n`define RULE_ERRORS (" + " + ".join(counts) + ")")


def bench_lines(path, inputs, outputs, rnd):
    """(lines of bench.txt, number of checks) of one vector file"""
    row = os.path.basename(path)[:-len(".vec")]
    first_digits = [first // 4 for _, first, _ in outputs.fields]
    lines, checks = [], 1                                       # 1: the port rules at the end of the row
    with open(path) as f:
        names = f.readline().split()
        sources, targets = ([(names.index(column), digits) for column, digits in side.columns] for side in (inputs, outputs))
        steady = {names.index(column): rnd.choice("0123456789abcdef") for column in STEADY}
        for line in f:
            values = line.split()
            drive = "".join("".join(rnd.choice(steady.get(i, "0123456789abcdef")) if d == "x" else d
                                    for d in values[i][-digits:]) for i, digits in reversed(sources))
            expect = "".join(values[i][-digits:] for i, digits in reversed(targets)).replace("x", "z")
            lines.append(f"{row} {values[0]} {drive} {expect}\n")
            # a field whose lowest bit is undefined is not compared; one more: no output follows an input
            checks += 1 + sum(expect[-1 - digit] != "z" for digit in first_digits)
    return lines, checks


def main():
    if len(sys.argv) != 3 or sys.argv[1] not in BLOCKS:
        print(__doc__)
        return 2
    block, folder = sys.argv[1:]
    if os.path.isdir(folder) and os.listdir(folder):
        print(f"{folder} is not empty")                         # the files of an older run would be read, too
        return 2
    selftest.PORT_RUNS.update({f"writer_{row.__name__}": row for row in ROWS})
    if selftest.write_vectors(folder, []):
        return 2
    inputs, outputs = ports(block)
    with open(os.path.join(folder, "ports.vh"), "w") as out:
        out.write(ports_header(block, inputs, outputs))
    rnd, total = random.Random(1), 0
    files = sorted(name for name in os.listdir(folder) if name.endswith(".vec"))
    with open(os.path.join(folder, "bench.txt"), "w") as out:
        for name in files:
            lines, checks = bench_lines(os.path.join(folder, name), inputs, outputs, rnd)
            out.writelines(lines)
            total += checks
    print(f"RESULT checks={total}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
