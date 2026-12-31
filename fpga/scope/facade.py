# Host facade: the MCU's view of the FPGA over the EXMC bus (docs/41, docs/31). A write: the bus is
# sampled once into one register pair (address, data) with a one-clock strobe `wr`, decoded once
# into one strobe per row; everything the write changes (settings, commands, write stream, record
# start, event clear) changes on the same clock edge. A read: one address register, sampled every
# clock and taken at the start of the read strobe; two mux levels; the word is held until the next
# read; FIFO rows pop at its end. Rows: regmap_v3 (docs/46); bit packing: regrecords.pack_words.
# Reset (docs/43): strobes, valid bits, commands and events have it; data that loads under a strobe
# or is read only under a valid bit is reset_less (noreset.py). One clock domain (`core`, top.py).
from functools import reduce
from operator import or_

from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from . import regmap_v3 as rm
from .iface import *
from .regrecords import SETTINGS, STATUS, pack_words
from common.eg4 import keep_reg
from .noreset import holds, read_under

# seg_time has three rows. They all show the time as it was SEG_TIME_LOAD clocks after the last
# write of seg_sel: the setting has its new value 1 clock after the write, the recorder answers 1
# clock later. The next bus access is >= WRITE_GAP_MIN away
SEG_TIME_LOAD = 3
# Settings that keep the reset: a wrong 1 in one of them would start something before the first
# write (a record, the DAC clock, the XY engine, a pulse on the buzzer, aux switch or backlight pin,
# the sleep mode of a converter), or the facade compares the next write with it (run, stop_req: the
# edge that starts a record)
RESET_SETTINGS = ("run", "stop_req", "gen_on", "dmm_aux", "buzzer", "backlight", "sleep", "xy_on")
# Rows that move the signal at the trigger's input: coupling, relay and gain code, offset, digital
# gain and offset. The clamp rows and the GND value change only together with one of them
FRONT_END_ROWS = ("fe_ch1", "fe_ch2", "offset_ch1", "offset_ch2", "gain_a", "gain_b", "adc_ofs_a", "adc_ofs_b")
# a write to one of these rows ends no holdoff and restarts no time of the trigger
THRESHOLD_ROWS = ("trig_hi_ch1", "trig_lo_ch1", "trig_hi_ch2", "trig_lo_ch2")


class Facade(wiring.Component):
    def __init__(self, kind="product", build=0, block_order=()):
        """the host register map (interface v3, docs/46, rows of regmap_v3): one register per W row
        that feeds a settings field, and the settings views over them; kind / build = the image kind
        (docs/developer/46-register-map.md, "image_kind (0x05)", read at 0x05) and commit word (0x06);
        block_order = block names in the design's order (Top: its blocks, then "top"), the order of
        the per-block ports (emitted RTL port order); a block it does not name follows, by name"""
        rm.check()
        self.kind_word, self.build = rm.image_kind_word(kind), build
        # the blocks with a settings port / a status port here = the register table's sinks
        # (regmap_v3 SETTINGS_SINKS, STATUS_SOURCES; "top" = the settings of the clocks: capture
        # phase, clocks.py)
        order = list(block_order)
        in_order = lambda blk: (blk not in order, order.index(blk) if blk in order else 0, blk)
        self.settings_blocks = tuple(sorted(rm.SETTINGS_SINKS, key=in_order))
        self.status_blocks = tuple(sorted(rm.STATUS_SOURCES, key=in_order))
        # the structs of the ports carry the (width, signed) the register table reads from the same
        # source files; a field whose width differs would be cut silently by the `.eq` that fills it
        for role, structs, blocks in (("Settings", SETTINGS, self.settings_blocks), ("Status", STATUS, self.status_blocks)):
            for blk in blocks:
                have = {f: (Shape.cast(fld.shape).width, Shape.cast(fld.shape).signed) for f, fld in data.Layout.cast(structs[blk])}
                assert have == dict(rm.struct_of(blk, role)), "struct of %s %s differs from the register table" % (blk, role)
        # a v3 "Q" row reads the FIFO port of its name; read k = element k
        self.fifo_addrs = {a: r.name for a, r in rm.ROW.items() if r.kind == "Q"}
        ports = {"exmc": In(Exmc), "cmd": Out(Commands), "wstream": Out(WStream)}
        ports.update({"%s_settings" % b: Out(SETTINGS[b]) for b in self.settings_blocks})
        ports.update({"%s_status" % b: In(STATUS[b]) for b in self.status_blocks})
        ports.update({f: In(FifoRead) for f in self.fifo_addrs.values()})
        # a trigger row was written: one of THRESHOLD_ROWS, or another one. High in the first clock
        # of its new value
        ports["thresholds_written"] = Out(1)
        ports["trigger_restart"] = Out(1)
        # a row of FRONT_END_ROWS got another value: high in the second clock of that value
        ports["front_end_changed"] = Out(1)
        super().__init__(ports)

    def elaborate(self, platform):
        m = Module()
        write, waddr, wdata, rd_start, rd_end = self._bus_capture(m)
        self._settings_and_commands(m, write, waddr, wdata)
        rd_addr, events = self._read_mux(m, rd_start, write)
        self._fifo_pops_and_events(m, rd_start, rd_end, rd_addr, events, write, wdata)
        return m

    def _bus_capture(self, m):
        """EXMC strobe filter, write capture and row decode: returns (write, waddr, wdata, rd_start,
        rd_end); write = {row address: high for the one clock of a bus write to that row}, waddr /
        wdata = the address and word"""
        x = self.exmc

        # ---- strobe filter: s[0], s[1] = 2-FF synchroniser, s[2] = previous synchronised value;
        #      `active` follows only two
        # equal samples in a row, so one stray sample inside or between two strobes starts and ends
        # nothing (next to an edge it moves that edge by at most 2 clocks). A strobe and the gap
        # after it must each last 2 clocks. NE0 and the strobe are ANDed before the synchroniser:
        # they never move in opposite directions within one access, and the filter drops a runt
        def strobe(name, low):
            s = Signal(3, name=name + "_s")
            active = Signal(name=name + "_active")
            start, end = s[1] & s[2] & ~active, ~s[1] & ~s[2] & active
            m.d.sync += [s.eq(Cat(low, s[:2])), active.eq((active | start) & ~end)]
            return start, end

        we_start, _ = strobe("we", ~x.ncs & ~x.nwe)
        rd_start, rd_end = strobe("rd", ~x.ncs & ~x.noe)

        # ---- write capture: address and data are taken in the clock after the filtered start of
        # NWE, 32-40 ns after NWE low (docs/developer/41-facade.md, "Bus timing"), on the edge that raises
        # `wr`. There is no strobe-end event, so a write does not depend on the NWE width. waddr /
        # wdata stay until the next write's sample, >= WRITE_GAP_MIN clocks later
        sample_at = Signal()
        waddr = Signal(8, reset_less=True)
        wdata = Signal(16, reset_less=True)
        holds(waddr, wdata)
        wr = Signal()
        m.d.sync += [sample_at.eq(we_start), wr.eq(sample_at)]
        with m.If(sample_at):
            m.d.sync += [waddr.eq(x.addr), wdata.eq(x.d_in)]
        # the one write decode, in two one-hot codes as on the read side: group = address[7:4] with
        # the strobe, low = address[3:0]. A row is the AND of its two bits, so waddr loads the two
        # codes and not one compare per row. Every register a write changes loads at the end of the
        # `wr` clock
        write = {a: Signal(name="write_%s" % r.name) for a, r in rm.ROW.items() if r.kind in "WSTPE"}
        group_hot = {g: Signal(name=f"wr_group_{g:x}_hot") for g in sorted({a >> 4 for a in write})}
        low_hot = Signal(16, name="wr_low_hot")
        m.d.comb += [group_hot[g].eq(wr & (waddr[4:] == g)) for g in group_hot]
        m.d.comb += low_hot.eq(Cat(waddr[:4] == low for low in range(16)))
        m.d.comb += [write[a].eq(group_hot[a >> 4] & low_hot[a & 15]) for a in write]
        return write, waddr, wdata, rd_start, rd_end

    def _settings_and_commands(self, m, write, waddr, wdata):
        """settings registers and records, the record start, commands and the write stream"""
        # one register per W row a block settings field reads, its stored width, named r_<v3 name>
        # (power-up 0). HYPOTHESIS: nothing depends on a power-up value other than 0, as the boot
        # writes every register before it is used; a read of all registers right after power-up
        # compared with the boot's write list would prove it. Nothing writes one before the
        # release, because `wr` is held at 0, so only RESET_SETTINGS have a reset
        native = sorted({a for b in self.settings_blocks for _, rows in rm.NATIVE[b] for a in rows})
        assert set(RESET_SETTINGS) <= {rm.ROW[a].name for a in native}, "RESET_SETTINGS: no such settings row"
        reg = {a: Signal(rm.ROW[a].width, name="r_%s" % rm.ROW[a].name, reset_less=rm.ROW[a].name not in RESET_SETTINGS)
               for a in native}
        holds(*(value for a, value in reg.items() if rm.ROW[a].name not in RESET_SETTINGS))
        # record start (rm.APPLY_EVENTS: any ARM write, run 0 -> 1, stop release 1 -> 0): the write
        # itself. New settings, the new run / stop value, cmd_arm and record_start reach the blocks
        # in one clock (docs/41 "Record start")
        starts = []
        for a, edge in rm.APPLY_EVENTS.items():
            if edge is None:
                starts.append(write[a])
            # a 1-bit W row: compare the written bit with the value now
            else:
                now, new = reg[a][0], wdata[0]
                starts.append(write[a] & ((new & ~now) if edge == "rise" else (~new & now)))
        apply_ev = Signal(name="acq_apply_ev")
        m.d.comb += apply_ev.eq(Cat(*starts).any())
        m.d.sync += self.cmd.record_start.eq(apply_ev)
        # rows whose value waits for a later write: an acquisition setting (rm.APPLY) for the record
        # start, a low word that the block uses at once (rm.STAGED: the 32-bit trigger times) for
        # its high word, so the trigger never runs with half a value. Every other row changes with
        # its own write (the serial pattern and mask words too: they are live); the generator takes
        # its rows with its apply command
        load = {low: write[high] for low, high in rm.STAGED.items()}
        load.update({a: apply_ev for a in rm.APPLY})
        for a, value in reg.items():
            if a in load:
                waiting = Signal(len(value), name="wait_%s" % rm.ROW[a].name, reset_less=True)
                holds(waiting)
                with m.If(write[a]):
                    m.d.sync += waiting.eq(wdata)
                with m.If(load[a]):
                    m.d.sync += value.eq(waiting)
            else:
                with m.If(write[a]):
                    m.d.sync += value.eq(wdata)

        # settings records (native, regmap_v3.NATIVE): each field = the registers of its rows, low
        # word first
        for b in self.settings_blocks:
            view = getattr(self, b + "_settings")
            for f, rows in rm.NATIVE[b]:
                m.d.comb += getattr(view, f).eq(Cat(*(reg[a] for a in rows)))

        # a write to any settings row of the trigger window but the thresholds restarts the qualifier
        # (docs/developer/33-trigger.md, "New inside")
        thresholds = sorted(a for a in reg if rm.ROW[a].name in THRESHOLD_ROWS)
        restarts = sorted(a for a in reg if rm.ROW[a].owner == "trigger" and a not in thresholds)
        m.d.sync += [self.thresholds_written.eq(Cat(*(write[a] for a in thresholds)).any()),
                     self.trigger_restart.eq(Cat(*(write[a] for a in restarts)).any())]
        # The firmware writes the front end at every start of a record, so only another value counts
        # (docs/developer/33-trigger.md, "New inside"). wdata holds after the write; the compare
        # with the register loads at the clock edge that changes the register, so it sees the old value
        changes = []
        for name in FRONT_END_ROWS:
            a = rm.ADDR[name]
            written, differs = Signal(name=f"{name}_written"), Signal(name=f"{name}_differs")
            m.d.sync += [written.eq(write[a]), differs.eq(wdata[:len(reg[a])] != reg[a])]
            changes.append(written & differs)
        m.d.sync += self.front_end_changed.eq(Cat(*changes).any())

        # commands (regmap_v3.COMMANDS): one clock per write of their S row
        for a, field in rm.COMMANDS.items():
            m.d.sync += getattr(self.cmd, field).eq(write[a])
        # write stream (regmap_v3.WSTREAM: data words, pointers, gen_jump): the word at its own v3
        # address. `data` also carries the word of a command, from the command's clock until the
        # next write (gen.py). waddr / wdata hold until the next write, so they are the address and
        # data of the stream while `valid` is high
        m.d.sync += self.wstream.valid.eq(Cat(*(write[a] for a in rm.WSTREAM)).any())
        m.d.comb += [self.wstream.addr.eq(waddr), self.wstream.data.eq(wdata)]

    def _segment_time(self, m, live, write):
        """the recorder status with seg_time held from one write of seg_sel to the next (SEG_TIME_LOAD)"""
        load = Signal(SEG_TIME_LOAD, name="seg_time_load")
        held = Signal(len(live.seg_time), name="seg_time_held", reset_less=True)
        holds(held)
        m.d.sync += load.eq(Cat(write[rm.ADDR["seg_sel"]], load[:-1]))
        with m.If(load[-1]):
            m.d.sync += held.eq(live.seg_time)
        status = Signal(STATUS["recorder"], name="recorder_status_held")
        m.d.comb += [status.eq(live), status.seg_time.eq(held)]
        return status

    def _read_mux(self, m, rd_start, write):
        """read words, the read address and the read mux; returns (rd_addr, events)"""
        x = self.exmc
        # ---- the readable rows {address: word}; every other address reads 0 and never pops a FIFO
        rwords = {}
        # the status row 0x0E holds bits of several blocks
        for b in self.status_blocks:
            status = getattr(self, b + "_status")
            if b == "recorder":
                status = self._segment_time(m, status, write)
            for a, w in pack_words(b, status).items():
                rwords[a] = rwords[a] | w if a in rwords else w
        # BRAM outputs registered before the read mux (unregistered, the path dob -> 9 LUTs ->
        # rd_word does not fit one clock); one clock more after a pop
        for a, f in self.fifo_addrs.items():
            data_q = Signal(16, name=f"{f}_data_q", reset_less=True)
            m.d.sync += data_q.eq(getattr(self, f).data)
            rwords[a] = data_q
        # events (0x0F): sticky bits, driven in _fifo_pops_and_events; a bit number without an event
        # reads 0
        events = Signal(max(rm.EVENTS.values()) + 1, name="v3_events")
        own_reads = {rm.ADDR["map_rev"]: Const(rm.MAP_REV, 16), rm.ADDR["image_kind"]: Const(self.kind_word, 16),
                     rm.ADDR["build"]: Const(self.build, 16), rm.ADDR["events"]: events}
        assert not set(own_reads) & set(rwords), "own read row on a block read row"
        rwords.update(own_reads)
        assert not set(rwords) & set(rm.STROBE_PATH), "facade term on a strobe-path row (pads.py answers it)"

        # ---- read address: sampled every clock; the start of a read takes the value sampled 16-24
        # ns after NOE fell (the firmware sets the address up 25 ns before NOE falls, EXMC mode A,
        # docs/41), decoded into two one-hot codes: group = address[7:4], low = address[3:0].
        # One-hot, so both mux levels are AND-OR: a binary 16:1 mux needs 5 LUT levels and the
        # whole mux in one clock is too long, neither fits one clock
        rd_addr = Signal(8, reset_less=True)
        read_under(rd_start, rd_addr)
        m.d.sync += rd_addr.eq(x.addr)
        groups = sorted({a >> 4 for a in rwords})
        group_hot = {g: Signal(name=f"rd_group_{g:x}_hot", reset_less=True) for g in groups}
        holds(*group_hot.values())
        with m.If(rd_start):
            m.d.sync += [group_hot[g].eq(rd_addr[4:] == g) for g in groups]
        # the low code in one kept copy per 4 groups (a single copy drives too many loads over too
        # many tiles to meet timing)
        low_hot = {}
        for quad in sorted({g >> 2 for g in groups}):
            low_hot[quad] = Signal(16, name=f"rd_low_hot_q{quad}")
            now = Cat(rd_addr[:4] == low for low in range(16))
            kept = keep_reg(m, f"rd_low_hot{quad}", Mux(rd_start, now, low_hot[quad]))
            holds(kept)
            m.d.comb += low_hot[quad].eq(kept)
        # ---- read mux: clock 1 after the start: one word per group; clock 2: the word of the
        #      group, held until the next read
        read_at, pick_at = Signal(name="read_at"), Signal(name="pick_at")
        m.d.sync += [read_at.eq(rd_start), pick_at.eq(read_at)]
        read_under(read_at, *(rwords[a] for a in self.fifo_addrs))
        group_word = {g: Signal(16, name=f"rd_group_{g:x}", reset_less=True) for g in groups}
        rd_word = Signal(16, reset_less=True)
        holds(*group_word.values(), rd_word)
        pick = lambda terms: reduce(or_, (Mux(hot, word, 0) for hot, word in terms))
        with m.If(read_at):
            for g in groups:
                m.d.sync += group_word[g].eq(pick([(low_hot[g >> 2][a & 15], w) for a, w in sorted(rwords.items())
                                                   if a >> 4 == g]))
        with m.If(pick_at):
            m.d.sync += rd_word.eq(pick([(group_hot[g], group_word[g]) for g in groups]))
        m.d.comb += [x.d_out.eq(rd_word), x.d_oe.eq(~x.ncs & ~x.noe)]
        return rd_addr, events

    def _fifo_pops_and_events(self, m, rd_start, rd_end, rd_addr, events, write, wdata):
        """FIFO pops and underrun, the sticky v3 event bits"""
        # v3 event: a FIFO read that returns no valid element
        underrun = []
        # address match registered at the start (no compare before the pop)
        for a, f in self.fifo_addrs.items():
            port = getattr(self, f)
            at_fifo = Signal(name=f"read_is_{f}")
            # a pop needs a settled address: the last two samples (8-16 and 16-24 ns after NOE fell)
            # both name this FIFO. One wrong sample while the address moves pops nothing
            named = rd_addr == a  # absent rows are not in fifo_addrs: never popped
            named_before = Signal(name=f"rd_addr_was_{f}")
            m.d.sync += named_before.eq(named)
            # valid of the element this read returns: data_q loads port.data on the rd_start edge
            # and the read_at edge moves that value into the mux; valid_q loads port.valid on the
            # same rd_start edge, so it is the valid of that element. Pop and underrun judge it, not
            # the live valid at rd_end: an element arriving after its data was taken stays in the
            # FIFO and the read counts as an underrun
            valid_q = Signal(name=f"{f}_valid_q")
            with m.If(rd_start):
                m.d.sync += [at_fifo.eq(named & named_before), valid_q.eq(port.valid)]
            # The facade owns the pop decision (no source-side read budget): a read pops when its
            # element was valid at rd_start. The source acts on pop & valid only (prefetch.py
            # HeadFifo `popped`), so a pop while the live valid has dropped (between rd_start and
            # rd_end, e.g. a FIFO reset) removes nothing: that read returned an element the FIFO no
            # longer holds = underrun, like a read of an empty FIFO
            m.d.comb += port.pop.eq(rd_end & at_fifo & valid_q)
            underrun.append((rd_end & at_fifo & ~valid_q) | (port.pop & ~port.valid))
        # events (regmap_v3.EVENT_BLOCKS): a one-clock pulse of a block's status record or of the
        # facade sets its bit, writing 1 clears it. The pulses are registered first (FIFO valid and
        # the span swap compare in front of the sticky bits do not fit one clock). An event that
        # meets its clear stays set
        internal = {"fifo_underrun": Cat(*underrun).any()}
        event_set = Signal(len(events), name="v3_event_set")
        for name, blk in rm.EVENT_BLOCKS.items():
            pulse = internal[name] if blk == "facade" else getattr(getattr(self, blk + "_status"), name)
            m.d.sync += event_set[rm.EVENTS[name]].eq(pulse)
        clear = Mux(write[rm.ADDR["events"]], wdata[:len(events)], 0)
        m.d.sync += events.eq((events & ~clear) | event_set)
