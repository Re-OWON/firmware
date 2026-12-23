# Facade bench over every row of the register table (fpga/hds307s/regmap_v3.py), Amaranth simulation.
# rows.tsv beside this file is the expected table by row name: kind, width, sign, apply, sinks, sub-fields, address; the
# map_rev row also holds the revision. It is a recorded copy: a renumbered row or a new revision shows as a difference
# until the file is recorded again with --print-map. The register model (class Model) is built from rows.tsv and takes
# the address of a name from regmap_v3, so an error in the table and an error in the facade both show as a difference. Only ports of the facade are used, no internal signal.
# Checks, each printed as "BAD <row label>: ..." when it fails (<image> = product | debug | unit):
#   table check      regmap_v3.check() accepts the table (duplicate address or name, field words, adjacency, windows, apply rules ...);
#                    a refusal by one of TABLE_RULES prints "table check <rule>"
#   map <name>       the row of regmap_v3 equals the row of rows.tsv; the fields cell of `image_kind` also holds the value
#                    of every image kind
#   field <name>     width and sign of the settings record fields the row feeds
#   <image> power-up <name>   the settings bits of the row before the first write = 0; no command or event
#   <image> read <name>       read sweep over all 256 addresses, every status field driven with a random value, then with
#                             its complement: the word, one pop of the row's own FIFO at most, nothing else happens
#   <image> write <name>      write sweep over all 256 addresses, then every written row with a pattern and its
#                             complement, then random writes: after each write every settings field of every block, all
#                             commands, the write stream, the one trigger_restart pulse of a write to a W row of the trigger
#                             window (in the clock of its new value, none for any other write) and the event word equal the model's
#                 (an address without a row is called unmapped_0xNN)
#   <image> bus idle  the data lines are driven only inside a read (not idle, not with NCS low and no strobe, not with a
#                     strobe and NCS high); a strobe with NCS high on every address: no pop, command, stream word,
#                     settings change or event
#   <image> fifo read, valid drops during the read   the facade pops and the read is an underrun
#   <image> read <name> while its source changes   a status field changes while NOE is low: the word is the one taken at
#                     the start of the read
#   event <name>     a one-clock event at each clock offset around the write that clears its bit
# An address without a row reads 0 and ignores writes. Every image has every row of the facade.
# Usage: cd fpga && python verify/facade/tb_rows.py DIR [--print-map]   (DIR holds the hds307s package: fpga/ or a damaged
# copy; --print-map prints the table in the form of rows.tsv). tb_v3.py runs these checks too and adds them to its count.
import os
import random
import sys

if __name__ == "__main__":
    sys.path.insert(0, sys.argv[1])

from amaranth.hdl import Cat, Module, Signal, Value
from amaranth.lib import data
from amaranth.sim import Simulator

import sim_dff
from hds307s import eg4, regmap_v3 as V
from hds307s import facade as facade_mod

assert facade_mod.keep_reg is eg4.keep_reg, "the facade no longer uses eg4.keep_reg: check the cell model"
sim_dff.install(eg4)

MAP_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "rows.tsv")
COLUMNS = ("name", "kind", "width", "signed", "apply", "sinks", "fields", "addr")
BUILD = 0xBEEF
SEG_TIME = ("recorder", "seg_time")       # status field the facade holds from 3 clocks after a write of seg_sel
SEED = 307
RANDOM_WRITES = 600
TABLE_RULES = ("duplicate row address", "duplicate row name", "not adjacent", "no row carries",
               "unknown image kind")    # assertion texts of regmap_v3.check()
FIFOS = {"record_fifo": "record_fifo", "shot_fifo": "shot"}    # Q row -> FIFO port of the facade
res = {"ok": 0, "bad": 0}
_printed = {}


def chk(got, exp, what, detail=""):
    """count one check; a failing row prints its first difference only (a broken row differs again at every write)"""
    if got == exp:
        res["ok"] += 1
        return
    res["bad"] += 1
    _printed[what] = _printed.get(what, 0) + 1
    if _printed[what] == 1:
        text = lambda v: "0x%x" % v if type(v) is int else str(v)
        print("BAD %s: %sgot %s exp %s" % (what, detail and detail + ": ", text(got), text(exp)))


# ---- the table by row name -------------------------------------------------------------------------------------------
def row_fields(r):
    """the `fields` cell: sub-fields name:lsb:width of a packed W row; the image_kind row lists every image kind as
    name:value (the MCU reads these numbers; the model below takes them from regmap_v3 as well, so only this cell notices
    a change of them); the map_rev row holds rev:<MAP_REV>, which the model reads back from the recorded table"""
    if r.name == "map_rev":
        return "rev:%d" % V.MAP_REV
    if r.name == "image_kind":
        return " ".join("%s:%d" % kv for kv in V.IMAGE_KINDS.items())
    return " ".join("%s:%d:%d" % f for f in r.fields) or "-"


def field_shape(row, sink):
    """(width, signed) of the struct field a sink names; block "facade" has no struct: a one-clock event made there"""
    role = "Settings" if row.kind == "W" else "Status"
    return (1, False) if sink.block == "facade" else V.struct_of(sink.block, role)[sink.field]


def sink_text(row, sink):
    """a sink as block.field:word:lsb:width. word = which 16-bit word of the field the row carries, counted in addresses from
    the field's lowest row; width = all bits of the field in the struct of its block; 0:0:0 = no field, the block takes
    the row itself"""
    word = width = 0
    if sink.field:
        word = row.addr - min(q.addr for q in V.ROWS if q.kind == row.kind
                              for s in q.sinks if (s.block, s.field) == (sink.block, sink.field))
        width, _ = field_shape(row, sink)
    return "%s.%s:%d:%d:%d" % (sink.block, sink.field, word, sink.lsb, width)


def table_rows():
    """regmap_v3.ROWS as text cells: {name: {column: text}}"""
    out = {}
    for r in V.ROWS:
        signed = r.signed or any(field_shape(r, s)[1] for s in r.sinks if s.field)
        cells = (r.name, r.kind, r.width, int(signed), r.apply or "-",
                 " ".join(sink_text(r, s) for s in r.sinks) or "-",
                 row_fields(r), "0x%02x" % r.addr)
        out[r.name] = dict(zip(COLUMNS, map(str, cells)))
    return out


def expected_rows():
    with open(MAP_FILE) as f:
        lines = [ln.rstrip("\n").split("\t") for ln in f if ln.strip() and not ln.startswith("#")]
    assert tuple(lines[0]) == COLUMNS, "rows.tsv: column names"
    return {ln[0]: dict(zip(COLUMNS, ln, strict=True)) for ln in lines[1:]}


def recorded_map_rev():
    """the map revision of the recorded table (the fields cell of the map_rev row)"""
    return int(expected_rows()["map_rev"]["fields"].split(":")[1])


def map_checks(expected):
    now = table_rows()
    for name in list(expected) + [n for n in now if n not in expected]:
        a, b = now.get(name), expected.get(name)
        if a is None or b is None:
            chk("row" if a else "no row", "row" if b else "no row", "map " + name)
            continue
        diff = [c for c in COLUMNS if a[c] != b[c]]
        chk({c: a[c] for c in diff}, {c: b[c] for c in diff}, "map " + name)


class Sink:
    def __init__(self, text):
        target, word, lsb, width = text.split(":")
        self.block, self.field = target.split(".")
        self.key = self.block, self.field
        self.word, self.lsb, self.width = int(word), int(lsb), int(width)


class Row:
    def __init__(self, cells):
        self.name, self.kind, self.width = cells["name"], cells["kind"], int(cells["width"])
        self.signed = cells["signed"] == "1"
        self.apply = cells["apply"].strip("-")
        self.fields = cells["fields"]
        self.sinks = [Sink(t) for t in cells["sinks"].split()] if cells["sinks"] != "-" else []
        self.settings = [s for s in self.sinks if s.field] if self.kind == "W" else []
        self.word = self.settings[0].word if self.settings else 0
        self.stream = self.kind in "TP" or (self.kind == "W" and not self.settings)


# ---- register model ----------------------------------------------------------------------------------------------------
class Model:
    """what the facade must show at its ports after each bus access: the register interface rules, one step per access"""

    def __init__(self, rows, kind):
        self.kind = V.IMAGE_KINDS[kind]
        self.rows = rows
        self.at = {V.ADDR[n]: r for n, r in rows.items() if n in V.ADDR}          # address -> row
        self.value = {n: 0 for n, r in self.rows.items() if r.settings}     # what the blocks see
        self.pending = {n: 0 for n, r in self.rows.items() if r.apply == "row"}   # written, waits for a record start
        self.staged = {}                                       # low words of a value waiting for its highest word
        self.words = {}                                        # settings field -> its rows, low word first
        for r in sorted(rows.values(), key=lambda r: r.word):
            if r.settings:
                self.words.setdefault(r.settings[0].key, []).append(r)
        self.events = 0
        self.status = {}                                       # (block, field) -> value driven into the facade
        self.seg_time_held = 0                                 # what the seg_time rows show: the value taken when the last
                                                               # write of seg_sel was 3 clocks old (facade._segment_time); 0 at power-up
        self.fifo_data, self.fifo_valid = {n: 0 for n in FIFOS}, 1

    def name_at(self, addr):
        return self.at[addr].name if addr in self.at else "unmapped_0x%02x" % addr

    def set_event(self, name):
        self.events |= 1 << V.EVENTS[name]

    def store(self, row, data):
        target = self.pending if row.apply == "row" else self.value
        target[row.name] = data & (1 << row.width) - 1

    def write(self, addr, data):
        """one bus write; returns (commands that pulse, write-stream words)"""
        row = self.at.get(addr)
        if row is None or row.name not in self.rows:
            return set(), []
        commands = {row.name} if row.kind == "S" else set()
        if row.name == "seg_sel":                              # the bus gives every access >= WRITE_GAP_MIN clocks, no status
            self.seg_time_held = self.status.get(SEG_TIME, 0)  # moves in the 3 clocks of the load: the value at the write
        if row.apply == "any" or (row.apply in ("rise", "fall") and
                                  (self.value[row.name], data & 1) == ((0, 1) if row.apply == "rise" else (1, 0))):
            commands.add("record_start")
            self.value.update(self.pending)
        if row.kind == "E":
            self.events &= ~data
        if row.apply == "high":
            words = self.words[row.settings[0].key]
            if row is words[-1]:
                for low in words[:-1]:
                    self.store(low, self.staged.get(low.name, 0))
                self.store(row, data)
            else:
                self.staged[row.name] = data
        elif row.settings:
            self.store(row, data)
        return commands, [(addr, data)] if row.stream else []

    def restarts(self, addr):
        """a write to this address gives trigger_restart one pulse: a W row of the trigger window (docs/41)"""
        row = self.at.get(addr)
        return row is not None and row.name in self.rows and row.kind == "W" and V.in_window(addr, "trigger")

    def read(self, addr):
        """one bus read; returns (word, the Q row whose FIFO pops or None)"""
        row = self.at.get(addr)
        if row is None or row.name not in self.rows:
            return 0, None
        if row.kind == "E":
            return self.events, None
        if row.kind == "Q":
            if not self.fifo_valid:
                self.set_event("fifo_underrun")
            return self.fifo_data[row.name], row.name if self.fifo_valid else None
        own = {"map_rev": int(self.rows["map_rev"].fields.split(":")[1]), "image_kind": self.kind, "build": BUILD}
        if row.name in own:
            return own[row.name], None
        word = 0                                               # W, S, T, P rows and pad-layer rows read 0 here
        if row.kind == "R":
            for s in row.sinks:
                if s.field:
                    value = self.seg_time_held if (s.block, s.field) == SEG_TIME else self.status[s.block, s.field]
                    word |= value << s.lsb >> 16 * s.word & 0xFFFF
        return word, None


# ---- bench ---------------------------------------------------------------------------------------------------------------
class Bench:
    """one facade with its ports gathered into two wide signals, the bus master, and the model beside it"""

    def __init__(self, kind, rows):
        self.tag, self.rows = kind, rows
        self.model = Model(rows, kind)
        self.rng = random.Random(SEED)
        self.dut = dut = facade_mod.Facade(kind=kind, build=BUILD)
        self.top = m = Module()
        m.submodules.dut = dut
        self.fields, settings = {}, []                         # (block, field) -> (lsb in self.settings, width)
        pos = 0
        for b in dut.settings_blocks:
            view = getattr(dut, b + "_settings")
            for f, field in data.Layout.cast(view.shape()):
                self.fields[b, f] = (pos + field.offset, field.width)
            settings.append(Value.cast(view))
            pos += len(settings[-1])
        self.settings, self.outputs = Signal(pos), Signal(64)
        self.commands = [f for f, _ in data.Layout.cast(dut.cmd.shape())]
        ports = ([getattr(dut.cmd, f) for f in self.commands] + [getattr(dut, p).pop for p in FIFOS.values()]
                 + [dut.wstream.valid, dut.wstream.addr, dut.wstream.data])
        assert len(Cat(*ports)) <= 64
        # bit offsets in self.outputs: commands, one pop per FIFO, the write stream (valid, addr, data)
        self.pop_at = len(self.commands)
        self.stream_valid_at = self.pop_at + len(FIFOS)
        self.stream_addr_at = self.stream_valid_at + 1
        self.stream_data_at = self.stream_addr_at + len(dut.wstream.addr)
        self.stream_width = (len(dut.wstream.addr), len(dut.wstream.data))
        m.d.comb += [self.settings.eq(Cat(*settings)), self.outputs.eq(Cat(*ports))]
        # row -> [(lsb in self.settings, width, block.field)]: every row below the highest word carries 16 bits
        self.places = {}
        for r in rows.values():
            for s in r.settings:
                if (s.block, s.field) in self.fields:
                    self.places.setdefault(r.name, []).append((self.fields[s.block, s.field][0] + 16 * s.word, r.width,
                                                               "%s.%s" % (s.block, s.field)))

    def run(self, *steps):
        sim = Simulator(self.top)
        sim.add_clock(8e-9)

        async def testbench(ctx):
            self.ctx = ctx
            x = self.dut.exmc
            for s in (x.ncs, x.nwe, x.noe):
                ctx.set(s, 1)
            for step in steps:
                await step()
        sim.add_testbench(testbench)
        sim.run()

    async def clocks(self, n, seen=None):
        """n clocks; seen = the record of one access: commands, pops, stream words, settings values, and the clocks of
        record_start, of every settings change and of trigger_restart"""
        for _ in range(n):
            await self.ctx.tick()
            if seen is None:
                continue
            seen["t"] += 1
            now = self.ctx.get(self.outputs)
            if now >> self.commands.index("record_start") & 1:
                seen["start_at"].append(seen["t"])
            if now & self.pulse_mask:
                seen["commands"] += [f for i, f in enumerate(self.commands) if now >> i & 1]
                seen["pops"] += [f for i, f in enumerate(FIFOS) if now >> self.pop_at + i & 1]
                if now >> self.stream_valid_at & 1:
                    addr_bits, data_bits = self.stream_width
                    seen["stream"].append((now >> self.stream_addr_at & (1 << addr_bits) - 1,
                                           now >> self.stream_data_at & (1 << data_bits) - 1))
            if self.ctx.get(self.dut.trigger_restart):
                seen["restart_at"].append(seen["t"])
            settings = self.ctx.get(self.settings)
            if settings != seen["settings"][-1]:
                seen["settings"].append(settings)
                seen["settings_at"].append(seen["t"])

    @property
    def pulse_mask(self):
        return (1 << self.stream_valid_at + 1) - 1

    def record(self):
        return {"commands": [], "pops": [], "stream": [], "settings": [self.ctx.get(self.settings)], "t": 0,
                "start_at": [], "settings_at": [], "restart_at": []}

    async def bus_write(self, addr, data):
        x, ctx, seen = self.dut.exmc, self.ctx, self.record()
        ctx.set(x.addr, addr); ctx.set(x.d_in, data); ctx.set(x.ncs, 0)
        await self.clocks(2, seen)
        ctx.set(x.nwe, 0)
        await self.clocks(6, seen)
        ctx.set(x.nwe, 1)
        await self.clocks(1, seen)
        ctx.set(x.ncs, 1); ctx.set(x.d_in, data ^ 0xFFFF)      # released bus: a late sample takes a wrong word
        await self.clocks(5, seen)
        return seen

    async def bus_read(self, addr):
        x, ctx, seen = self.dut.exmc, self.ctx, self.record()
        ctx.set(x.addr, addr); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
        await self.clocks(15, seen)
        word = ctx.get(x.d_out)
        ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
        await self.clocks(5, seen)
        return word, seen

    def expected_settings(self):
        """{name: [(place, expected bits)]}"""
        return {n: [(p, self.model.value.get(n, 0)) for p in places] for n, places in self.places.items()}

    def settings_diff(self, got, what):
        """compare a settings value with the model: every field of every block"""
        bad, covered = [], 0
        for n, places in self.expected_settings().items():
            for (lsb, width, field), exp in places:
                mask = (1 << width) - 1
                covered |= mask << lsb
                if got >> lsb & mask != exp:
                    bad.append("%s in %s = 0x%x, not 0x%x" % (n, field, got >> lsb & mask, exp))
        if got & ~covered:
            bad.append("settings bits of no row are 1")
        chk("; ".join(bad[:3]) or "as the model", "as the model", what, "settings")

    async def write(self, addr, data, what=None):
        """a bus write beside the model, then all outputs compared"""
        what = what or "%s write %s" % (self.tag, self.model.name_at(addr))
        seen = await self.bus_write(addr, data)
        commands, stream = self.model.write(addr, data)
        chk(sorted(seen["commands"]), sorted(commands), what, "command clocks")
        chk(seen["stream"], stream, what, "write stream")
        chk(seen["pops"], [], what, "FIFO pops")
        # trigger_restart: one pulse for a write to a W row of the trigger window, none for any other write; where a value
        # changes, the pulse is in the clock of its new value
        chk(len(seen["restart_at"]), int(self.model.restarts(addr)), what, "trigger_restart pulses")
        if self.model.restarts(addr) and seen["settings_at"]:
            chk(seen["restart_at"], sorted(set(seen["settings_at"])), what, "trigger_restart clock")
        # the pending values, the run / stop value and record_start reach the blocks in one clock
        if "record_start" in commands:
            chk(sorted(set(seen["settings_at"]) - set(seen["start_at"])), [], what, "settings change outside the record_start clock")
        self.settings_diff(seen["settings"][-1], what)
        # no field passes through a third value: a group, and the pending values of a record start, change in one clock
        for lsb, width in self.fields.values():
            values = [v >> lsb & (1 << width) - 1 for v in seen["settings"]]
            if sum(a != b for a, b in zip(values, values[1:])) > 1:
                chk("changes twice", "one change", what, "a settings field")

    async def read(self, addr, what=None):
        what = what or "%s read %s" % (self.tag, self.model.name_at(addr))
        exp, pop = self.model.read(addr)
        got, seen = await self.bus_read(addr)
        chk(got, exp, what, "word")
        chk(seen["pops"], [pop] if pop else [], what, "FIFO pops")
        chk((seen["commands"], seen["stream"], seen["restart_at"], len(seen["settings"])), ([], [], [], 1), what, "side effect")

    # ---- the check steps
    async def power_up(self):
        self.ctx.set(self.dut.exmc.ncs, 1)
        for clocks in (0, 8):
            if clocks:
                await self.clocks(clocks)
            got = self.ctx.get(self.settings)
            for n, places in self.places.items():
                for lsb, width, field in places:
                    chk(got >> lsb & (1 << width) - 1, 0, "%s power-up %s" % (self.tag, n), field)
            chk(self.ctx.get(self.outputs) & self.pulse_mask, 0, "%s power-up outputs" % self.tag)
        await self.read(V.ADDR["events"], "%s power-up events" % self.tag)

    async def drive_inputs(self, invert, valid):
        """a value into every status field and FIFO: random, or the complement of the last one"""
        ctx, model = self.ctx, self.model
        pick = lambda old, width: (old ^ (1 << width) - 1) if invert else self.rng.getrandbits(width)
        self.set_status(invert)
        model.fifo_valid = valid
        for n, p in FIFOS.items():
            model.fifo_data[n] = pick(model.fifo_data[n], 16)
            ctx.set(getattr(self.dut, p).data, model.fifo_data[n])
            ctx.set(getattr(self.dut, p).valid, valid)
        await self.clocks(4)
        for name in ("record_done", "stream_overrun"):         # two events in one clock; a read must not clear them
            ctx.set(self.event_port(name), 1)
            model.set_event(name)
        await self.clocks(1)
        for name in ("record_done", "stream_overrun"):
            ctx.set(self.event_port(name), 0)
        await self.clocks(3)

    def set_status(self, invert):
        """a value into every status field: random, or the complement of the last one (no clock passes)"""
        ctx, model = self.ctx, self.model
        pick = lambda old, width: (old ^ (1 << width) - 1) if invert else self.rng.getrandbits(width)
        for r in self.rows.values():
            for s in r.sinks:
                if r.kind != "R" or not s.field or s.word:
                    continue
                port = getattr(getattr(self.dut, s.block + "_status", None), s.field, None)
                if port is None:
                    chk("no port", "%s.%s" % (s.block, s.field), "map " + r.name)
                    model.status[s.block, s.field] = 0
                    continue
                v = pick(model.status.get((s.block, s.field), 0), s.width)
                model.status[s.block, s.field] = v
                port = Value.cast(port)
                ctx.set(port, v - (1 << s.width) if port.shape().signed and v >> s.width - 1 else v)

    def event_port(self, name):
        return getattr(getattr(self.dut, V.EVENT_BLOCKS[name] + "_status"), name)

    async def read_sweep(self):
        for invert, valid in ((False, 1), (True, 0)):
            await self.drive_inputs(invert, valid)
            for addr in range(256):
                await self.read(addr)
            await self.read(V.ADDR["events"], "%s read sweep: event word after all reads" % self.tag)

    async def read_source_change(self):
        """every row but a FIFO row, read with all status fields changing in the middle of the strobe: the word is the one
        taken at the start of the read (a source that moves under NOE low must not reach the data lines)"""
        x, ctx = self.dut.exmc, self.ctx
        await self.drive_inputs(False, 1)
        for addr in range(256):
            row = self.model.at.get(addr)
            if row is not None and row.kind == "Q":
                continue
            what = "%s read %s while its source changes" % (self.tag, self.model.name_at(addr))
            exp, _ = self.model.read(addr)
            seen = self.record()
            ctx.set(x.addr, addr); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
            await self.clocks(8, seen)
            self.set_status(True)
            await self.clocks(7, seen)
            word = ctx.get(x.d_out)
            ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
            await self.clocks(5, seen)
            chk(word, exp, what, "word")
            chk((seen["commands"], seen["pops"], seen["stream"], seen["restart_at"], len(seen["settings"])), ([], [], [], [], 1),
                what, "side effect")

    async def bus_idle(self):
        """the data lines are driven only inside a read, and a strobe without NCS does nothing, on every address"""
        x, ctx, what = self.dut.exmc, self.ctx, "%s bus idle" % self.tag
        await self.drive_inputs(False, 1)                      # every FIFO has an element: a stray pop shows
        await self.read(V.ADDR["build"])
        chk(ctx.get(x.d_oe), 0, what, "d_oe after a read")
        ctx.set(x.addr, V.ADDR["build"]); ctx.set(x.ncs, 0)
        await self.clocks(6)
        chk(ctx.get(x.d_oe), 0, what, "d_oe with NCS low and no strobe")
        ctx.set(x.ncs, 1)
        seen = self.record()
        for addr in [V.ADDR[n] for n in FIFOS] + [V.ADDR["build"]]:       # NOE low, NCS high
            ctx.set(x.addr, addr); ctx.set(x.noe, 0)
            for _ in range(20):
                await self.clocks(1, seen)
                chk(ctx.get(x.d_oe), 0, what, "d_oe with NOE low and NCS high")
            ctx.set(x.noe, 1)
            await self.clocks(5, seen)
        for addr in range(256):                                # NWE low, NCS high
            ctx.set(x.addr, addr); ctx.set(x.d_in, 0xFFFF); ctx.set(x.nwe, 0)
            await self.clocks(10, seen)
            ctx.set(x.nwe, 1)
            await self.clocks(5, seen)
        chk((seen["commands"], seen["pops"], seen["stream"], seen["restart_at"], len(seen["settings"])), ([], [], [], [], 1),
            what, "a strobe with NCS high changed something")
        await self.read(V.ADDR["events"], what + " event word")

    async def valid_drop(self):
        """the valid of a FIFO drops inside a read (valid at the start of the read, gone before its end, e.g. a FIFO
        reset): the facade pops (its decision is taken at the start; the source removes nothing without valid) and the
        read counts as an underrun"""
        x, ctx, port, what = self.dut.exmc, self.ctx, self.dut.record_fifo, "%s fifo read, valid drops during the read" % self.tag
        await self.drive_inputs(False, 1)
        await self.bus_write(V.ADDR["events"], 0xFFFF)
        self.model.events = 0
        ctx.set(x.addr, V.ADDR["record_fifo"]); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
        await self.clocks(14)
        ctx.set(port.valid, 0)
        seen = self.record()
        await self.clocks(1, seen)
        ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
        await self.clocks(4, seen)
        chk(seen["pops"], ["record_fifo"], what, "the facade still pops")
        self.model.set_event("fifo_underrun")
        await self.read(V.ADDR["events"], what + " event word")
        await self.bus_write(V.ADDR["events"], 0xFFFF)
        self.model.events = 0
        ctx.set(port.valid, 1)

    async def write_sweep(self):
        order = list(range(256))
        self.rng.shuffle(order)                                # wide value words in any order, a high word alone too
        for addr in order:
            await self.write(addr, self.rng.getrandbits(16))
            await self.read(V.ADDR["events"], "%s write %s" % (self.tag, self.model.name_at(addr)))

    async def row_patterns(self):
        """every row with a settings register, all others at known values: a pattern, its complement, the pattern"""
        for r in self.model.rows.values():
            if not r.settings or r.name not in V.ADDR:
                continue
            words = self.model.words[r.settings[0].key]
            pattern = self.rng.getrandbits(16)
            for invert in (0, 0xFFFF, 0):
                for w in words:
                    data = pattern ^ invert if w is r else self.model.pending.get(w.name, self.model.value[w.name])
                    await self.write(V.ADDR[w.name], data, "%s write %s" % (self.tag, r.name))
                if r.apply == "row":
                    await self.write(V.ADDR["cmd_arm"], 1, "%s write %s" % (self.tag, r.name))

    async def random_walk(self):
        """random writes with random reads between; wide value words and record starts more often than their share"""
        often = [V.ADDR[r.name] for r in self.rows.values() if r.apply and r.name in V.ADDR]
        for k in range(RANDOM_WRITES):
            addr = self.rng.choice(often) if self.rng.random() < 0.5 else self.rng.randrange(256)
            await self.write(addr, self.rng.getrandbits(16))
            if k % 4 == 0:
                await self.read(V.ADDR["events"])
                await self.read(self.rng.randrange(256))

    # ---- events against their clear
    async def clear_with_event(self, name, offset, bits):
        """a write of `bits` to the event row, the event in the clock `offset` clocks after the write strobe falls;
        returns the event word afterwards"""
        x, ctx = self.dut.exmc, self.ctx
        by_read = name == "fifo_underrun"                      # its event is the end of a read of an empty FIFO:
        lead = 24                                              # release the read strobe 3 clocks (synchroniser, strobe filter) before
        if by_read:
            ctx.set(x.addr, V.ADDR["record_fifo"]); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
        for clock in range(-lead, 24):
            if clock == -8:                                    # the read has taken its address: the bus is free
                ctx.set(x.addr, V.ADDR["events"]); ctx.set(x.d_in, bits); ctx.set(x.ncs, 0)
            if clock == 0:
                ctx.set(x.nwe, 0)
            if clock == 10:
                ctx.set(x.nwe, 1)
            if by_read:
                if clock == offset - 3:
                    ctx.set(x.noe, 1)
            else:
                ctx.set(self.event_port(name), int(clock == offset))
            await self.clocks(1)
        ctx.set(x.ncs, 1)
        await self.clocks(4)
        return (await self.bus_read(V.ADDR["events"]))[0]

    async def event_sweep(self):
        ctx, x = self.ctx, self.dut.exmc
        for p in FIFOS.values():
            ctx.set(getattr(self.dut, p).valid, 0)
        await self.clocks(8)
        # the clock in which a bus write takes effect, counted from its strobe: one before the command output it sets
        ctx.set(x.addr, V.ADDR["cmd_stats_snap"]); ctx.set(x.ncs, 0)
        await self.clocks(5)
        ctx.set(x.nwe, 0)
        effect = None
        for clock in range(1, 12):
            await self.clocks(1)
            if ctx.get(self.dut.cmd.cmd_stats_snap):
                effect = clock - 1
        ctx.set(x.nwe, 1); ctx.set(x.ncs, 1)
        await self.clocks(4)
        chk(effect is not None, True, "event sweep: the clock of a write found")
        if effect is None:
            return
        # an event reaches its bit through one register, the clear directly: an event in the clock before the clear stays
        for name, bit in V.EVENTS.items():
            own, other = 1 << bit, next(1 << b for n, b in V.EVENTS.items() if n != name)
            for offset in range(effect - 6, effect + 7):
                await self.bus_write(V.ADDR["events"], 0xFFFF)
                got = await self.clear_with_event(name, offset, own)
                chk(got, own if offset >= effect - 1 else 0, "event " + name,
                    "event %+d clocks from its clear" % (offset - effect))
            await self.bus_write(V.ADDR["events"], 0xFFFF)
            got = await self.clear_with_event(name, effect - 3, 0xFFFF & ~own)
            chk(got, own, "event " + name, "the clear of the other bits")
            # already set, cleared, and set again in the same clock: stays
            await self.clear_with_event(name, effect - 3, 0)
            got = await self.clear_with_event(name, effect, own)
            chk(got, own, "event " + name, "bit already set, event in the clock of the clear")
            await self.clear_with_event(name, effect - 3, 0)
            chk((await self.bus_read(V.ADDR["events"]))[0] & other, 0, "event " + name, "another event bit")


def field_checks(rows, bench):
    """width and sign of the settings fields: a sign lost in the table changes no bit on the facade port, but the
    block's arithmetic"""
    for r in rows.values():
        for s in r.settings:
            what, name = "field " + r.name, "%s.%s" % (s.block, s.field)
            place = bench.fields.get((s.block, s.field))
            chk(place and place[1], s.width, what, name + " width")
            if place:
                shape = Value.cast(getattr(getattr(bench.dut, s.block + "_settings"), s.field)).shape()
                chk(shape.signed, r.signed, what, name + " signed")


def table_check():
    """regmap_v3.check() as one counted row; when it refuses, no facade can be built"""
    try:
        V.check()
    except AssertionError as e:
        rule = next((t for t in TABLE_RULES if t in str(e)), "")           # the label names the rule that refused
        chk(str(e) or "assertion", "accepted", ("table check " + rule).strip())
        return False
    chk("accepted", "accepted", "table check")
    return True


def run():
    """all checks; returns False when the table itself is refused (then no facade is built)"""
    rows = expected_rows()
    map_checks(rows)
    if not table_check():
        return False
    rows = {n: Row(c) for n, c in rows.items()}
    for kind in V.IMAGE_KINDS:
        b = Bench(kind, rows)
        if kind == "product":
            field_checks(rows, b)
        b.run(b.power_up, b.read_sweep, b.read_source_change, b.bus_idle, b.valid_drop, b.write_sweep, b.row_patterns, b.random_walk)
    b = Bench("product", rows)
    b.run(b.event_sweep)
    print("ROWS ok=%d bad=%d" % (res["ok"], res["bad"]))
    return True


if __name__ == "__main__":
    if "--print-map" in sys.argv[2:]:
        print("\t".join(COLUMNS))
        for cells in table_rows().values():
            print("\t".join(cells.values()))
        sys.exit(0)
    run()
    print("RESULT f1 ok=0 bad=0 (timed FIFO rows: tb_v3.py only)")
    print("RESULT v3 ok=%d bad=%d" % (res["ok"], res["bad"]))
    sys.exit(1 if res["bad"] else 0)
