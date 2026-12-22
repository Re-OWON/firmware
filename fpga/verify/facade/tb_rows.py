# Facade bench over every row of the register table (fpga/hds307s/regmap_v3.py), Amaranth simulation.
# rows.tsv beside this file is the expected table by row name: kind, width, sign, caps, group, apply, sinks, sub-fields,
# power-up value. Addresses are not in it: rows may be renumbered, a row must not change what it does. The register model
# (class Model) is built from rows.tsv and takes only the address of a name from regmap_v3, so an error in the table and
# an error in the facade both show as a difference. Only ports of the facade are used, no internal signal.
# Checks, each printed as "BAD <row label>: ..." when it fails (<image> = test caps | product caps | caps=0):
#   table check      regmap_v3.check() accepts the table (duplicate address or name, field words, power-up values ...);
#                    a refusal by one of TABLE_RULES prints "table check <rule>"
#   map <name>       the row of regmap_v3 equals the row of rows.tsv; the fields cell of `events` and `caps` also holds
#                    the event bits and sources, the caps bits and the caps names of the product image
#   field <name>     width and sign of the settings record fields the row feeds
#   <image> power-up <name>   the settings bits of the row before the first write = the row's `reset`; no command or event
#   <image> read <name>       read sweep over all 256 addresses, every status field driven with a random value, then with
#                             its complement: the word, one pop of the row's own FIFO at most, nothing else happens
#   <image> write <name>      write sweep over all 256 addresses, then every written row with a pattern and its
#                             complement, then random writes: after each write every settings field of every block, all
#                             commands, the write stream and the event word equal the model's
#                 (an address without a row is called unmapped_0xNN)
#   event <name>     a one-clock event at each clock offset around the write that clears its bit
# An absent row (its caps bit is 0) reads 0 and ignores writes; caps=0 is the image without any optional row.
# Usage: cd fpga && python verify/facade/tb_rows.py DIR [--print-map]   (DIR holds the hds307s package: fpga/ or a damaged
# copy; --print-map prints the table in the form of rows.tsv). tb_v3.py runs these checks too and adds them to its count.
import os
import random
import sys

if __name__ == "__main__":
    sys.path.insert(0, sys.argv[1])

from amaranth.hdl import Cat, Module, Signal, Value
from amaranth.sim import Simulator

import sim_dff
from hds307s import eg4, regmap_v3 as V
from hds307s import facade as facade_mod

assert facade_mod.keep_reg is eg4.keep_reg, "the facade no longer uses eg4.keep_reg: check the cell model"
sim_dff.install(eg4)

MAP_FILE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "rows.tsv")
COLUMNS = ("name", "kind", "width", "signed", "caps", "group", "apply", "sinks", "fields", "reset")
BUILD = 0xBEEF
SEED = 307
RANDOM_WRITES = 600
TABLE_RULES = ("duplicate row address", "duplicate row name", "not 0..n-1")    # assertion texts of regmap_v3.check()
FIFOS = {"fifo_a": "fifo_ch1", "fifo_b": "fifo_ch2", "shot_fifo": "shot"}    # Q row -> FIFO port of the facade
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
    """the `fields` cell: sub-fields name:lsb:width of a packed W row; the events row lists every event bit as
    name:bit:block.signal.edge, the caps row every caps bit as name:bit and the caps names of the product image as
    product=name,name (these bit numbers are read by the MCU; the model below takes them from regmap_v3 as well, so only
    this cell notices a change of them)"""
    if r.name == "events":
        return " ".join("%s:%d:%s" % (n, V.EVENTS[n], ".".join(V.EVENT_SOURCES[n])) for n in sorted(V.EVENTS, key=V.EVENTS.get))
    if r.name == "caps":
        return " ".join(["%s:%d" % (n, V.CAPS[n]) for n in sorted(V.CAPS, key=V.CAPS.get)]
                        + ["product=" + ",".join(sorted(V.IMAGE_CAPS["product"]))])
    return " ".join("%s:%d:%d" % f for f in r.fields) or "-"


def table_rows():
    """regmap_v3.ROWS as text cells: {name: {column: text}}; sinks = block.field:word:lsb:width"""
    out = {}
    for r in V.ROWS:
        cells = (r.name, r.kind, r.width, int(r.signed), r.caps or "-", r.group or "-", r.apply or "-",
                 " ".join("%s.%s:%d:%d:%d" % (s.block, s.field, s.word, s.lsb, s.width) for s in r.sinks) or "-",
                 row_fields(r), r.reset)
        out[r.name] = dict(zip(COLUMNS, map(str, cells)))
    return out


def expected_rows():
    with open(MAP_FILE) as f:
        lines = [ln.rstrip("\n").split("\t") for ln in f if ln.strip() and not ln.startswith("#")]
    assert tuple(lines[0]) == COLUMNS, "rows.tsv: column names"
    return {ln[0]: dict(zip(COLUMNS, ln, strict=True)) for ln in lines[1:]}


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
        self.word, self.lsb, self.width = int(word), int(lsb), int(width)


class Row:
    def __init__(self, cells):
        self.name, self.kind, self.width = cells["name"], cells["kind"], int(cells["width"])
        self.signed, self.reset = cells["signed"] == "1", int(cells["reset"])
        self.caps, self.group, self.apply = (cells[c].strip("-") for c in ("caps", "group", "apply"))
        self.sinks = [Sink(t) for t in cells["sinks"].split()] if cells["sinks"] != "-" else []
        self.settings = [s for s in self.sinks if s.field] if self.kind == "W" else []
        self.word = self.settings[0].word if self.settings else 0
        self.stream = self.kind in "TP" or (self.kind == "W" and not self.settings
                                            and any(s.block != "pads" for s in self.sinks))


# ---- register model ----------------------------------------------------------------------------------------------------
class Model:
    """what the facade must show at its ports after each bus access: the register interface rules, one step per access"""

    def __init__(self, rows, caps):
        self.caps = caps
        self.rows = {n: r for n, r in rows.items() if not r.caps or caps >> V.CAPS[r.caps] & 1}
        self.all_rows = rows
        self.at = {V.ADDR[n]: r for n, r in rows.items() if n in V.ADDR}          # address -> row, absent rows too
        self.value = {n: r.reset for n, r in self.rows.items() if r.settings}     # what the blocks see
        self.pending = {n: 0 for n, r in self.rows.items() if r.apply == "row"}   # written, waits for a record start
        self.staged = {}                                       # low words of a group waiting for its highest word
        self.open_groups = set()                               # groups with a staged low word: commit error rule
        self.groups = {}
        for r in sorted(rows.values(), key=lambda r: r.word):
            if r.group:
                self.groups.setdefault(r.group, []).append(r)
        self.events = 0
        self.status = {}                                       # (block, field) -> value driven into the facade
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
        if row.apply == "any" or (row.apply in ("rise", "fall") and
                                  (self.value[row.name], data & 1) == ((0, 1) if row.apply == "rise" else (1, 0))):
            commands.add("record_start")
            self.value.update(self.pending)
        if row.kind == "E":
            self.events &= ~data
        if row.group:
            words = self.groups[row.group]
            if self.open_groups - {row.group}:
                self.set_event("commit_error")
            if row is words[-1]:
                for low in words[:-1]:
                    self.store(low, self.staged.get(low.name, 0))
                self.store(row, data)
                self.open_groups.discard(row.group)
            else:
                self.staged[row.name] = data
                self.open_groups.add(row.group)
        elif row.settings:
            self.store(row, data)
        return commands, [(addr, data)] if row.stream else []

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
        own = {"map_rev": V.MAP_REV, "caps": self.caps, "build": BUILD}
        if row.name in own:
            return own[row.name], None
        word = 0                                               # W, S, T, P rows and pad-layer rows read 0 here
        if row.kind == "R":
            for s in row.sinks:
                if s.field:
                    word |= self.status[s.block, s.field] << s.lsb >> 16 * s.word & 0xFFFF
        return word, None


# ---- bench ---------------------------------------------------------------------------------------------------------------
class Bench:
    """one facade with its ports gathered into two wide signals, the bus master, and the model beside it"""

    def __init__(self, tag, rows, caps):
        self.tag, self.rows = tag, rows
        self.model = Model(rows, caps)
        self.rng = random.Random(SEED)
        self.dut = dut = facade_mod.Facade(caps=caps, build=BUILD)
        self.top = m = Module()
        m.submodules.dut = dut
        self.fields, settings = {}, []                         # (block, field) -> (lsb in self.settings, width)
        pos = 0
        for b in dut.settings_blocks:
            view = getattr(dut, b + "_settings")
            for f, field in view.shape():
                self.fields[b, f] = (pos + field.offset, field.width)
            settings.append(Value.cast(view))
            pos += len(settings[-1])
        self.settings, self.outputs = Signal(pos), Signal(64)
        self.commands = [f for f, _ in dut.cmd.shape()]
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
        # row -> [(lsb in self.settings, width, block.field)], word positions from the widths in rows.tsv
        self.places = {}
        for r in rows.values():
            for s in r.settings:
                below = sum(q.width for q in rows.values() for t in q.settings
                            if (t.block, t.field) == (s.block, s.field) and t.word < s.word)
                if (s.block, s.field) in self.fields:
                    self.places.setdefault(r.name, []).append((self.fields[s.block, s.field][0] + below, r.width,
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
        """n clocks; seen = the record of one access: commands, pops, stream words, settings values"""
        for _ in range(n):
            await self.ctx.tick()
            if seen is None:
                continue
            now = self.ctx.get(self.outputs)
            if now & self.pulse_mask:
                seen["commands"] += [f for i, f in enumerate(self.commands) if now >> i & 1]
                seen["pops"] += [f for i, f in enumerate(FIFOS) if now >> self.pop_at + i & 1]
                if now >> self.stream_valid_at & 1:
                    addr_bits, data_bits = self.stream_width
                    seen["stream"].append((now >> self.stream_addr_at & (1 << addr_bits) - 1,
                                           now >> self.stream_data_at & (1 << data_bits) - 1))
            settings = self.ctx.get(self.settings)
            if settings != seen["settings"][-1]:
                seen["settings"].append(settings)

    @property
    def pulse_mask(self):
        return (1 << self.stream_valid_at + 1) - 1

    def record(self):
        return {"commands": [], "pops": [], "stream": [], "settings": [self.ctx.get(self.settings)]}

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
        chk((seen["commands"], seen["stream"], len(seen["settings"])), ([], [], 1), what, "side effect")

    # ---- the check steps
    async def power_up(self):
        self.ctx.set(self.dut.exmc.ncs, 1)
        for clocks in (0, 8):
            if clocks:
                await self.clocks(clocks)
            got = self.ctx.get(self.settings)
            for n, places in self.places.items():
                reset = V.ROW[V.ADDR[n]].reset if n in V.ADDR and n in self.model.rows else 0
                for lsb, width, field in places:
                    chk(got >> lsb & (1 << width) - 1, reset, "%s power-up %s" % (self.tag, n), field)
            chk(self.ctx.get(self.outputs) & self.pulse_mask, 0, "%s power-up outputs" % self.tag)
        await self.read(V.ADDR["events"], "%s power-up events" % self.tag)

    async def drive_inputs(self, invert, valid):
        """a value into every status field and FIFO: random, or the complement of the last one"""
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
        model.fifo_valid = valid
        for n, p in FIFOS.items():
            model.fifo_data[n] = pick(model.fifo_data[n], 16)
            ctx.set(getattr(self.dut, p).data, model.fifo_data[n])
            ctx.set(getattr(self.dut, p).valid, valid)
        await self.clocks(4)
        await self.bus_write(V.ADDR["events"], 0xFFFF)         # a rising status level may have set its event bit
        model.events = 0
        for name in ("record_done", "stream_overrun"):         # two events in one clock; a read must not clear them
            ctx.set(self.event_port(name), 1)
            model.set_event(name)
        await self.clocks(1)
        for name in ("record_done", "stream_overrun"):
            ctx.set(self.event_port(name), 0)
        await self.clocks(3)

    def event_port(self, name):
        block, field, _ = V.EVENT_SOURCES[name]
        return getattr(getattr(self.dut, block + "_status"), field)

    async def read_sweep(self):
        for invert, valid in ((False, 1), (True, 0)):
            await self.drive_inputs(invert, valid)
            for addr in range(256):
                await self.read(addr)
            await self.read(V.ADDR["events"], "%s read sweep: event word after all reads" % self.tag)

    async def write_sweep(self):
        order = list(range(256))
        self.rng.shuffle(order)                                # group words in any order, a high word alone too
        for addr in order:
            await self.write(addr, self.rng.getrandbits(16))
            await self.read(V.ADDR["events"], "%s write %s" % (self.tag, self.model.name_at(addr)))

    async def row_patterns(self):
        """every row with a settings register, all others at known values: a pattern, its complement, the pattern"""
        for r in self.model.rows.values():
            if not r.settings or r.name not in V.ADDR:
                continue
            words = self.model.groups[r.group] if r.group else [r]
            pattern = self.rng.getrandbits(16)
            for invert in (0, 0xFFFF, 0):
                for w in words:
                    data = pattern ^ invert if w is r else self.model.pending.get(w.name, self.model.value[w.name])
                    await self.write(V.ADDR[w.name], data, "%s write %s" % (self.tag, r.name))
                if r.apply == "row":
                    await self.write(V.ADDR["cmd_arm"], 1, "%s write %s" % (self.tag, r.name))

    async def random_walk(self):
        """random writes with random reads between; group words and record starts more often than their share"""
        often = [V.ADDR[r.name] for r in self.rows.values() if (r.group or r.apply) and r.name in V.ADDR]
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
            ctx.set(x.addr, V.ADDR["fifo_a"]); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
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
        by_write = "commit_error"
        for name, bit in V.EVENTS.items():
            if name == by_write:
                continue
            own, other = 1 << bit, next(1 << b for n, b in V.EVENTS.items() if n not in (name, by_write))
            for offset in range(effect - 6, effect + 7):
                await self.bus_write(V.ADDR["events"], 0xFFFF)
                got = await self.clear_with_event(name, offset, own)
                chk(got, own if offset >= effect else 0, "event " + name,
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
        # the commit error comes from a write itself, so it can never share a clock with the clearing write: the two
        # writes directly after each other, in both orders
        own = 1 << V.EVENTS[by_write]
        (low, *_, high), (other_low, *_, other_high) = V.COMMIT[0], V.COMMIT[1]
        for first, second, exp in ((other_low, V.ADDR["events"], 0), (V.ADDR["events"], other_low, own)):
            for idle in range(2, 6):                       # NWE high >= 2 clocks: the strobe filter
                await self.bus_write(V.ADDR["events"], 0xFFFF)
                await self.bus_write(low, 1)
                for addr in (first, second):
                    ctx.set(x.addr, addr); ctx.set(x.d_in, 0xFFFF); ctx.set(x.ncs, 0); ctx.set(x.nwe, 0)
                    await self.clocks(5)
                    ctx.set(x.nwe, 1)
                    await self.clocks(idle)
                ctx.set(x.ncs, 1)
                await self.clocks(8)
                chk((await self.bus_read(V.ADDR["events"]))[0], exp, "event " + by_write,
                    "%s the clear, %d idle clocks" % ("before" if not exp else "after", idle))
                await self.bus_write(high, 0); await self.bus_write(other_high, 0)


def field_checks(rows, bench):
    """width and sign of the settings fields: a sign lost in the table changes no bit on the facade port, but the
    block's arithmetic"""
    for r in rows.values():
        for s in r.settings:
            what, name = "field " + r.name, "%s.%s" % (s.block, s.field)
            place = bench.fields.get((s.block, s.field))
            width = sum(q.width for q in rows.values() for t in q.settings if (t.block, t.field) == (s.block, s.field))
            chk(place and place[1], width, what, name + " width")
            if place:
                shape = Value.cast(getattr(getattr(bench.dut, s.block + "_settings"), s.field)).shape()
                chk(shape.signed, r.signed, what, name + " signed")


def table_check():
    """regmap_v3.check() as a counted row; without a valid table no facade can be built"""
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
    images = (("test caps", V.image_caps(False, test=True)), ("product caps", V.image_caps(False, test=False)),
              ("caps=0", 0))
    for tag, caps in images:
        b = Bench(tag, rows, caps)
        if caps == images[0][1]:
            field_checks(rows, b)
        b.run(b.power_up, b.read_sweep, b.write_sweep, b.row_patterns, b.random_walk)
    b = Bench("test caps", rows, images[0][1])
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
