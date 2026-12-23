"""Port values of the recorder's parts, one line per clock, written while record_model.py runs (`fpga/verify/model/README.md`, "Port values of each clock").

    python3 selftest.py --vectors DIR [ROW ...]        one file per model that the rows make

The columns are the ports of SlotManagerPorts, RecordWriterPorts and SegmentTablePorts in fpga/hds307s/iface.py; names and
widths are taken from there. The first line names them, `clock` first. A value is a hexadecimal number with all digits of
its port. If some of its bits are undefined, a second number of the same length follows after a slash; its ones are the
undefined bits: an input may have any value there, an output is not compared.

The model gets `run`, `stop_req` and `restart` one clock later than the design (section 4.2). A line shows the design's
clock, so these three come from the model's next clock, and a line is written one clock late.
"""
from amaranth.hdl import Shape
from amaranth.lib import data
from hds307s.iface import READERS, RecordWriterPorts, SegmentTablePorts, SlotManagerPorts, TakeKind
from record_model import HOST, PEAK, SINGLE_SWEEP, STORE_BYTES

COMMANDS = ("run", "stop_req", "restart")


def columns():
    """{port name: shape}. `control`, `access`, `finish` and `ring` are other names of `writer`, `table`, `writer.finish`
    and `writer.ring`"""
    ports = {}
    for signature, other_names in ((SlotManagerPorts, ()), (RecordWriterPorts, ("control",)), (SegmentTablePorts, ("access", "finish", "ring"))):
        for path, member, _ in signature.flatten(signature.create()):
            if path[0] not in other_names:
                ports.setdefault(".".join(path), member.shape)
    return ports


def pack(shape, value):
    """(number, mask of the undefined bits). A structure is a dict or a list; None = undefined. A value that does not fit is
    an error: the port of the design is too narrow for the contract"""
    width = Shape.cast(shape).width
    if value is None:
        return 0, (1 << width) - 1
    if not isinstance(shape, data.Layout):
        assert 0 <= int(value) < 1 << width, f"{value} does not fit into the {width} bits of the port"
        return int(value), 0
    number = undefined = 0
    for key, field in shape:
        n, u = pack(field.shape, value[key])
        number, undefined = number | n << field.offset, undefined | u << field.offset
    return number, undefined


def digits(shape, value):
    number, undefined = pack(shape, value)
    count = (Shape.cast(shape).width + 3) // 4
    return f"{number:0{count}x}" + (f"/{undefined:0{count}x}" if undefined else "")


def extent(info):
    return info and dict(start=info.start, length=info.length, ref=info.ref, triggered=info.triggered, lane=info.lane, fmt=info.fmt)


def mode(settings):
    return dict(n=settings.n, sequence=settings.sequence, roll=settings.roll)


class PortVectors:
    """Writes one file. Recorder.step() calls clock() after the commands and before anything else of a clock: at this point
    the model's variables are the values of the design's registers in this clock."""

    def __init__(self, path):
        self.shapes = columns()
        self.file = open(path, "w")
        self.file.write(" ".join(["clock", *self.shapes]) + "\n")
        self.line, self.number = None, 0

    def clock(self, rec, s, elem, event, restart, drop):
        commands = dict(run=s.run, stop_req=s.stop, restart=restart)
        if self.line is None:                                   # the clock before the model's first one: power-up
            self.line = self.values(rec, s, None, None, False, False) | {"writer.stop": False}
        self.write(self.line | commands)
        self.line = self.values(rec, s, elem, event, drop, s.stop)

    def write(self, line):
        assert line.keys() == self.shapes.keys(), line.keys() ^ self.shapes.keys()
        self.file.write(" ".join([str(self.number), *(digits(shape, line[name]) for name, shape in self.shapes.items())]) + "\n")
        self.number += 1

    def close(self):
        self.file.close()

    def values(self, rec, s, elem, event, drop, stop):
        op, *operands = rec.op or (None,)
        started = rec.record_no > 0                             # before the first START there is no ring in flight
        now = rec.snapshot() if rec.live or rec.state == "ENDED" else None
        rd_ring = operands[1] if op == "GRANT" and operands[1] != "LIVE" else None
        line = dict.fromkeys(COMMANDS)
        line |= {
            "mode": mode(s), "single_sweep": s.sweep == SINGLE_SWEEP, "seg_sel": rec.ports[HOST].sel,
            "lengths": dict(pre=s.pre, post=s.post),
            "rec.valid": elem is not None,
            "rec.elem": elem and dict(idx=elem.idx, lane=[*elem.lanes, 0, 0][:4], fmt=elem.fmt),
            "trig.event": event is not None, "trig.idx": event and event.idx, "trig.lane": event and event.lane,
            "trig.arm": rec.arm,
            "writer.start": op == "START", "writer.drop": drop, "writer.finish": op == "FINISH", "writer.stop": stop,
            "writer.ring": rec.ring if started else None, "writer.mode": mode(rec.rec) if started else None,
            "progress.busy": rec.state != "IDLE", "progress.live": rec.live, "progress.ended": rec.state == "ENDED",
            "progress.extent": extent(now), "progress.event": rec.event,
            "table.rd_ring": rd_ring,
            "table.rd_extent": None if rd_ring is None else extent(rec.info[rd_ring]),
            "stopped": rec.stopped, "done_any": rec.valid[rec.newest], "seg_count": rec.count,
            "record_done": rec.record_done, "seg_time": rec.seg_time,
            "trace": {"last": rec.last_idx if now else None, "trig": rec.trig_idx if now and rec.trig_got else None},
        }
        for name, port, done in zip(READERS, rec.ports, rec.done):
            line |= {f"take_{name}.want": port.want, f"take_{name}.kind": TakeKind[port.kind].value if port.want else None,
                     f"take_{name}.done": done,
                     f"take_{name}.record": dict(extent=extent(port.info), n=port.info.n, ring=port.info.ring) if done else None}
        line |= {"store_wr.we": False, "store_wr.addr": None, "store_wr.data": None, "store_wr.wide": None}
        if rec.written:
            size = len(rec.written.lanes)
            ring_bytes = STORE_BYTES >> rec.rec.n
            line |= {"store_wr.we": True, "store_wr.addr": rec.ring * ring_bytes + rec.written.idx * size % ring_bytes,
                     "store_wr.data": [*rec.written.lanes, None, None][:4], "store_wr.wide": rec.written.fmt == PEAK}
        return line
