# Segment table: what is known about each finished ring of the sample store, one entry per ring
# (contract: docs/47 sections 4.2 and 6). Clock domain: core. Two LUT RAMs of 16 entries, because
# their reads must not take a clock (rd_extent) or feed a register directly (seg_time). There is no
# valid bit here: the slot manager reads only finished rings, and seg_time is 0 for a ring that
# seg_count does not include. Verification: fpga/verify/slot_manager/.
from amaranth.hdl import *
from amaranth.lib import wiring

from .eg4 import lut_ram, read_port, write_port
from .iface import RING_BITS, SEG_TIME_BITS, RecordExtent, SegmentTablePorts


class SegmentTable(wiring.Component):
    def __init__(self):
        super().__init__(SegmentTablePorts)

    def elaborate(self, platform):
        m = Module()
        rings = 2 ** RING_BITS

        # record information: written at the end of a record, read in the clock of the address
        m.submodules.extents = extents = lut_ram(RecordExtent, rings)
        extent_wr = write_port(extents, "extent_wr")
        extent_rd = read_port(extents, "extent_rd", domain="comb")
        m.d.comb += [
            extent_wr.en.eq(self.finish), extent_wr.addr.eq(self.ring), extent_wr.data.eq(self.progress.extent),
            extent_rd.addr.eq(self.access.rd_ring), self.access.rd_extent.eq(extent_rd.data),
        ]

        # segment time: clocks since the last event of ring 0. An entry is written at the event
        # itself, so the time needs no second register. The ring in flight is never one that
        # seg_count includes: the entry shows only after the finish, and a dropped record leaves
        # nothing behind that can be read
        elapsed = Signal(SEG_TIME_BITS)
        m.d.sync += elapsed.eq(elapsed + 1)
        with m.If(self.progress.event & (self.ring == 0)):
            # the value of the next clock, which is one clock after the event
            m.d.sync += elapsed.eq(1)

        m.submodules.times = times = lut_ram(SEG_TIME_BITS, rings)
        time_wr = write_port(times, "time_wr")
        time_rd = read_port(times, "time_rd", domain="comb")
        m.d.comb += [
            time_wr.en.eq(self.progress.event), time_wr.addr.eq(self.ring), time_wr.data.eq(elapsed),
            time_rd.addr.eq(self.seg_sel),
        ]
        m.d.sync += self.seg_time.eq(time_rd.data)
        with m.If((self.seg_sel == 0) | (self.seg_sel >= self.seg_count)):
            # ring 0 is the zero of the time: its entry is not used
            m.d.sync += self.seg_time.eq(0)
        return m
