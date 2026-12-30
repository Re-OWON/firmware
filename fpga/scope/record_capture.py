# Record capture: turns the element stream into records in the sample store and hands them to the
# readers (contract: docs/47). It only connects its three parts. The slot manager decides which ring
# is written and who owns it, the record writer writes one record into one ring, and the segment
# table keeps what is known about each finished ring. No register and no gate here: every signal is
# driven by one part or by the port of the same name. Clock domain: core. Verification:
# fpga/scope/verify/record_capture/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import connect, flipped
from amaranth.utils import bits_for

from .iface import POS_BITS, READERS, RING_BITS, SEG_LOG2_MAX, SEG_TIME_BITS, RecordCapturePorts
from .record_writer import RecordWriter
from .segment_table import SegmentTable
from .slot_manager import SlotManager


# settings of the recorder, handed over by the facade and connected to the ports in top.py. Each
# setting is declared once per sink: the register table (rows_*.py) names the field and takes its
# width, sign and place from this struct. `trig_sweep` (row 0x33) has two sinks, this struct and
# TriggerSettings of the trigger block, which also holds its codes (TrigSweep)
class RecorderSettings(data.Struct):
    run: 1
    stop_req: 1
    n: 3                                # 2^n rings, 0 .. SEG_LOG2_MAX
    sequence: 1
    roll: 1
    pre: 15
    post: 15
    trig_sweep: 2
    seg_sel: 4


# status of the recorder, read by the facade: the fields of the read rows, then the one-clock event
# pulse
class RecorderStatus(data.Struct):
    stopped: 1
    done_any: 1
    seg_count: 5
    seg_time: 40
    record_done: 1


# regmap_scan.py reads the structs from the source text and takes plain numbers only. They have to
# be the widths of the ports
settings_layout, status_layout = data.Layout.cast(RecorderSettings), data.Layout.cast(RecorderStatus)
assert settings_layout["n"].width == bits_for(SEG_LOG2_MAX) and settings_layout["seg_sel"].width == RING_BITS
assert settings_layout["pre"].width == settings_layout["post"].width == POS_BITS
assert status_layout["seg_count"].width == bits_for(2 ** SEG_LOG2_MAX) and status_layout["seg_time"].width == SEG_TIME_BITS


class RecordCapture(wiring.Component):
    def __init__(self):
        super().__init__(RecordCapturePorts)

    def elaborate(self, platform):
        m = Module()
        m.submodules.manager = manager = SlotManager()
        m.submodules.writer = writer = RecordWriter()
        m.submodules.table = table = SegmentTable()

        # between the parts
        connect(m, manager.writer, writer.control)
        connect(m, writer.progress, manager.progress, table.progress)
        connect(m, manager.table, table.access)
        m.d.comb += [
            table.finish.eq(manager.writer.finish), table.ring.eq(manager.writer.ring),
            table.seg_count.eq(manager.seg_count),
        ]

        # settings and commands
        m.d.comb += [
            manager.run.eq(self.run), manager.stop_req.eq(self.stop_req), manager.restart.eq(self.restart),
            manager.mode.eq(self.mode), manager.single_sweep.eq(self.single_sweep), writer.lengths.eq(self.lengths),
            manager.seg_sel.eq(self.seg_sel), table.seg_sel.eq(self.seg_sel),
        ]

        # streams and readers
        connect(m, flipped(self.rec), writer.rec)
        connect(m, flipped(self.trig), writer.trig)
        connect(m, writer.store_wr, flipped(self.store_wr))
        for name in READERS:
            connect(m, flipped(getattr(self, f"take_{name}")), getattr(manager, f"take_{name}"))

        # status
        m.d.comb += [
            self.stopped.eq(manager.stopped), self.done_any.eq(manager.done_any), self.seg_count.eq(manager.seg_count),
            self.record_done.eq(manager.record_done), self.seg_time.eq(table.seg_time),
        ]

        # for test benches
        m.d.comb += [
            self.trace.finish.eq(manager.writer.finish), self.trace.index.eq(writer.trace),
            self.trace.record.extent.eq(writer.progress.extent), self.trace.record.n.eq(manager.writer.mode.n),
            self.trace.record.ring.eq(manager.writer.ring),
        ]
        return m
