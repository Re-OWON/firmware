# Host facade: the MCU's view of the FPGA over the EXMC bus (spec docs/41; interfaces docs/31 §6, §7).
# Write side: EXMC write capture, one register per written v3 settings row (W) at its own address, COMMIT staging of
# multi-word groups, the pending copies of the acquisition settings (APPLY), commands (S rows) and the write stream
# (T / P rows, gen_jump) to the blocks.
# Read side: the read mux (frozen per read strobe; no facade snapshot: cmd_stats_snap latches in stats), the FIFO pops,
# the interface v3 status and event words. The host register decode comes from regmap_v3 (docs/46; the one
# register table, D-ONE-VERSION). Bit packing = iface.pack_words.
# One clock domain (sync = `core` in top.py). Register window: the whole bus. Verification: fpga/verify/facade/.
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from . import regmap_v3 as rm
from .iface import *
from .eg4 import keep_reg

FIFO_OF = {"fifo_a": "fifo_ch1", "fifo_b": "fifo_ch2", "shot_fifo": "shot"}   # v3 "Q" row -> FIFO port; read k = element k
FIFO_SOURCES = tuple(FIFO_OF.values())
# Bus timing in numbers: docs/41 section 2
WR_SAMPLE = 1                       # clocks after the filtered NWE fall: address/data taken 32-40 ns after NWE low, on the
                                    # edge that raises `wr`


class Facade(wiring.Component):
    def __init__(self, caps=0, build=0, block_order=()):
        """the host register map over one register per W row / the settings views over regmap_v3
        (interface v3, docs/46); caps / build = the caps word (docs/46 §3) and commit word (0x06) of the image;
        block_order = block names in the design's order (Top: its blocks, then "top"), the order of the per-block ports
        (emitted RTL port order); a block it does not name follows, by name"""
        rm.check()
        self.caps, self.build = caps, build
        # the blocks with a settings port / a status port here = the register table's sinks (regmap_v3 SETTINGS_SINKS,
        # STATUS_SOURCES; "top" = the settings of the clocks: capture phase, clocks.py)
        order = list(block_order)
        in_order = lambda blk: (blk not in order, order.index(blk) if blk in order else 0, blk)
        self.settings_blocks = tuple(sorted(rm.SETTINGS_SINKS, key=in_order))
        self.status_blocks = tuple(sorted(rm.STATUS_SOURCES, key=in_order))
        # the rows of this image (one rule, regmap_v3 CAPS): a caps-gated row whose bit is clear is not built, reads 0
        # (the read address is cleaned to 0x00) and ignores writes (no register, no command); a settings field on it
        # reads 0, its FIFO port is never popped
        self.present = {a for a in rm.V3 if rm.has_row(a, caps)}
        q_rows = {a: FIFO_OF[r.name] for a, r in rm.ROW.items() if r.kind == "Q"}
        assert sorted(q_rows.values()) == sorted(FIFO_SOURCES), "FIFO ports = the v3 Q rows"
        self.fifo_addrs = {a: f for a, f in q_rows.items() if a in self.present}
        assert tuple(Commands.members) == rm.COMMAND_FIELDS, \
            "Commands = regmap_v3.COMMAND_FIELDS (S rows + the apply event record_start)"
        ports = {"exmc": In(Exmc), "cmd": Out(Commands), "wstream": Out(WStream)}
        ports.update({"%s_settings" % b: Out(settings_layout(b)) for b in self.settings_blocks})
        ports.update({"%s_status" % b: In(status_layout(b)) for b in self.status_blocks})
        ports.update({f: In(FifoRead) for f in FIFO_SOURCES})
        self.apply_rows = rm.APPLY
        super().__init__(ports)

    def elaborate(self, platform):
        m = Module()
        rd_start, rd_end, waddr, wdata, wr, w_low, w_high = self._bus_capture(m)
        self._register_bank(m, wr, waddr, wdata)
        rd_addr, rd_word, events = self._read_mux(m, rd_start)
        self._events(m, rd_start, rd_end, rd_addr, rd_word, events, wr, waddr, wdata, w_low, w_high)
        return m

    def _bus_capture(self, m):
        """EXMC strobe synchronisers and the write capture: returns (rd_start, rd_end, waddr, wdata, wr, w_low, w_high)"""
        x = self.exmc

        # ---- strobe filter: s[0], s[1] = 2-FF synchroniser, s[2] = previous synchronised value; `active` follows only two
        # equal samples in a row, so one stray sample inside or between two strobes starts and ends nothing (next to an
        # edge it moves that edge by at most 2 clocks). A strobe and the gap after it must each last 2 clocks. NE0 and the
        # strobe are ANDed before the synchroniser: they never move in opposite directions within one access, and the
        # filter drops a runt
        def strobe(name, low):
            s = Signal(3, name=name + "_s")
            active = Signal(name=name + "_active")
            start, end = s[1] & s[2] & ~active, ~s[1] & ~s[2] & active
            m.d.sync += [s.eq(Cat(low, s[:2])), active.eq((active | start) & ~end)]
            return start, end

        we_start, _ = strobe("we", ~x.ncs & ~x.nwe)
        rd_start, rd_end = strobe("rd", ~x.ncs & ~x.noe)

        # ---- write capture: sample WR_SAMPLE clocks after the start; one `wr` event, raised on the sample edge -------
        # (no strobe-end event, so a write does not depend on the NWE width; waddr / wdata stay stable from the `wr` clock
        # until the next write's sample, >= WRITE_GAP_MIN clocks)
        sample_at = Signal(WR_SAMPLE)
        waddr = Signal(8)
        wdata = Signal(16)
        wr = Signal()
        m.d.sync += [sample_at.eq(Cat(we_start, sample_at[:-1])), wr.eq(sample_at[-1])]
        # COMMIT group membership of the written address, loaded with waddr (same source, same enable, so each flag
        # equals its waddr compare in every clock; review 2026-12-13 S4-4 timing path D1: the waddr compares over every
        # COMMIT word fed v3_event_set in one clock and failed the capture clock once COMMIT grew to 6 groups / 13
        # words). Load point: the sample_at[-1] clock; use: the `wr` clock one later and every clock until the next
        # sample. Power-up 0 = waddr 0x00, in no group. Built from regmap_v3.COMMIT: a new group needs no edit here
        w_low = {g: Signal(name="w_low_%02x" % g[-1]) for g in rm.COMMIT}      # written address = a low word of g
        w_high = {g: Signal(name="w_high_%02x" % g[-1]) for g in rm.COMMIT}    # written address = g's high word
        with m.If(sample_at[-1]):
            m.d.sync += [waddr.eq(x.addr), wdata.eq(x.d_in)]
            for g in rm.COMMIT:
                m.d.sync += [w_low[g].eq(Cat(x.addr == a for a in g[:-1]).any()), w_high[g].eq(x.addr == g[-1])]
        return rd_start, rd_end, waddr, wdata, wr, w_low, w_high

    def _register_bank(self, m, wr, waddr, wdata):
        """settings registers, COMMIT staging, APPLY pending copies, direct writes, settings views, commands and the
        write stream (all driven from the captured write: wr / waddr / wdata)"""
        # ---- settings registers: one per W row a block settings field reads, its stored width, named r_<v3 name>
        # (power-up 0, HYPOTHESIS: the stock power-up values are not observable before the boot writes)
        native = sorted({a for b in self.settings_blocks for sl in rm.native_sources(b).values() for a, w in sl
                         if a in self.present})
        reg = {a: Signal(rm.ROW[a].width, name="r_%s" % rm.ROW[a].name) for a in native}
        # one local write copy per owner window, placed near its registers: the shared wdata / wr -> *_settings routes
        # missed timing (keep_reg: synthesis does not merge the copies back; plain kept wires were merged).
        # wr_local, waddr_local, wdata_local = wr, waddr, wdata one clock later (the three copies load on the same edge,
        # so the local triple is the shared one delayed by one clock): a direct settings register is written one clock
        # after the shared-path `wr` users (commands, write stream, stages, pending copies, APPLY event). On an APPLY
        # event write to a direct row (run / stop) the pending copies reach their registers one clock before the run /
        # stop value itself (the consumers see the new settings first).
        # COMMIT groups: a low word is held here; the block sees nothing until the highest word's write, which writes
        # every word of the group in the same clock (an APPLY group keeps the stage; its high word moves the whole
        # group into the pending copies)
        apply_rows = self.apply_rows
        staged = {la: Signal(16, name="stage_%02x" % la) for g in rm.COMMIT for la in g[:-1]}
        commit_low = {g[-1]: g[:-1] for g in rm.COMMIT if not set(g) & set(apply_rows)}
        for la, st in staged.items():
            with m.If(wr & (waddr == la)):
                m.d.sync += st.eq(wdata)
        # APPLY rows (docs/46 §4, row 0x10): an APPLY row write lands in its pending copy (a COMMIT group: all words at
        # its high word). The apply event is the record-start bus write itself (rm.APPLY_EVENTS: any 0x10 ARM write,
        # run 0 -> 1, stop release 1 -> 0), seen here in its `wr` clock: every pending copy reaches its register on the
        # same edge as the registered commands (cmd.cmd_arm, cmd.record_start), one clock BEFORE a run / stop row's own
        # value (direct rows are written from the local copy one clock later, see above). The recorder restarts on
        # cmd.record_start (no run / stop edge detector of its own), so it never starts a record with old settings.
        # No other write shares that clock. Every ARM write starts a new record, changed settings or not.
        assert rm.APPLY_EVENTS.get(0x10, 0) is None, "cmd.record_start covers every ARM (0x10 any write)"
        start_hits = []
        for ea, edge in sorted(rm.APPLY_EVENTS.items()):
            hit = wr & (waddr == ea)
            if edge is not None:                 # a 1-bit W row: compare the written bit with its register (the value now)
                now, new = reg[ea][0], wdata[0]
                hit = hit & ((new & ~now) if edge == "rise" else (~new & now))
            start_hits.append(hit)
        apply_ev = Signal(name="acq_apply_ev")
        m.d.comb += apply_ev.eq(Cat(*start_hits).any())
        m.d.sync += self.cmd.record_start.eq(apply_ev)   # registered with the write, as every command
        if apply_rows:
            pend = {ca: Signal(16, name="pend_%02x" % ca) for ca in apply_rows}
            group_of = {a: g for g in rm.COMMIT for a in g}
            for ca, pr in pend.items():
                g = group_of.get(ca)
                if g is None:
                    with m.If(wr & (waddr == ca)):
                        m.d.sync += pr.eq(wdata)
                elif ca == g[-1]:
                    with m.If(wr & (waddr == ca)):
                        m.d.sync += pr.eq(wdata)
                        m.d.sync += [pend[la].eq(staged[la]) for la in g[:-1]]
            with m.If(apply_ev):
                for ca in apply_rows:
                    m.d.sync += reg[ca].eq(pend[ca][:len(reg[ca])])
        # direct writes: a register write = its row's stored bits; a COMMIT high word also writes its staged low words
        direct = [a for a in native if a not in staged and a not in apply_rows]
        for owner in sorted({rm.owner(a) for a in direct}):
            rows = [a for a in direct if rm.owner(a) == owner]
            wr_local = keep_reg(m, "wr_%s" % owner, wr)
            waddr_local = keep_reg(m, "waddr_%s" % owner, waddr)
            wdata_local = keep_reg(m, "wdata_%s" % owner, wdata)
            with m.If(wr_local):
                with m.Switch(waddr_local):
                    for a in rows:
                        with m.Case(a):
                            for la in commit_low.get(a, ()):       # all words of the group in one clock
                                m.d.sync += reg[la].eq(staged[la][:len(reg[la])])
                            m.d.sync += reg[a].eq(wdata_local[:len(reg[a])])

        # settings records (native, regmap_v3.NATIVE): each field = the registers of its rows, low word first
        for b in self.settings_blocks:
            view = getattr(self, b + "_settings")
            for f, sl in rm.native_sources(b).items():
                if all(a in reg for a, w in sl):     # a field on absent rows stays 0 (regmap_v3 check: wholly in or out)
                    m.d.comb += getattr(view, f).eq(Cat(*(reg[a] for a, w in sl)))

        # ---- commands and write streams: with the register update, one clock after `wr` ------------------------------
        # commands (regmap_v3.COMMANDS): one clock per write of their S row
        for a, field in rm.COMMANDS.items():
            if a in self.present:                    # an absent S row: its command stays 0
                m.d.sync += getattr(self.cmd, field).eq(wr & (waddr == a))
        # write stream (regmap_v3.WSTREAM: data words, pointers, gen_jump): the word at its own v3 address
        m.d.sync += [self.wstream.valid.eq(wr & Cat(*(waddr == a for a in rm.WSTREAM)).any()),
                     self.wstream.addr.eq(waddr), self.wstream.data.eq(wdata)]

    def _read_mux(self, m, rd_start):
        """read window: status / event words, the cleaned read address and the three-level read mux; returns
        (rd_addr, rd_word, events)"""
        x = self.exmc
        rwords = {}
        for b in self.status_blocks:
            rwords.update(pack_words(b, getattr(self, b + "_status")))
        rwords = {a: w for a, w in rwords.items() if a in self.present}   # absent rows: not readable (read 0)
        for a, f in self.fifo_addrs.items():         # BRAM outputs registered before the read mux (unregistered, dob ->
            data_q = Signal(16, name=f"{f}_data_q")  # 9 LUTs -> rd_word took 10.5 ns); one clock more after a pop
            m.d.sync += data_q.eq(getattr(self, f).data)
            rwords[a] = data_q
        assert 0x00 not in rwords                    # an unreadable address (cleaned to 0x00 below) = 0x0000
        rwords[0x00] = Const(0, 16)
        # the facade's own rows (base rows docs/46 §1, §3): status = levels, no side effect
        # (the status row's block fields packed above are replaced by the whole word); events = sticky bits set by event
        # pulses, writing 1 clears the bit, driven at the end
        addr_of = rm.ADDR
        events = Signal(len(rm.EVENTS), name="v3_events")
        status_word = Signal(16, name="v3_status")
        # status bits: the block fields on the status row (regmap_v3.STATUS_FIELDS: stopped, done_any, trig_wait,
        # take_ready, span_pending), each from its block's status record
        for f, (blk, rows, lsb, width, sg) in rm.STATUS_FIELDS.items():
            if rows == (addr_of["status"],):
                m.d.comb += status_word[lsb:lsb + width].eq(getattr(getattr(self, blk + "_status"), f))
        own_reads = {addr_of["map_rev"]: Const(rm.MAP_REV, 16), addr_of["caps"]: Const(self.caps, 16),
                     addr_of["build"]: Const(self.build, 16), addr_of["status"]: status_word,
                     addr_of["events"]: events}
        assert not set(own_reads) - {addr_of["status"]} & set(rwords), "own read row on a block read row"
        rwords.update(own_reads)
        assert not set(rwords) & set(rm.STROBE_PATH), "facade term on a strobe-path row (pads.py answers it)"

        # read address, registered every clock through the row decode: a readable row = itself, any other address -> 0x00
        # (reads 0; never a FIFO pop). rd_start loads the value sampled 16-24 ns after NOE fell; the firmware sets the
        # address up 25 ns before NOE falls (EXMC mode A, docs/41 section 2)
        rd_addr = Signal(8, name="rd_addr_clean")
        with m.Switch(x.addr):
            for a in sorted(rwords):
                with m.Case(a):
                    m.d.sync += rd_addr.eq(a)
            with m.Default():
                m.d.sync += rd_addr.eq(0x00)
        raddr = Signal(8)                    # taken at the filtered NOE start
        read_at = Signal()                   # clock after the start: per group mux registered
        pick_at = Signal()                   # one clock later: group select registered, then frozen (the 61:1 mux
        rd_word = Signal(16)                 # in one clock took 10.57 ns; 2 of the 12 clocks between NOE fall and data taken)
        # level 1: per address group raddr[7:4] the 16:1 mux by raddr[3:0], registered at read_at
        group_word = {}
        for a in sorted(rwords):
            group_word.setdefault(a >> 4, Signal(16, name=f"rd_group_{a >> 4:x}"))
        # low address one-hot, registered with raddr, so each group word is an AND-OR of its 16 words (a binary 16:1
        # mux by raddr[0:4] -> rd_group took 5 LUT levels and missed timing).
        # One kept copy per 4 groups, loaded at rd_start (a single copy fanned out to 17-63 loads over 22 tiles and
        # its routes missed timing); same load point, same value every clock
        low_dec = Cat(rd_addr[0:4] == low for low in range(16))
        low_hot_copy = {}
        for quad in sorted({grp >> 2 for grp in group_word}):
            copy_q = Signal(16, name=f"rd_low_hot_q{quad}")
            m.d.comb += copy_q.eq(keep_reg(m, f"rd_low_hot{quad}", Mux(rd_start, low_dec, copy_q)))
            low_hot_copy[quad] = copy_q
        with m.If(read_at):
            for grp, w in group_word.items():        # a low address without a readable row: no term (reads 0; raddr is
                word = Const(0, 16)                  # cleaned, so only 0x00 = 0 reaches here; docs/41: unmapped reads 0)
                for low in range(16):
                    if (grp << 4) + low in rwords:
                        word = word | Mux(low_hot_copy[grp >> 2][low], rwords[(grp << 4) + low], 0)
                m.d.sync += w.eq(word)
        # level 2: group select one-hot, registered at read_at, so the group words AND-OR (a binary 16:1 group mux
        # -> rd_word took 5 LUT levels and missed timing); raddr is a readable row or 0x00 (group 0 exists), so a group
        # always hits; no hit would read 0 (review F5 / B4: the former 0xFFFF idle term never acted)
        group_hot = {grp: Signal(name=f"rd_group_{grp:x}_hot") for grp in group_word}
        mux = Const(0, 16)
        for grp, w in group_word.items():
            mux = mux | Mux(group_hot[grp], w, 0)
        # no 32-bit pair snapshot here: the stats rows (the only 2-word read groups) hold the last cmd_stats_snap in
        # stats.py, so their high and low words read in any order belong together
        m.d.sync += [read_at.eq(rd_start), pick_at.eq(read_at)]
        with m.If(rd_start):
            m.d.sync += raddr.eq(rd_addr)
        with m.If(read_at):
            m.d.sync += [group_hot[grp].eq(raddr[4:8] == grp) for grp in group_word]
        with m.If(pick_at):
            m.d.sync += rd_word.eq(mux)
        return rd_addr, rd_word, events

    def _events(self, m, rd_start, rd_end, rd_addr, rd_word, events, wr, waddr, wdata, w_low, w_high):
        """FIFO pops and underrun, commit error, the registered event sources and the sticky v3 event bits"""
        x = self.exmc
        addr_of = rm.ADDR
        underrun = []                                  # v3 event: a FIFO read that returns no valid element
        for a, f in self.fifo_addrs.items():           # address match registered with raddr (no compare before the pop)
            port = getattr(self, f)
            at_fifo = Signal(name=f"raddr_is_{f}")
            # a pop needs a settled address: the last two samples (8-16 and 16-24 ns after NOE fell) both name this FIFO.
            # One wrong sample while the address moves pops nothing
            named = rd_addr == a                       # cleaned address (an unreadable address never pops)
            named_before = Signal(name=f"rd_addr_was_{f}")
            m.d.sync += named_before.eq(named)
            # valid of the element this read returns (review F1 / EXMC-FACADE D6): data_q loads port.data on the
            # rd_start edge and the read_at edge moves that data_q value into rd_group; valid_q loads port.valid on the
            # same rd_start edge, so it is the valid of that element (= the valid registered with data_q, held from
            # read_at on). Pop and underrun judge it, not the live valid at rd_end: an element arriving after its data
            # was taken stays in the FIFO and the read counts as an underrun (before: popped unread, no event)
            valid_q = Signal(name=f"{f}_valid_q")
            with m.If(rd_start):
                m.d.sync += [at_fifo.eq(named & named_before), valid_q.eq(port.valid)]
            # The facade owns the pop decision (no source-side read budget): a read pops when its element was valid
            # at rd_start. The source acts on pop & valid only (readout.py `popped`), so a pop while the live valid
            # has dropped (between rd_start and rd_end, e.g. a FIFO reset) removes nothing: that read returned an
            # element the FIFO no longer holds = underrun, like a read of an empty FIFO
            m.d.comb += port.pop.eq(rd_end & at_fifo & valid_q)
            underrun.append((rd_end & at_fifo & ~valid_q) | (port.pop & ~port.valid))
        # commit error (docs/46 §3, events bit 5): a COMMIT group's low word staged, then a word of another COMMIT group written
        # before this group's high word; the staged word stays (the high word still commits it)
        commit_error = Signal(name="v3_commit_error")
        errors = []
        pendings = {}
        for g in rm.COMMIT:
            pending = pendings[g] = Signal(name="commit_pending_%02x" % g[-1])
            # membership flags (loaded with waddr, see w_low / w_high) instead of the per-word waddr compares
            other_group_write = wr & Cat(w_low[h] | w_high[h] for h in rm.COMMIT if h != g).any()
            errors.append(pending & other_group_write)
            with m.If(wr & w_low[g]):
                m.d.sync += pending.eq(1)
            with m.If(wr & w_high[g]):
                m.d.sync += pending.eq(0)
        m.d.comb += commit_error.eq(Cat(*errors).any())
        # event sources (regmap_v3.EVENT_SOURCES): a field of a block's status record (a one-clock pulse, or the rising
        # edge of a level: its previous value kept here, e.g. take_ready_before) or a facade-internal pulse
        internal = {"fifo_underrun": Cat(*underrun).any(), "commit_error": commit_error}
        event_src = {}
        for name, (blk, sig, edge) in rm.EVENT_SOURCES.items():
            value = internal[sig] if blk == "facade" else getattr(getattr(self, blk + "_status"), sig)
            if edge == "rise":
                before = Signal(name=sig + "_before")
                m.d.sync += before.eq(value)
                value = value & ~before
            event_src[name] = value
        # event sources and the W1C clear registered before the sticky bits (D2 review D25: unregistered, the commit
        # error compares (waddr against every COMMIT word), the readout's FIFO valid / READY decode (underrun, take
        # ready edge), compose's span_swap XOR and the clear compare fed v3_events in one clock, and a cap125 path into
        # it failed pnr280 by 0.2 ns nominal / 0.5 ns conservative). Load point: every clock; the bits set / clear one
        # clock later (8 ns), invisible to the MCU (accesses are >= WRITE_GAP_MIN clocks apart). Set and clear keep their order: an
        # event in the clearing clock stays set
        assert set(event_src) == set(rm.EVENT_SOURCES), "event sources = regmap_v3.EVENT_SOURCES"
        event_set = Signal(len(events), name="v3_event_set")
        for name, bit in rm.EVENTS.items():
            m.d.sync += event_set[bit].eq(event_src[name])
        clear = Signal(len(events), name="v3_event_clear")
        m.d.sync += clear.eq(Mux(wr & (waddr == addr_of["events"]), wdata[:len(events)], 0))
        m.d.sync += events.eq((events & ~clear) | event_set)
        m.d.comb += [x.d_out.eq(rd_word), x.d_oe.eq(~x.ncs & ~x.noe)]
        # simulation handles for the facade tb (tb_v3 commit rows: membership flags vs waddr, commit clocks, event
        # trace); plain Python references, no logic
        self.commit_probe = {"waddr": waddr, "wr": wr, "w_low": w_low, "w_high": w_high, "pending": pendings,
                             "commit_error": commit_error, "event_set": event_set, "events": events}
