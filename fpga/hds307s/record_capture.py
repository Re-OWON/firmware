# Record capture: turns the element stream into records in the sample store and hands them to the readers (contract:
# docs/47). It only connects its three parts. The slot manager decides which ring is written and who owns it, the record
# writer writes one record into one ring, and the segment table keeps what is known about each finished ring.
# No register and no gate here: every signal is driven by one part or by the port of the same name.
# Clock domain: core. Verification: fpga/verify/record_capture/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import connect, flipped

from .iface import READERS, RecordCapturePorts
from .record_writer import RecordWriter
from .segment_table import SegmentTable
from .slot_manager import SlotManager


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
