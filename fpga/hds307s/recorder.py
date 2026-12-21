# Recorder (spec docs/34): owns the record slots (docs/31 §3). Writes the rec stream through a 32-element delay line
# into the current slot as a ring, arms the trigger once the pre-trigger part is in, ends the record at trigger idx +
# post (sticky equality), hands DONE records to the readers by take/release. Deep mode (slots=1): one record over the
# whole store; a slots build switches to it while the depth needs more than one slot (deep_req). A stop request ends a
# deep record at once (STOP-DEEP D1): the record in flight becomes DONE as far as written (info short = the elements
# missing to its nominal end, v3 0x5C), so the one store always holds a record to show after STOP.
# Segmented memory (S4-6 D1/D2, slots build only): seg_log2 = n >= 1 (v3 0x1B, not in roll nor deep) makes a record
# start fill segments 0 .. 2^n - 1 of 65536 >> n bytes in order (each a normal triggered ring record), then hold
# (single_hold); seg_count (v3 0x1C) counts the finished ones. The sequence lives in slot 0 (slot 1 FREE, as deep);
# per-segment info + a 40-bit trigger timestamp sit in one 16-deep LUT RAM table (no BRAM).
# Clock domain: core. Ports: rec (RecStream) from the front end, trig (TriggerPort), store_wr (StoreWrite) to the store,
# one SlotPort per reader (iface.READERS); settings = the native recorder record (register window 0x10-0x1F, docs/46 §4);
# status record: stopped / done_any = interface v3 status [0] / [1], the event pulse record_done = event [0] to the
# facade.
# Code layout: elaborate runs one method per part (delay line, slot table, record registers, layout request, run
# control, record order, segment state / table, takes, start rule, arm / lengths, write stage, record FSM, done
# broadcast, status), in signal-creation and statement order. The parts share their signals through one _Signals
# namespace; each method's docstring names what it reads (in), publishes (out) and assigns of other parts (drives).
# Verification: fpga/verify/recorder/.
from types import SimpleNamespace

from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import carry, lut_ram

FREE, DONE = 0, 1                           # slot states, one bit (the FILLING slot is not stored: Recorder `state`)
IDLE, FILL, FINISH, WAIT = range(4)         # record phases (Recorder `phase`)
PRE_ADD = 16                                # pre-trigger elements = {0x16,0x15} + 16 (HYPOTHESIS, ../docs/10 cap_len_cfg_h)
POST_ADD = 7                                # last element = trigger + 0x17 + 7 in elements (stock x_depth window; ../docs/14
                                            # +29 is the rca count at the BRAM write = + ~21 clocks pad-to-write latency)

# segment table entry (Recorder._segment_table, one LUT RAM word per finished segment): the RecordInfo fields a host
# take of segment k answers, plus the 40-bit trigger timestamp {ts_hi, ts_lo} (v3 0x54-0x56). Field order = bit order
SegEntry = data.StructLayout({
    "trig_elem": ELEM_BITS,
    "start_elem": ELEM_BITS,
    "length": ELEM_BITS + 1,
    "fmt": 2,
    "ts_lo": 20,                            # timestamp bits 19:0 (ts_lat_lo)
    "ts_hi": 20,                            # timestamp bits 39:20 (ts_hi_fix)
    "trig_lane": 1,
})


class _Signals(SimpleNamespace):
    """The signals one Recorder.elaborate shares between its parts: geometry (S slots, SB bytes per slot, PB / PD byte
    pointer bits of a slot / deep record), ports (the readers' SlotPorts), then every part's outputs (put)."""

    def put(self, **signals):
        assert not signals.keys() & vars(self).keys(), f"published twice: {signals.keys() & vars(self).keys()}"
        vars(self).update(signals)


class Recorder(wiring.Component):
    SKIP = TRIG_LATENCY_MAX + 3             # delayed elements dropped after a record start (old-setting elements; +1 for e_elem)
    GRACE = 8                               # clocks after `done` before a new start (readers take the newest in time)

    def __init__(self, slots=SLOTS_MAX):
        # slots: power of two <= SLOTS_MAX; 1 = deep mode (one record over the whole store, docs/34 §2)
        assert 1 <= slots <= SLOTS_MAX and slots & (slots - 1) == 0
        self.slots = slots
        self.slot_bytes = (1 << STORE_ADDR_BITS) // slots
        super().__init__({
            "rec": In(RecStream),
            "trig": In(TriggerPort),
            "store_wr": Out(StoreWrite),
            **{f"slot_{n}": In(SlotPort) for n in READERS},
            "settings": In(settings_layout("recorder")),
            "cmd": In(Commands),
            "status": Out(status_layout("recorder")),
        })

    def elaborate(self, platform):
        # the parts run in the order of their signal creation and m.d.* statements (the emitted netlist follows both)
        m = Module()
        SB = self.slot_bytes
        rs = _Signals(S=self.slots, SB=SB,
                      PB=SB.bit_length() - 1,           # byte pointer bits inside one slot
                      PD=STORE_ADDR_BITS,               # byte pointer bits of a deep record (whole store)
                      ports=[getattr(self, f"slot_{n}") for n in READERS])
        self._delay_line(m, rs)
        self._slot_table(m, rs)
        self._record_registers(m, rs)
        self._layout_request(m, rs)
        self._run_control(m, rs)
        self._record_order(m, rs)
        self._segment_state(m, rs)
        self._segment_table(m, rs)
        self._take_common(m, rs)
        for r, p in enumerate(rs.ports):
            self._reader_take(m, rs, r, p)
        # any_take = a registered take this clock (= OR of the take_q_<r>), its own register loaded from the port
        # strobes (load point: every clock, the same edge as take_q_<r>; 0 clocks to its use): the sel_* hold CE
        # (~75 FF) and the start gate hang on this FF, not on take_q_<r> (NI7-TIMING: take_q_1 -> any_take OR ->
        # sel_hold / can_start -> CE fan-out missed cap125 by up to 1.37 ns, s7_pnr_ni7b)
        m.d.sync += rs.any_take.eq(Cat(*[p.take for p in rs.ports]).any())
        m.d.comb += rs.sel_hold.eq(rs.any_take)
        self._start_rule(m, rs)
        self._arm_and_lengths(m, rs)
        self._write_stage(m, rs)
        self._record_fsm(m, rs)
        self._done_broadcast(m, rs)
        self._status(m, rs)
        return m

    def _delay_line(self, m, rs):
        """Delay line: the rec stream TRIG_LATENCY_MAX elements late, so trig.event precedes its element.
        in: rec. out: d_valid, d_elem (the delayed element, valid once the line is primed)."""
        m.submodules.delay = dl = lut_ram(len(self.rec.elem.as_value()), TRIG_LATENCY_MAX)
        dwr, drd = dl.write_port(), dl.read_port(domain="comb")
        dptr = Signal(range(TRIG_LATENCY_MAX))
        primed = Signal()                            # the line has been filled once since power-up
        m.d.comb += [dwr.addr.eq(dptr), drd.addr.eq(dptr), dwr.en.eq(self.rec.valid), dwr.data.eq(self.rec.elem)]
        d_valid = Signal()
        d_elem = Signal(RecElement)
        m.d.sync += d_valid.eq(self.rec.valid & primed)
        with m.If(self.rec.valid):
            m.d.sync += [dptr.eq(dptr + 1), d_elem.eq(drd.data)]
            with m.If(dptr == TRIG_LATENCY_MAX - 1):
                m.d.sync += primed.eq(1)
        rs.put(d_valid=d_valid, d_elem=d_elem)

    def _slot_table(self, m, rs):
        """Slot table (docs/31 §3), per slot. out: state (FREE / DONE), claims (one bit per reader), info_raw
        (RecordInfo of the DONE record). Written by the reader takes (claims) and the record FSM (state, info_raw)."""
        # slot state: FREE or DONE only. The FILLING slot is not stored: it is slot `cur` while phase is FILL / FINISH or a
        # segment sequence runs (seq_active), and its stored state is FREE all that time (cleared by the start). So an
        # abandon / restart / stop ends the record through phase / seq_active alone, no state write (with the FREE
        # writes, s7_pnr289 s1: rec_deep -> stop / abandon terms -> slot0_state took 5 LUT levels + 10.9 ns). The start
        # rule (the only FILLING reader) runs in IDLE without a sequence, where no slot is FILLING; the DONE readers
        # (take, done_any, age picks) see the same values as with a stored FILLING. One bit (NI10-RETIME: the 2-bit
        # FREE / DONE = 0 / 2 kept a bit 0 that never left 0, and slot0_state[0] launched the s7_pnr_ni10a worst path)
        S = rs.S
        state = [Signal(1, name=f"slot{s}_state") for s in range(S)]
        claims = [Signal(N_READERS, name=f"slot{s}_claims") for s in range(S)]
        info_raw = [Signal(RecordInfo.size, name=f"slot{s}_info") for s in range(S)]
        rs.put(state=state, claims=claims, info_raw=info_raw)

    def _record_registers(self, m, rs):
        """Registers of the current record (assigned by the record FSM and its helpers) and the ring terms derived
        from them. out: phase, cur, wb, rec_deep, wm_hi, base_hi, wmask, wrapped, rec_fmt, fmt_set, skip, skip_left,
        grace, need, post, scan, trig_got, trig_written, trig_idx, end_idx, trig_b, trig_lane, next_no, arm_q;
        elem_pos (byte pointer -> element position), capacity (elements per ring), count (elements in the ring)."""
        S, PD = rs.S, rs.PD
        phase = Signal(2)                            # IDLE: not recording; WAIT: GRACE clocks after done
        cur = Signal(range(S), name="cur") if S > 1 else Const(0)
        wb = Signal(PD)                              # byte pointer of the next write (slot relative, ring; bits >= PB
                                                     # used by a deep record only)
        rec_deep = Signal() if S > 1 else Const(1)   # the current record is deep (latched at its start)
        # ring geometry of the current record (latched at its start; load point = the IDLE start, used from FILL on):
        # wm_hi = byte pointer mask bits 15:12 (the ring = 65536 / 32768 / 65536 >> n bytes for deep / slot / segment n;
        # bits 11:0 always in the ring), base_hi = store byte bits 15:12 of the ring (slot << 3, segment k << (4 - n))
        wm_hi = Signal(4, name="wm_hi", init=0xF)
        base_hi = Signal(4, name="base_hi")
        wmask = Cat(Const(0xFFF, 12), wm_hi)
        wrapped = Signal()                           # the ring has been filled once
        rec_fmt = Signal(2)
        fmt_set = Signal()                           # first element written (rec_fmt valid)
        skip = Signal(range(self.SKIP + 1))
        skip_left = Signal()                         # skip != 0, registered (keeps the 6-bit compare out of the write CE)
        grace = Signal(range(self.GRACE + 1))
        need = Signal(18)                            # elements before arming = pre + ARM_MARGIN (saturated)
        post = Signal(IDX_BITS)
        scan = Signal()                              # applied `scan` (stock 0x26)
        trig_got, trig_written = Signal(name="trig_got"), Signal(name="trig_written")
        trig_idx, end_idx = Signal(IDX_BITS, name="trig_idx"), Signal(IDX_BITS, name="end_idx")
        trig_b = Signal(PD)
        # trig_lane: the trigger's pair sample (SINGLE, TriggerPort lane) latched with trig_idx at the event; 0 through
        # IDLE (a record without a trigger answers 0); RecordInfo trig_lane and the segment table entry keep it
        trig_lane = Signal(name="trig_lane")
        next_no = Signal(16)
        arm_q = Signal()

        peak = rec_fmt == FMT_PEAK
        elem_pos = lambda b: Mux(peak, b >> 2, b >> 1)           # byte pointer -> element position
        # elements per ring (slot / deep store / segment): wmask = 2^k - 1 bytes -> DUAL 2^(k-1) = wmask & ~(wmask >> 1),
        # PEAK 2^(k-2) (bit logic on the wm_hi register, no adder)
        capacity = Mux(peak, (wmask >> 1) & ~(wmask >> 2), wmask & ~(wmask >> 1))
        count = Mux(wrapped, capacity, elem_pos(wb))              # elements in the ring (saturated)
        rs.put(phase=phase, cur=cur, wb=wb, rec_deep=rec_deep, wm_hi=wm_hi, base_hi=base_hi, wmask=wmask,
               wrapped=wrapped, rec_fmt=rec_fmt, fmt_set=fmt_set, skip=skip, skip_left=skip_left, grace=grace,
               need=need, post=post, scan=scan, trig_got=trig_got, trig_written=trig_written, trig_idx=trig_idx,
               end_idx=end_idx, trig_b=trig_b, trig_lane=trig_lane, next_no=next_no, arm_q=arm_q,
               elem_pos=elem_pos, capacity=capacity, count=count)

    def _layout_request(self, m, rs):
        """Layout request from the settings: deep record or segment sequence wanted, registered at the settings apply.
        in: settings (depth, peak, interleave, scan, seg_log2). out: deep_req, seg_req (segment layout n), seg_nz,
        deep_changed (the layout request changed at this clock's load), slot_ok (per slot: may start)."""
        st, S, SB = self.settings, rs.S, rs.SB
        # deep request: the record does not fit one slot (SB bytes; 32 KB in the 2-slot build). Byte rule per 0x1A unit:
        # DUAL counts elements of 2 bytes (one sample per channel) -> a slot holds SB / 2 = 16384; SINGLE counts samples of
        # 1 byte (an element = 2 samples) -> SB = 32768; PEAK counts samples, an element = 4 bytes = (min, max) per
        # channel = 2 samples -> SB / 2 = 16384. Deep = 0x1A above that; an exact fit stays a slot record. In the
        # sample domain (SINGLE / PEAK) 0x1A = 0 means 65536 samples = the whole store (docs/46 §4, deep-depth review
        # D18); DUAL 0x1A = 0 is not deep. The constant compares are LUT logic feeding registers only; registered, load
        # point 0x1A / 0x22 / 0x23 write, used 2+ clocks later by restart and the start rule
        deep_req = Signal(name="deep_req") if S > 1 else Const(1)
        # the start rule's deep_req terms are registered beside deep_req from the same source (unregistered, deep_req ->
        # mode_ok -> startable -> start -> clear SR took 8 LUT levels and missed timing): slot_ok[s] = slot s may start
        # (= (s == 0) | ~deep_req), equal to that term in every clock (same load point as deep_req).
        # deep_changed = the layout request changed at this clock's load = deep_req / seg_nz differ from their values one
        # clock before (deep_req_d / seg_nz_d, registered every clock): one LUT on four registers. (As a register loaded
        # with (deep_next != deep_req) | (seg_next != 0) != (seg_req != 0) it took 5 LUT levels from the 0x1A depth bits
        # and missed timing, s7_pnr289 s5/s6; the value is the same in every clock: both 0 at power-up, then
        # deep_req(t) != deep_req(t - 1) = deep_next(t - 1) != deep_req(t - 1).)
        deep_changed = Signal(name="deep_changed")          # deep_req / segment layout changed at this clock's load
        seg_nz = Signal(name="seg_nz")                      # seg_req != 0 (registered beside seg_req, same value)
        deep_req_d, seg_nz_d = Signal(name="deep_req_d"), Signal(name="seg_nz_d")
        slot_ok = [Signal(name=f"slot_ok{s}", init=1) for s in range(S)]
        if S > 1:
            depth = st.depth
            depth_65536 = depth == 0                            # sample domain only (Mux below)
            dual_over = depth > (SB >> 1)                       # DUAL: elements of 2 bytes
            single_over = (depth > SB) | depth_65536            # SINGLE: samples of 1 byte
            peak_over = (depth > (SB >> 1)) | depth_65536       # PEAK: samples, 2 per 4-byte element
            deep_next = Mux(unpack(st.peak, "peak").peak, peak_over, Mux(st.interleave, single_over, dual_over))
        # segment layout request (S4-6 D1): n = 0x1B clamped to SEG_LOG2_MAX, 0 in roll (0x13) or for a deep record; loaded
        # beside deep_req from the same settings (load point 0x1B / 0x13 / 0x1A write = the record-start apply, used 2+
        # clocks later by the start). A change between slot / deep and segment layout counts as a layout change
        # (deep_changed: restart + no start in that clock; slot_ok: a segment sequence lives in slot 0)
        seg_req = Signal(3, name="seg_req") if S > 1 else Const(0, 3)
        if S > 1:
            seg_next = Mux(st.scan | deep_next, 0, Mux(st.seg_log2 > SEG_LOG2_MAX, SEG_LOG2_MAX, st.seg_log2))
            m.d.sync += [seg_req.eq(seg_next), seg_nz.eq(seg_next != 0)]
            m.d.sync += [deep_req.eq(deep_next), deep_req_d.eq(deep_req), seg_nz_d.eq(seg_nz)]
            m.d.comb += deep_changed.eq((deep_req != deep_req_d) | (seg_nz != seg_nz_d))
            m.d.sync += [slot_ok[s].eq(~deep_next & (seg_next == 0)) for s in range(1, S)]
        rs.put(deep_req=deep_req, seg_req=seg_req, seg_nz=seg_nz, deep_changed=deep_changed, slot_ok=slot_ok)

    def _run_control(self, m, rs):
        """Restart conditions and the run / stop / sweep state. in: settings (run, stop_req, trig_sweep), cmd
        (record_start), deep_changed. out: run, stop_req, sweep_single, single_hold (assigned by the record FSM and
        status too), sweep_auto, restart (registered: acts one clock after its event)."""
        st, cmd = self.settings, self.cmd
        # ---- restart conditions: acquisition settings, fmt change on the stream, commands, run/hold ------------------
        run = st.run                          # `run` row [0]: 1 = run, 0 = hold (stock 0x03: 3 = run, 1 = hold)
        # the acquisition settings (0x16-0x1A, 0x20-0x23 of interface v3) change only at a record-start bus write (ARM,
        # run rising edge, stop release; the scan record start needs no ARM; docs/46 §4 row 0x10): the facade moves its
        # pending copies to the shadows on the edge that raises cmd.record_start (its one-clock pulse for each of these
        # writes; run / stop reach their rows one clock later). So no settings compare and no run / stop edge detector
        # here: a write alone restarts nothing. deep_req (deep mode) still restarts on its change.
        # registered (unregistered, cmd.cmd_arm -> restart -> FILL abandon -> phase/post SR took 8 LUT levels and missed
        # timing): acts one clock later; a record that reached FINISH in that clock is abandoned there (FINISH lasts
        # one clock and always follows FILL, so it is exactly the record the restart hit). A record started in the clock
        # of the restart event (IDLE) is abandoned once and restarts (two clocks lost, same settings). The run / stop
        # value arrives one clock after cmd.record_start, i.e. in the restart_q clock (start gated by ~restart): that
        # record starts the clock after, not abandoned by its own start event.
        # STOP: `stop_req` (stock 0x2D) = 1 is the RUN/STOP key's stop request, 0 its release (stock firmware use: ../docs/10)
        # (the FW restarts the acquisition with it); the acknowledge (stock 0x3E; v3 `status` [0] stopped), read every frame as the stopped flag (1 -> STOP
        # state; while 0 the FW keeps polling stock 0x3C). Stopped: no record starts; a record without its trigger is abandoned (AUTO: ends), a
        # triggered one finishes (the last record stays readable); in scan the FILLING record takes no more elements (the
        # roll trace freezes). The release restarts like a run edge.
        stop_req = Signal(name="stop_req")
        m.d.sync += stop_req.eq(st.stop_req)
        # SINGLE sweep (stock simulation: the stock FW keeps 0x03 = 3 and never writes 0x2D (`stop_req`) in SINGLE; stock sets 0x3E (`status` [0]) = 1
        # by itself once the triggered record is done): `trig_sweep` (stock 0x31 W[13:12]) = 2 (1 = NORMAL, 0 = AUTO). single_hold set when a
        # record finishes in that mode = stopped as by `stop_req` (no record starts, `status` [0] = 1, the record stays readable);
        # cleared by a record start (cmd.record_start: 0x10 = the FW's SINGLE / RUN arm, a `stop_req` release, run 0 -> 1) or
        # another sweep mode. Stock 0x11 does not clear it (the FW
        # writes stock 0x11 at the read of a stopped record).
        sweep_single, single_hold = Signal(name="sweep_single"), Signal(name="single_hold")
        m.d.sync += sweep_single.eq(st.trig_sweep == 2)
        sweep_auto = Signal(name="sweep_auto")          # AUTO sweep (W[13:12] == 0, as trigger.py auto): records always end
        m.d.sync += sweep_auto.eq(st.trig_sweep == 0)
        # 0x10 (record start, docs/46 §4) always restarts the record, also a filling roll record (the stock design's
        # roll re-arm and its one record on 0x10 in hold are not built: the own MCU firmware ARMs only from
        # start()/resume with RUN 1). In hold a 0x10 starts nothing.
        restart = Signal(name="restart_q")
        m.d.sync += restart.eq(rs.deep_changed | cmd.record_start)
        rs.put(run=run, stop_req=stop_req, sweep_single=sweep_single, single_hold=single_hold, sweep_auto=sweep_auto,
               restart=restart)

    def _record_order(self, m, rs):
        """Record order (any slot count) by age. in: info_raw, next_no, state. out: age_lt, age_eq (registered pair
        order, keys (i, j) with i < j), newest (the youngest DONE slot)."""
        S, info_raw, next_no = rs.S, rs.info_raw, rs.next_no
        # ---- record order (any slot count): age = records finished since the slot's record (`age_next`, comb from
        # next_no and the slot's record_no). Only the registered pair order age_lt / age_eq below is used. After FINISH
        # `done` is visible one clock (T1) before age_lt / age_eq (T2, the pair order lags `done` by one clock; V4077):
        # in T1 only the finishing slot's key is stale, so `newest` = the true answer (that slot) or the other slot
        # (= the T0 answer); no record is lost. Takes aim at the youngest DONE slot, so a slot that restarted FILLING
        # is never answered (V3); the start rule prefers the oldest unclaimed DONE.
        age_next = [carry(m, f"slot{s}_age_next", next_no - data.View(RecordInfo, info_raw[s]).record_no, 16)
                    for s in range(S)]
        # pairwise order, registered from `age_next` (no compare chain behind it): for i < j
        # age_lt[i, j] = age[i] < age[j], age_eq[i, j] = same record_no (= same age, next_no cancels)
        age_lt, age_eq = {}, {}
        for i in range(S):
            for j in range(i + 1, S):
                diff = carry(m, f"age_cmp{i}_{j}", age_next[i] - age_next[j], 17)
                age_lt[i, j] = Signal(name=f"age_lt{i}_{j}")
                age_eq[i, j] = Signal(name=f"age_eq{i}_{j}")
                m.d.sync += [age_lt[i, j].eq(diff[16]),
                             age_eq[i, j].eq(data.View(RecordInfo, info_raw[i]).record_no ==
                                             data.View(RecordInfo, info_raw[j]).record_no)]
        rs.put(age_lt=age_lt, age_eq=age_eq)
        rs.put(newest=self._pick_by_age(m, rs, "newest_done", [rs.state[s] == DONE for s in range(S)], oldest=False))

    def _pick_by_age(self, m, rs, name, cand, oldest):
        """slot index among `cand` (1-bit per slot) with the largest (oldest) or smallest age; one-hot from the
        registered pair order, the lower index wins a tie. in: age_lt, age_eq. Returns the comb index signal `name`."""
        S, age_lt, age_eq = rs.S, rs.age_lt, rs.age_eq
        if S == 1:
            return Const(0)
        def beats(s, j):                         # slot s wins over slot j
            if s < j:
                return ~age_lt[s, j] if oldest else (age_lt[s, j] | age_eq[s, j])
            return age_lt[j, s] if oldest else ~(age_lt[j, s] | age_eq[j, s])
        win = Cat(*[cand[s] & Cat(*[~cand[j] | beats(s, j) for j in range(S) if j != s]).all() for s in range(S)])
        sel = Signal(range(S), name=name)
        for s in range(S):
            with m.If(win[s]):
                m.d.comb += sel.eq(s)
        return sel

    def _segment_state(self, m, rs):
        """Segmented memory state and the trigger timestamp (S4-6 D1/D2; constant 0 / never active in a slots = 1 build).
        in: trig_got. out: seg_on, rec_seg, seq_active, seg_count, seg_last, seg_any (assigned by the record FSM),
        seg_final, seg_base, ts_run, ts_lo, ts_hi, ts_c (cleared by the start), lat_lo, ts_hi_fix (timestamp of the
        segment's trigger, for the segment table)."""
        trig_got = rs.trig_got
        # ---- segmented memory state (S4-6 D1/D2; constant 0 / never active in a slots = 1 build) -----------------------
        seg_on = Signal(name="seg_on")              # the last started record is a segment sequence (rec_seg != 0)
        rec_seg = Signal(3, name="rec_seg")         # its layout n (latched at the start)
        seq_active = Signal(name="seq_active")      # the sequence runs: IDLE starts its next segment (no start rule)
        seg_count = Signal(5, name="seg_count")     # finished segments of the sequence (0 after any record start)
        seg_last = Signal(4, name="seg_last")       # newest finished segment, loaded with info_raw[0] at its FINISH
        seg_any = Signal(name="seg_any")            # seg_count != 0, loaded with seg_count
        # seg_final = the segment in flight is the last one (seg_count == 2^n - 1), seg_base = byte bits 15:12 of segment
        # seg_count (seg_count << (4 - n)); constant muxes on registers, registered (load point: every clock; seg_count /
        # rec_seg change only at FINISH / the start, read at the next FINISH / segment start >= GRACE clocks later)
        seg_final, seg_base = Signal(name="seg_final"), Signal(4, name="seg_base")
        fin_t = Const(0)
        for n in range(1, SEG_LOG2_MAX + 1):
            fin_t = Mux(rec_seg == n, seg_count == (1 << n) - 1, fin_t)
        _, base_t = segment_ring(rec_seg, seg_count, 4, Const(0xF, 4), Const(0, 4))   # iface.segment_ring
        m.d.sync += [seg_final.eq(fin_t), seg_base.eq(base_t)]
        # trigger timestamp (D2): 40-bit core clock counter, 20 + 20 bits with the low half's carry registered (ts_c; no
        # 40-bit carry chain): value = {ts_hi + ts_c, ts_lo}. Held at 0 from the sequence start until segment 0's trigger,
        # then free running. trig_rise = the clock after a trigger event was got (trig_got rose) = one fixed clock after
        # each segment's event, so ts_latch there gives ts[0] = 0 and ts[k] = clocks from event 0 to event k exactly.
        # The latch keeps ts_c; ts_hi_fix = lat_hi + lat_c registered (2 clocks after the latch); the FINISH that writes it
        # follows the trigger by >= 32 elements (the trigger element passes the delay line first)
        trig_got_d = Signal(name="trig_got_d")
        ts_run = Signal(name="ts_run")
        ts_lo, ts_hi, ts_c = Signal(20, name="ts_lo"), Signal(20, name="ts_hi"), Signal(name="ts_c")
        lat_lo, lat_hi, lat_c = Signal(20, name="ts_lat_lo"), Signal(20, name="ts_lat_hi"), Signal(name="ts_lat_c")
        ts_hi_fix = Signal(20, name="ts_hi_fix")
        ts_latch = Signal(name="ts_latch")
        trig_rise = trig_got & ~trig_got_d
        m.d.sync += trig_got_d.eq(trig_got)
        m.d.comb += ts_latch.eq(trig_rise & seq_active)
        ts_lo_next = carry(m, "ts_lo_next", ts_lo + 1, 21)
        ts_hi_next = carry(m, "ts_hi_next", ts_hi + ts_c, 20)
        with m.If(ts_run | (trig_rise & seq_active)):
            m.d.sync += [ts_run.eq(1), ts_lo.eq(ts_lo_next[:20]), ts_c.eq(ts_lo_next[20]), ts_hi.eq(ts_hi_next)]
        with m.If(ts_latch):
            m.d.sync += [lat_lo.eq(ts_lo), lat_hi.eq(ts_hi), lat_c.eq(ts_c)]
        m.d.sync += ts_hi_fix.eq(carry(m, "ts_hi_fix_next", lat_hi + lat_c, 20))
        rs.put(seg_on=seg_on, rec_seg=rec_seg, seq_active=seq_active, seg_count=seg_count, seg_last=seg_last,
               seg_any=seg_any, seg_final=seg_final, seg_base=seg_base, ts_run=ts_run, ts_lo=ts_lo, ts_hi=ts_hi,
               ts_c=ts_c, lat_lo=lat_lo, ts_hi_fix=ts_hi_fix)

    def _segment_table(self, m, rs):
        """Segment table (one 16-deep LUT RAM) and its host read. in: seg_count, lat_lo, ts_hi_fix, the host port's
        seg_sel. out: seg_wr (write strobe, driven by the record FSM), sel_ok, sel_idx, sel_info, seg_time (the host
        hold take's answer), live (RecordInfo of the FILLING record, driven by _take_common), sel_hold (driven by
        elaborate = any take)."""
        seg_count = rs.seg_count
        # segment table: one 16-deep LUT RAM (eg4.lut_ram, no BRAM), written at each segment's FINISH at seg_count:
        # a SegEntry (the live record's info + the timestamp). One read port at seg_sel_q (the host's 0x53, registered):
        # read into registers (sel_*: the host hold take's answer, seg_time = 0x54-0x56). A FINISH writes entry seg_count,
        # which sel_ok excludes in that clock (seg_sel_q < seg_count); the next clock reads the new entry with seg_count + 1
        m.submodules.seg_table = segt = lut_ram(SegEntry.size, 1 << SEG_LOG2_MAX)
        # port signal names as before the method split (CA-D09E; amaranth names a port after the variable it is stored
        # to when its tracer can read the store): the write port keeps the anonymous $signature__* names, the read
        # port is segr__* (a two-name unpack in a method with few locals compiles to one STORE_FAST_STORE_FAST, which
        # the tracer does not read, and renamed segr)
        segw = (segt.write_port(),)[0]
        segr = segt.read_port(domain="comb")
        seg_wr = Signal(name="seg_wr")
        seg_sel_q = Signal(4, name="seg_sel_q")
        m.d.sync += seg_sel_q.eq(rs.ports[READER_HOST].seg_sel)
        sel_ok, sel_idx = Signal(name="sel_ok"), Signal(4, name="sel_idx")
        sel_info = Signal(RecordInfo, name="sel_info")
        seg_time = Signal(40, name="seg_time_q")
        live = Signal(RecordInfo)                    # info of the FILLING record (roll take)
        rd_entry = data.View(SegEntry, segr.data)
        m.d.comb += [segw.addr.eq(seg_count[:4]), segw.en.eq(seg_wr),
                     segw.data.eq(struct_cat(SegEntry, trig_elem=live.trig_elem, start_elem=live.start_elem,
                                             length=live.length, fmt=live.fmt, ts_lo=rs.lat_lo, ts_hi=rs.ts_hi_fix,
                                             trig_lane=live.trig_lane)),
                     segr.addr.eq(seg_sel_q)]
        sel_ok_now = Cat(seg_sel_q, Const(0, 1)) < seg_count          # 5-bit compare on registers
        # sel_* hold in a take clock (any_take, S4-6 D6): the answer stage one clock later reads sel_info / sel_idx as
        # the take saw them with sel_ok (load point: every clock without a take; 1 clock to the answer stage)
        sel_hold = Signal(name="sel_hold")
        with m.If(~sel_hold):
            m.d.sync += [sel_ok.eq(sel_ok_now), sel_idx.eq(seg_sel_q),
                         sel_info.record_no.eq(seg_sel_q), sel_info.trig_elem.eq(rd_entry.trig_elem),
                         sel_info.start_elem.eq(rd_entry.start_elem), sel_info.length.eq(rd_entry.length),
                         sel_info.fmt.eq(rd_entry.fmt), sel_info.trig_lane.eq(rd_entry.trig_lane)]
        m.d.sync += seg_time.eq(Mux(sel_ok_now, Cat(rd_entry.ts_lo, rd_entry.ts_hi), 0))
        rs.put(seg_wr=seg_wr, sel_ok=sel_ok, sel_idx=sel_idx, sel_info=sel_info, seg_time=seg_time, live=live,
               sel_hold=sel_hold)

    def _take_common(self, m, rs):
        """Reader-independent take terms and the live record info. in: state, newest, the current record registers
        (next_no, trig_b, rec_fmt, wrapped, wb, count, rec_deep, trig_lane, phase), seg_count, cmd; drives live.
        out: held (per reader: its claimed slot), host_rel, host_last_ok, done_any, newer, mark_pending, any_take
        (driven by elaborate), cut, short_q (assigned by the record FSM / _arm_and_lengths), filling, live_q,
        live_idx_q, host_drop."""
        S, live, elem_pos, wb = rs.S, rs.live, rs.elem_pos, rs.wb
        # ---- reader takes / releases (claims are per-reader bits; the recorder never writes them) -------------------
        held = [Signal(range(S), name=f"held_{r}") if S > 1 else Const(0) for r in range(N_READERS)]
        # two-stage claim (NI10-RETIME): the take clock t1 registers its decision, take_ok_q = take & ok and
        # take_slot_q = the answered slot (load point: the take clock t1, 1 clock to the use: the claim / held write and
        # the host bookkeeping in t2); a successful take's claim lands at the end of t2, not t1 (s7_pnr_ni10a s5:
        # slot0_state -> done_any / newest -> ok -> take & ok -> held_1 CE / slot*_claims D, 3 LUT levels across the
        # die, -1.8 ns). ack / none stay at t2 (they were take / ~ok registered already). The claim's readers see the
        # t1 decision in t2 through these registers: the start rule (startable: pend), mode_ok (take_q) and
        # _host_release_mark (a host drop in t2)
        take_ok_q = [Signal(name=f"take_ok_q_{r}") for r in range(N_READERS)]
        take_slot_q = [Signal(range(S), name=f"take_slot_q_{r}") if S > 1 else Const(0) for r in range(N_READERS)]
        # host_rel[s] = slot s holds a record the host released or marked (a registered bit instead of a 16-bit
        # compare in the take path; set at the release / mark, cleared at slot s's FINISH). The bits accumulate:
        # a release of a live take of Y must not make the released DONE X count newer again
        host_rel = [Signal(name=f"host_rel{s}") for s in range(S)]
        host_last_ok = Signal()
        done_any = Signal(name="done_any_comb")    # a DONE slot exists (comb; the take path)
        m.d.comb += done_any.eq(Cat(*[rs.state[s] == DONE for s in range(S)]).any())
        newer = Signal()                             # newest DONE is newer than the host's last release
        newer_s = ~Cat(*host_rel)                    # beside the pick
        m.d.comb += newer.eq(~host_last_ok | newer_s.bit_select(rs.newest, 1))
        mark_pending = Signal(name="mark_pending")   # host run-mode take waits for a DONE newer than its mark
        any_take = Signal(name="any_take_q")         # a (registered) take this clock: no start (its claim lands next clock)
        # cut = the record ends by a stop request (deep, STOP-DEEP D1; set at FILL -> FINISH, cleared in IDLE);
        # short_q = its missing elements (defined with the record FSM below)
        cut, short_q = Signal(name="cut"), Signal(16, name="short_q")
        m.d.comb += [live.record_no.eq(rs.next_no), live.trig_elem.eq(elem_pos(rs.trig_b)), live.fmt.eq(rs.rec_fmt),
                     live.start_elem.eq(Mux(rs.wrapped, elem_pos(wb), 0)), live.length.eq(rs.count),
                     live.write_pos.eq(elem_pos(wb)), live.deep.eq(rs.rec_deep), live.short.eq(Mux(cut, short_q, 0)),
                     live.trig_lane.eq(rs.trig_lane)]
        filling = (rs.phase == FILL) | (rs.phase == FINISH)
        # live snapshot (S4-6 D6): the FILLING record's info and segment index as of the take clock, for the answer
        # stage one clock later (a FINISH / segment start in the take clock changes live, next_no, seg_count); load
        # point: every clock, 1 clock to the answer stage
        live_q = Signal(RecordInfo.size, name="live_q")
        live_idx_q = Signal(4, name="live_idx_q")
        m.d.sync += [live_q.eq(live.as_value()), live_idx_q.eq(rs.seg_count[:4])]
        host_drop = Signal()                         # also release the host claim (docs/31 §3); one clock as take
        m.d.sync += host_drop.eq(self.cmd.cmd_arm | self.cmd.cmd_run_hold)
        rs.put(held=held, take_ok_q=take_ok_q, take_slot_q=take_slot_q, host_rel=host_rel, host_last_ok=host_last_ok, done_any=done_any, newer=newer,
               mark_pending=mark_pending, any_take=any_take, cut=cut, short_q=short_q, filling=filling, live_q=live_q,
               live_idx_q=live_idx_q, host_drop=host_drop)

    def _reader_take(self, m, rs, r, p):
        """Reader r's take / release on its SlotPort p. in: done_any, newer, newest, filling, cur, seg_on, sel_ok,
        seg_any, host_drop; drives claims[*][r], held[r], p.ack / p.none (+ _host_release_mark, _reader_answer).
        Returns take (the registered take strobe)."""
        S, claims, held, newest, done_any, cur = rs.S, rs.claims, rs.held, rs.newest, rs.done_any, rs.cur
        # the reader's port strobes (comb from its FSM + cmd) registered here, so any_take -> can_start ->
        # the IDLE start CE starts at a register (unregistered, cmd -> take -> CE took 9.02 ns); ack one clock later
        # (t + 2), every reader waits on ack. take, kind, release and the host drop move by the same clock: a
        # release followed by a take keeps its order against a start (an undelayed release let a start in between
        # and overwrite the deep slot)
        take, kind = Signal(name=f"take_q_{r}"), Signal(2, name=f"kind_q_{r}")
        release = Signal(name=f"release_q_{r}")
        m.d.sync += [take.eq(p.take), kind.eq(p.kind), release.eq(p.release)]
        ok = Signal(name=f"take_ok_{r}")
        ok_slot = Signal(name=f"take_ok_slot_{r}")
        slot_n = Signal(range(S), name=f"take_slot_n_{r}") if S > 1 else Const(0)
        # segment layout (S4-6 D3): a hold take (DONE_ELSE_FILLING) answers segment seg_sel from the table
        # (none while seg_sel >= seg_count), NEWEST_DONE / NEWER_THAN the newest finished segment (info_raw[0],
        # none while seg_count = 0), FILLING the segment in flight; always slot 0
        seg_hold_take = rs.seg_on & (kind == TAKE_DONE_ELSE_FILLING)
        seg_new_take = rs.seg_on & ((kind == TAKE_NEWEST_DONE) | (kind == TAKE_NEWER_THAN))
        m.d.comb += ok.eq(Mux(seg_hold_take, rs.sel_ok, Mux(seg_new_take, rs.seg_any, ok_slot)))
        slot = slot_n & ~rs.seg_on if S > 1 else Const(0)
        with m.Switch(kind):
            with m.Case(TAKE_NEWEST_DONE):
                m.d.comb += ok_slot.eq(done_any)
                if S > 1: m.d.comb += slot_n.eq(newest)
            with m.Case(TAKE_NEWER_THAN):
                m.d.comb += ok_slot.eq(done_any & rs.newer)
                if S > 1: m.d.comb += slot_n.eq(newest)
            with m.Case(TAKE_FILLING):
                m.d.comb += ok_slot.eq(rs.filling)
                if S > 1: m.d.comb += slot_n.eq(cur)
            with m.Case(TAKE_DONE_ELSE_FILLING):
                m.d.comb += ok_slot.eq(done_any | rs.filling)
                if S > 1: m.d.comb += slot_n.eq(Mux(done_any, newest, cur))
        # claim / held from the registered decision (two-stage claim, see take_ok_q in _take_common): the take drops
        # the reader's previous claim in t1 as before, the new claim is set in t2 (take_ok_q). A release / host drop
        # in t2 still wins over that claim (as it cleared the t1 claim before); a take in t2 cannot come (the reader
        # waits for the ack of t2). held moves in t2 with the claim
        tok, slot_q = rs.take_ok_q[r], rs.take_slot_q[r]
        m.d.sync += tok.eq(take & ok)
        if S > 1:
            with m.If(take):
                m.d.sync += slot_q.eq(slot)
        drop_late = release | (rs.host_drop if r == READER_HOST else 0)
        drop = take | drop_late
        for s in range(S):
            with m.If(drop):
                m.d.sync += claims[s][r].eq(0)
            with m.If(tok & (slot_q == s) & ~drop_late):
                m.d.sync += claims[s][r].eq(1)
        with m.If(tok):
            if S > 1: m.d.sync += held[r].eq(slot_q)
        if r == READER_HOST:
            self._host_release_mark(m, rs, p, tok, slot_q, release, drop)
        m.d.sync += [p.ack.eq(take), p.none.eq(~ok)]
        self._reader_answer(m, rs, r, p, take, kind, seg_hold_take, slot)
        return take

    def _host_release_mark(self, m, rs, p, tok, slot_q, release, drop):
        """Host reader only: the release / mark bookkeeping. in: the host's take_ok_q / take_slot_q (the t1 decision,
        claim pending in t2), release, drop (this clock's registered strobes), p.mark, claims, held, done_any, newest,
        host_drop; drives host_rel, host_last_ok, mark_pending."""
        r, host_rel, held, newest = READER_HOST, rs.host_rel, rs.held, rs.newest
        # the claim a drop releases: in t2 of a successful take (tok) the pending claim of take_slot_q (claims / held
        # move at the end of t2; the t1 drop cleared the old claim), else the stored one (= the single-stage claim)
        held_eff = Mux(tok, slot_q, held[r]) if rs.S > 1 else Const(0)
        with m.If(drop & (tok | Array(rs.claims)[held[r]][r])):     # a take also releases the previous claim
            m.d.sync += [h.eq(h | (held_eff == s)) for s, h in enumerate(host_rel)] + [rs.host_last_ok.eq(1)]
        # a mark counts the newest DONE as released (the next NEWER_THAN waits for a later DONE); the
        # take follows the mark by >= 2 clocks (readout TAKE state), so a drop at that take still overrides
        mark = Signal(name="mark_q")
        m.d.sync += mark.eq(p.mark)
        with m.If(mark & rs.done_any):
            m.d.sync += [h.eq(h | (newest == s)) for s, h in enumerate(host_rel)] + [rs.host_last_ok.eq(1)]
        # mark_pending = a run-mode take is waiting for a DONE newer than its mark; set
        # at the mark, cleared by the host's successful take, its release or the host drop (cmd_arm / cmd_run_hold).
        # While pending, the DONE that take would get (newest, newer) is not restarted (keep_done below): in
        # deep mode (one slot) a DONE would otherwise live GRACE clocks only and a retrying take would hit
        # it only by chance. Slot modes start that DONE only when nothing else is startable.
        # The successful-take clear reads the registered answer (take_ok_q = p.ack & ~p.none = take & ok one clock
        # late; load point: the take clock, 1 clock to this clear), not take & ok (NI7-TIMING: age_eq0_1 -> newest -> newer ->
        # ok_slot -> ok -> mark_pending missed cap125, s7_pnr_ni7b s2/s3). mark_pending clears one clock later after
        # a successful take; its only reader is keep_done (blocks that DONE one clock longer, the take's claim
        # blocks it anyway when the take got it). A mark never shares a clock with a take (readout.py
        # Readout.elaborate: slot.mark only under cmd_take, slot.take only in state TAKE of the Else branch), so
        # "set wins" still orders a mark right after a take as before.
        with m.If(tok | release | rs.host_drop):
            m.d.sync += rs.mark_pending.eq(0)
        with m.If(mark):                     # set wins (its own take is >= 1 clock later, readout TAKE)
            m.d.sync += rs.mark_pending.eq(1)

    def _reader_answer(self, m, rs, r, p, take, kind, seg_hold_take, slot):
        """Reader r's take answer (two stages). in: take, kind, seg_hold_take, slot (_reader_take), done_any,
        sel_info, sel_idx, live_q, live_idx_q, info_raw, seg_on, rec_seg, seg_last, seg_time; drives p.slot, p.info,
        p.seg_log2, p.seg_idx, p.seg_time."""
        S = rs.S
        # answer in two stages (S4-6 D6: the source choice seg / live / DONE slot as one stage, state -> done_any ->
        # took_live / slot -> 100-bit info mux -> p.info took 10.2 ns at 125 MHz, s7_pnr287): the take clock
        # registers the choice (ans_*: 3 bits), the next clock the info from registered selects. ack / none / slot
        # stay at t + 2; info / seg_log2 / seg_idx are valid one clock after the ack (t + 3, iface.SlotPort; the
        # readers load them in the clock after the ack). The sources hold the take clock's values there: sel_*
        # held (sel_hold), live from live_q; a DONE slot is claimed at the take (no start: any_take); a segment
        # sequence's info_raw[0] and seg_last change together at a FINISH (the newest finished segment as a pair)
        ans, ans_seg, ans_live = Signal(name=f"ans_{r}"), Signal(name=f"ans_seg_{r}"), Signal(name=f"ans_live_{r}")
        ans_slot = Signal(range(S), name=f"ans_slot_{r}") if S > 1 else Const(0)
        m.d.sync += ans.eq(take)
        with m.If(take):
            took_live = (kind == TAKE_FILLING) | ((kind == TAKE_DONE_ELSE_FILLING) & ~rs.done_any)
            m.d.sync += [ans_seg.eq(seg_hold_take), ans_live.eq(took_live)]
            if S > 1: m.d.sync += [p.slot.eq(slot), ans_slot.eq(slot)]
        with m.If(ans):
            m.d.sync += [p.info.eq(Mux(ans_seg, rs.sel_info.as_value(),
                                       Mux(ans_live, rs.live_q, Array(rs.info_raw)[ans_slot]))),
                         p.seg_log2.eq(Mux(rs.seg_on, rs.rec_seg, 0)),
                         p.seg_idx.eq(Mux(ans_seg, rs.sel_idx, Mux(ans_live, rs.live_idx_q, rs.seg_last)))]
        m.d.comb += p.seg_time.eq(rs.seg_time)

    def _start_rule(self, m, rs):
        """Start rule: which slot the next record starts in, and whether one may start. in: claims, take_ok_q,
        take_slot_q, state, any_take,
        deep_req, rec_deep, seg_nz, seg_on, slot_ok, mark_pending, done_any, newer, newest. out: mode_switch_q (the
        start frees every slot), pick (the start slot), can_start."""
        S, claims, state = rs.S, rs.claims, rs.state
        # ---- start rule: FREE first, else the oldest unclaimed DONE (the newest only if nothing else is startable)
        # mode switch (deep <-> slots) only with every slot unclaimed: the new layout overlaps every slot, the
        # start frees all others. A deep record lives in slot 0; the other slots stay FREE while deep.
        # mode switch = deep_req differs from the layout of the last started record (rec_deep).
        # the gate is registered (unregistered, deep_req / rec_deep -> mode_switch -> all_unclaimed gate -> start CE took
        # ~10 LUT levels and missed timing) (load point: every clock, min 1 clock to the start CE). Stale cases, all conservative:
        # a take (its claim lands two clocks later, two-stage claim: all_unclaimed_q ignored while take_q), a deep_req change (taken as a
        # switch), the clock after a start (phase FILL). A release reaches the gate one clock later: a mode switch starts
        # <= 1 clock later.
        mode_switch_q, all_unclaimed_q, take_q = Signal(name="mode_switch_q"), Signal(name="all_unclaimed_q"), Signal(name="take_q")
        mode_switch, mode_ok = Signal(name="mode_switch"), Signal(name="mode_ok")   # mode_switch exact, only for the start's slot freeing (data side)
        # take_q (load point: every clock, 1 clock to mode_ok) = a take in the last clock (any_take) or a claim set in
        # the last clock (take_ok_q, two-stage claim): all_unclaimed_q lags the claims one clock, the claims lag the
        # take clock t1 by two (set at the end of t2), so mode_ok ignores all_unclaimed_q in t2 (any_take of t1) and, after
        # a successful take, in t3 (take_ok_q of t2) = the clocks it was stale in before plus the one of the later claim
        m.d.sync += [mode_switch_q.eq(mode_switch), all_unclaimed_q.eq(Cat(*claims).any() == 0),
                     take_q.eq(rs.any_take | Cat(*rs.take_ok_q).any())]
        m.d.comb += mode_switch.eq((rs.deep_req != rs.rec_deep) | (rs.seg_nz != rs.seg_on))   # + segment layout (S4-6)
        # S == 1 (one layout, no mode switch): all_unclaimed == claims[0] == 0, already in startable.
        # mode_switch_q equals mode_switch in every start clock: its inputs change only with deep_changed (deep_req,
        # seg_nz: no start in that clock) or at a start (rec_deep, seg_on: the next clock is FILL), so the start's slot
        # freeing reads mode_switch_q. A deep_req change needs no term here: the start gate holds ~deep_changed.
        m.d.comb += mode_ok.eq(~mode_switch_q | (all_unclaimed_q & ~take_q) if S > 1 else 1)
        # keep_done[s] (DEEP-TAKE-RACE): slot s is the DONE a pending mark's take would get; registered (load point:
        # every clock; a DONE waits GRACE = 8 clocks before any start, so the 1-clock lag never lets that DONE start;
        # after a release / host drop it blocks 1 clock longer, after a successful take 2 (mark_pending clears from
        # the registered ack, _host_release_mark): that take claimed the same newest slot, so the claim covers it)
        keep_done = [Signal(name=f"keep_done_{s}") for s in range(S)]
        m.d.sync += [k.eq(rs.mark_pending & rs.done_any & rs.newer & (rs.newest == s)) for s, k in enumerate(keep_done)]
        # ---- start rule, exact in every clock (NI7-TIMING fix 2). startable[s] reads only registers (claims, keep_done,
        # slot_ok, + the claim_pend inputs take_ok_q / take_slot_q since NI10-RETIME: 8 inputs, 2 LUT levels; mode_ok is
        # common, it gates can_start only), can_start = their any & mode_ok & ~any_take: a start may follow a release / host drop in the next clock, a take of the record that
        # start makes sees it FILLING (tb row C;
        # f8dcadd1f's registered startable_any_q + claim_moved_q started one clock later after every claim drop:
        # deep row C took the restarted slot while still IDLE). The age compares (age_lt / age_eq -> oldest DONE)
        # stay off the start path (NI7-TIMING: claims / age_eq0_1 -> startable -> pick -> start CE missed cap125 by
        # up to 1.37 ns, s7_pnr_ni7b): pick_both_q = the pick if both slots were startable (FREE first, else the
        # older DONE), registered (load point: every clock, 1 clock to the start). Its inputs (state, age_lt / age_eq)
        # change only at FINISH (then WAIT GRACE clocks, no IDLE) and at a start (next clock FILL), so in every start
        # clock pick_both_q equals the unregistered value. pick = pick_both_q when both slots are startable, else the
        # one startable slot: the same slot as the unregistered rule (S == 2 only, SLOTS_MAX; S > 2 needs a pick over
        # every startable subset)
        assert S <= 2, "start rule pick_both_q: two slots at most"
        # pend[s] = a claim of slot s decided in the last clock and set at this clock's end (two-stage claim,
        # take_ok_q / take_slot_q: registers, so startable stays on registers); claims | pend = the claims of the
        # single-stage claim in this clock, so every start clock and pick is as before
        startable = [Signal(name=f"startable_{s}") for s in range(S)]
        pend = [Signal(name=f"claim_pend_{s}") for s in range(S)]
        for s in range(S):
            m.d.comb += [pend[s].eq(Cat(*[t & (q == s) for t, q in zip(rs.take_ok_q, rs.take_slot_q)]).any()),
                         startable[s].eq((claims[s] == 0) & ~pend[s] & ~keep_done[s] & rs.slot_ok[s])]
        pick = Signal(range(S), name="pick") if S > 1 else Const(0)
        can_start = Signal()
        m.d.comb += can_start.eq(Cat(*startable).any() & mode_ok & ~rs.any_take)
        if S > 1:
            pick_both_q = Signal(name="pick_both_q")
            free_any = (state[0] == FREE) | (state[1] == FREE)
            m.d.sync += pick_both_q.eq(Mux(free_any, state[0] != FREE, self._pick_by_age(
                m, rs, "oldest_of_both", [Const(1), Const(1)], oldest=True)))
            m.d.comb += pick.eq(Mux(startable[0] & startable[1], pick_both_q, startable[1]))
        rs.put(mode_switch_q=mode_switch_q, pick=pick, can_start=can_start)

    def _arm_and_lengths(self, m, rs):
        """Record lengths from the settings, the arm condition and the stop short count. in: settings (interleave,
        peak, pre_len, post_len), count, need, post, trig, trig_got, end_idx, phase, scan, fmt_set, wrapped; drives
        short_q, trig.arm, arm_q. out: pre_hi_zero, post_hi_zero, need_next, post_next (the start's need / post loads),
        count_q, need_reached (cleared in IDLE), end_next (the trigger's end_idx), last_idx."""
        st, trig_got = self.settings, rs.trig_got
        # ---- record lengths and arm (inputs of the record FSM) -------------------------------------------------------
        # SINGLE (`interleave`, stock 0x14 bit 1) or PEAK (`peak`, stock 0x2B = 1): stock 0x15/0x17 count samples per channel, an element holds 2 (SINGLE: merged
        # a/b; PEAK: (min, max) per channel, as readout's sample domain; stock simulation: the FW writes in PEAK the
        # stock 0x15/0x17 of the plain mode, `depth` 8000 samples) -> halved here. single_q loads one clock after the stock 0x14/0x2D
        # write (`interleave` / `stop_req`); the record start follows the restart of the same apply event (shadows new with the command, single_q /
        # deep_req 1 clock later, the start is gated by ~restart & ~deep_changed = 2 clocks later at the earliest), so
        # it is settled at the start.
        single_q = Signal(name="single_q")
        m.d.sync += single_q.eq(st.interleave | unpack(st.peak, "peak").peak)
        pre_hi_zero = Mux(single_q, st.pre_len[18:32] == 0, st.pre_len[17:32] == 0)
        post_hi_zero = Mux(single_q, st.post_len[17:32] == 0, st.post_len[16:32] == 0)
        pre_elems, post_elems = Signal(17, name="pre_elems"), Signal(16, name="post_elems")
        m.d.comb += [pre_elems.eq(Mux(single_q, st.pre_len[1:18], st.pre_len[0:17])),
                     post_elems.eq(Mux(single_q, st.post_len[1:17], st.post_len[0:16]))]
        need_next = carry(m, "need_next", pre_elems + (PRE_ADD + ARM_MARGIN), 18)
        post_next = carry(m, "post_next", post_elems + POST_ADD, 17)
        # need_reached registered on registered operands (unregistered, Mux(wrapped, capacity, ...) -> carry -> arm -> CE
        # took 10.8 ns); it lags the ring by 2 elements at most, so the arm comes later, never with fewer than `need`.
        # Both registers start at 0 with the record (no stale count from the previous one).
        count_q = Signal(len(rs.count), name="count_q")
        need_reached = Signal()
        m.d.sync += count_q.eq(rs.count)
        count_minus_need = carry(m, "count_minus_need", count_q - rs.need, 19)
        m.d.sync += need_reached.eq(~count_minus_need[18])
        end_next = carry(m, "end_next", self.trig.idx + rs.post, IDX_BITS)
        # STOP-DEEP D2: last_idx = idx of the last element written (loaded with every write); short_q = end_idx - last_idx
        # (elements between the last written element and the nominal end) when the trigger was got, else 0, saturated at
        # 0xFFFF. Registered from registers (load point: every clock); the FINISH clock of a cut record reads it 1 clock
        # after the stop clock, which writes no element and takes no trigger, so last_idx / trig_got / end_idx are final.
        # end_idx >= last_idx while FILL (the record ends at its end_idx write), so the 17-bit difference never wraps.
        last_idx = Signal(IDX_BITS, name="last_idx")
        short_diff = carry(m, "short_diff", rs.end_idx - last_idx, IDX_BITS)
        m.d.sync += rs.short_q.eq(Mux(trig_got, Mux(short_diff[16:] != 0, 0xFFFF, short_diff[0:16]), 0))

        m.d.comb += self.trig.arm.eq((rs.phase == FILL) & ~rs.scan & ~trig_got & rs.fmt_set &
                                     (rs.wrapped | need_reached))
        m.d.sync += rs.arm_q.eq(self.trig.arm)
        rs.put(pre_hi_zero=pre_hi_zero, post_hi_zero=post_hi_zero, need_next=need_next, post_next=post_next,
               count_q=count_q, need_reached=need_reached, end_next=end_next, last_idx=last_idx)

    def _write_stage(self, m, rs):
        """Write stage: one register stage behind the delay line, the store write address / data. in: d_valid,
        d_elem, trig_got, trig_idx, end_idx, wb, wmask, base_hi; drives store_wr (we 0 unless the FILL write sets it).
        out: e_valid, e_elem, e_trig_hit, e_end_hit, wb_next (wb + element bytes, carry at bit PD = ring wrap),
        done_pulse (set by FINISH), wr (= store_wr)."""
        PD, d_elem, wb, wmask = rs.PD, rs.d_elem, rs.wb, rs.wmask
        # one more register stage after d_elem (without it the trig_written / wrapped / wb CE paths took 10.4-11.9 ns); the
        # 17-bit idx equalities are taken there on registers (d_elem, trig_idx, end_idx) and arrive with the element.
        # trig hit is gated by trig_got at compare time, so trig_idx of a former record never matches (same as before:
        # the write branch saw trig_got and trig_idx of one clock). end_idx is written with trig_idx, long before
        # trig_written can be set, so its match is never stale. Every write moves one clock later as a whole.
        e_valid = Signal()
        e_elem = Signal(RecElement, name="e_elem")
        e_trig_hit, e_end_hit = Signal(name="e_trig_hit"), Signal(name="e_end_hit")
        m.d.sync += [e_valid.eq(rs.d_valid), e_elem.eq(d_elem), e_trig_hit.eq(rs.trig_got & (d_elem.idx == rs.trig_idx)),
                     e_end_hit.eq(d_elem.idx == rs.end_idx)]
        wide = e_elem.fmt == FMT_PEAK
        # wb + element bytes; the bits above the ring (~wmask) forced 1 carry the ring wrap to bit PD for every ring size
        # (slot / deep / segment); carry() (as plain logic the 18-bit sum was a LUT ripple into the wrapped / wb CE: 6 LUT
        # levels phase -> wrapped)
        wb_next = carry(m, "wb_next", (wb | ~wmask) + Mux(wide, 4, 2), PD + 1)
        done_pulse = Signal()
        m.d.sync += done_pulse.eq(0)
        wr = self.store_wr
        m.d.sync += wr.we.eq(0)
        base = Cat(Const(0, 12), rs.base_hi)         # wb bits outside wmask are 0: base | wb = the store byte address
        # addr / data / wide load on every element, only we carries the FILL write condition (with the condition on all
        # 48 addr + data CEs, phase -> abandon / skip / fmt terms took 5 LUT levels + 2.9 ns route and missed timing); the
        # store uses them only with we (store.py stage 1), a write takes them from the same element
        with m.If(e_valid):
            m.d.sync += [wr.addr.eq(base | wb), wr.wide.eq(wide), wr.data.eq(e_elem.lane)]
        rs.put(e_valid=e_valid, e_elem=e_elem, e_trig_hit=e_trig_hit, e_end_hit=e_end_hit, wb_next=wb_next,
               done_pulse=done_pulse, wr=wr)

    def _record_fsm(self, m, rs):
        """Record FSM: IDLE (start) -> FILL (write, trigger) -> FINISH (slot entry, done) -> WAIT (GRACE clocks) ->
        IDLE; then the IDLE clear of the record's working registers. drives phase, grace and the registers the
        _fsm_* parts name."""
        phase, grace = rs.phase, rs.grace
        with m.Switch(phase):
            with m.Case(IDLE):
                self._fsm_idle(m, rs)
            with m.Case(FILL):
                self._fsm_fill(m, rs)
            with m.Case(FINISH):                     # pointers final: write the slot entry, broadcast done
                self._fsm_finish(m, rs)
            with m.Case(WAIT):
                m.d.sync += grace.eq(grace - 1)
                with m.If(grace == 0):
                    m.d.sync += phase.eq(IDLE)
        # the record's working registers are cleared all through IDLE, not by the start (a clear by the start drives ~20
        # SR pins and missed timing); nothing reads them in IDLE (live info / arm only while FILL), the start clock is an IDLE
        # clock, so FILL begins with the same zeros. Last assignment = wins over the write path and count_q <= count.
        with m.If(phase == IDLE):
            m.d.sync += [rs.wb.eq(0), rs.wrapped.eq(0), rs.fmt_set.eq(0), rs.trig_got.eq(0), rs.trig_written.eq(0),
                         rs.count_q.eq(0), rs.need_reached.eq(0), rs.cut.eq(0), rs.trig_lane.eq(0)]

    def _fsm_idle(self, m, rs):
        """Record FSM, IDLE: a record start through the start rule (run, can_start, no stop / hold / sequence /
        restart / layout change) or the next segment of a running sequence. in: run, can_start, stop_req, single_hold,
        seq_active, restart, deep_changed, pick, deep_req, seg_req, seg_base, mode_switch_q, need_next / post_next,
        pre_hi_zero / post_hi_zero; drives phase, skip, skip_left, scan, need, post, state, the segment state and
        timestamp, cur, rec_deep, base_hi, wm_hi, single_hold."""
        S, SB, PB, st = rs.S, rs.SB, rs.PB, self.settings
        state, pick, deep_req, seg_req = rs.state, rs.pick, rs.deep_req, rs.seg_req
        seq_active, phase = rs.seq_active, rs.phase
        skip, skip_left, need, post = rs.skip, rs.skip_left, rs.need, rs.post
        need_next, post_next, pre_hi_zero, post_hi_zero = rs.need_next, rs.post_next, rs.pre_hi_zero, rs.post_hi_zero
        run, stop_req, single_hold, restart, deep_changed = rs.run, rs.stop_req, rs.single_hold, rs.restart, rs.deep_changed
        # the start statements of every record (a start-rule start and the next segment of a sequence): FILL, the
        # skip count, the arm need (pre + margin, saturated) and the post count from the applied settings; `mid` =
        # start-rule-only statements (independent registers; their place in the list only keeps the emitted names)
        start = lambda *mid: [phase.eq(FILL), skip.eq(self.SKIP), skip_left.eq(1), *mid,
                              need.eq(Mux(pre_hi_zero, need_next, (1 << 18) - 1)),
                              post.eq(Mux(post_hi_zero, post_next, 0xFFFF))]
        # no start in the restart clock nor while a deep change is pending (single_q, deep_req,
        # slot_ok settle one clock after the applied settings). The started slot's stored state is cleared
        # (FREE: its DONE is gone; FILLING = cur while FILL, see `state`)
        with m.If(run & rs.can_start & ~stop_req & ~single_hold & ~seq_active & ~restart & ~deep_changed):
            m.d.sync += start(rs.scan.eq(st.scan)) + [Array(state)[pick].eq(FREE)]
            # segment sequence (S4-6): seg_count 0 at every record start; a segment start (seg_req != 0) begins
            # the sequence in slot 0 (slot_ok) at segment 0, the timestamp counter held at 0 until its trigger
            m.d.sync += [rs.seg_count.eq(0), rs.seg_any.eq(0), rs.rec_seg.eq(seg_req), rs.seg_on.eq(seg_req != 0),
                         seq_active.eq(seg_req != 0), rs.ts_run.eq(0), rs.ts_lo.eq(0), rs.ts_hi.eq(0), rs.ts_c.eq(0)]
            wm_t = Const(0xF, 4)
            if S > 1:
                m.d.sync += [rs.cur.eq(pick), rs.rec_deep.eq(deep_req)]
                wm_t, _ = segment_ring(seg_req, rs.seg_count, 4, Mux(deep_req, 0xF, (SB - 1) >> 12), Const(0, 4))
                m.d.sync += rs.base_hi.eq(Mux(deep_req, 0, (pick << (PB - 12))))
                with m.If(rs.mode_switch_q):        # = mode_switch in this clock (see mode_ok)
                    m.d.sync += [state[s].eq(FREE) for s in range(S)]
            m.d.sync += rs.wm_hi.eq(wm_t)
        # next segment of a running sequence (S4-6 D1): no start rule (the sequence owns slot 0, nothing claimed is
        # overwritten); a stop request between segments ends the sequence (finished segments held) and frees slot 0
        with m.If(seq_active):
            with m.If(stop_req):                 # slot 0 FREE with seq_active 0 (see `state`)
                m.d.sync += [seq_active.eq(0), single_hold.eq(1)]
            with m.Elif(~run):
                m.d.sync += seq_active.eq(0)
            with m.Elif(~single_hold & ~(restart | deep_changed)):
                m.d.sync += start() + [rs.base_hi.eq(rs.seg_base)]

    def _fsm_fill(self, m, rs):
        """Record FSM, FILL: abandon / cut / trigger / element write. in: run, restart, stop_req, scan, rec_deep,
        trig_got, sweep_auto, fmt_set, seq_active, trig (event, arm, idx, lane), arm_q, end_next, e_valid, e_elem,
        skip, skip_left, rec_fmt, wb_next, wmask, e_trig_hit, trig_written, e_end_hit; drives phase, seq_active,
        single_hold, cut, trig_got, trig_idx, end_idx, trig_lane, skip, skip_left, wr.we, wb, rec_fmt, fmt_set,
        last_idx, wrapped, trig_b, trig_written."""
        PD, phase, seq_active, stop_req, scan = rs.PD, rs.phase, rs.seq_active, rs.stop_req, rs.scan
        trig_got, fmt_set, skip, rec_fmt, trig_written = rs.trig_got, rs.fmt_set, rs.skip, rs.rec_fmt, rs.trig_written
        # while a stop request stands only the stop rules govern (the fw writes RUN 0 right after STOP_REQ 1; a
        # ~run term here would abandon a triggered record too). Stopped, deep record (one store, STOP-DEEP D1):
        # with an element written it ends at once through FINISH as DONE (cut; whatever run, sweep or trigger
        # state; SINGLE sets single_hold as for a complete record), no element written after the stop clock;
        # with none written (SKIP) it is abandoned. Stopped, slot record: an untriggered NORMAL/SINGLE record is
        # abandoned, a triggered one finishes, AUTO always ends by itself (pre-fill + auto timeout + post). A
        # scan record freezes. No stop request (facade 0x03 hold): unchanged.
        # Segment sequence (S4-6 D1): a stop request abandons the segment in flight (triggered or not) and holds
        # the finished ones (single_hold); every abandon ends the sequence
        deep_stop = stop_req & ~scan & rs.rec_deep
        seg_stop = stop_req & seq_active
        with m.If((~rs.run & ~stop_req) | rs.restart | (stop_req & ~scan & ~rs.rec_deep & ~trig_got & ~rs.sweep_auto) |
                  (deep_stop & ~fmt_set) | seg_stop):
            m.d.sync += [phase.eq(IDLE), seq_active.eq(0)]   # abandon the record (slot FREE: see `state`)
            with m.If(seg_stop):
                m.d.sync += rs.single_hold.eq(1)
        with m.Elif(deep_stop):
            m.d.sync += [phase.eq(FINISH), rs.cut.eq(1)]                      # cut: DONE as far as written
        with m.Else():
            with m.If(self.trig.event & (self.trig.arm | rs.arm_q) & ~trig_got):
                m.d.sync += [trig_got.eq(1), rs.trig_idx.eq(self.trig.idx), rs.end_idx.eq(rs.end_next),
                             rs.trig_lane.eq(self.trig.lane)]
            with m.If(rs.e_valid & ~(stop_req & scan)):         # stopped scan record: frozen
                fmt = rs.e_elem.fmt
                with m.If(rs.skip_left):
                    m.d.sync += [skip.eq(skip - 1), rs.skip_left.eq(skip != 1)]
                with m.Elif(fmt_set & (fmt != rec_fmt)):
                    m.d.sync += [phase.eq(IDLE), seq_active.eq(0)]   # fmt change -> new record
                with m.Else():
                    m.d.sync += [rs.wr.we.eq(1), rs.wb.eq(rs.wb_next[:PD] & rs.wmask),
                                 rec_fmt.eq(fmt),
                                 fmt_set.eq(1), rs.last_idx.eq(rs.e_elem.idx)]
                    with m.If(rs.wb_next[PD]):
                        m.d.sync += rs.wrapped.eq(1)
                    with m.If(rs.e_trig_hit & ~trig_written):
                        m.d.sync += [rs.trig_b.eq(rs.wb), trig_written.eq(1)]
                    with m.If(trig_written & rs.e_end_hit):
                        m.d.sync += phase.eq(FINISH)

    def _fsm_finish(self, m, rs):
        """Record FSM, FINISH (pointers final): the slot entry / segment table entry and the done broadcast, or the
        abandon by a restart. in: restart, cur, live, seq_active, seg_count, seg_final, sweep_single; drives phase,
        seq_active, info_raw, host_rel, done_pulse, next_no, grace, seg_wr, seg_count, seg_last, seg_any, state,
        single_hold."""
        cur, phase, seq_active, seg_count, single_hold = rs.cur, rs.phase, rs.seq_active, rs.seg_count, rs.single_hold
        with m.If(rs.restart):               # the registered restart hit this record in its last FILL clock
            m.d.sync += [phase.eq(IDLE), seq_active.eq(0)]
        with m.Else():
            m.d.sync += [Array(rs.info_raw)[cur].eq(rs.live.as_value()),
                         Array(rs.host_rel)[cur].eq(0), rs.done_pulse.eq(1),
                         rs.next_no.eq(rs.next_no + 1), phase.eq(WAIT), rs.grace.eq(self.GRACE)]
            with m.If(seq_active):           # segment k = seg_count done: table entry, count; the last one holds
                m.d.comb += rs.seg_wr.eq(1)
                m.d.sync += [seg_count.eq(seg_count + 1), rs.seg_last.eq(seg_count[:4]), rs.seg_any.eq(1)]
                with m.If(rs.seg_final):
                    m.d.sync += [Array(rs.state)[cur].eq(DONE), single_hold.eq(1), seq_active.eq(0)]
            with m.Else():
                m.d.sync += Array(rs.state)[cur].eq(DONE)
                with m.If(rs.sweep_single):
                    m.d.sync += single_hold.eq(1)

    def _done_broadcast(self, m, rs):
        """The done broadcast to every reader port. in: cur, next_no, done_pulse, single_hold, ports; drives
        p.done, p.done_slot, p.done_record_no, p.single_hold."""
        S = rs.S
        done_slot = Signal(range(S), name="done_slot") if S > 1 else Const(0)
        done_no = Signal(16)
        if S > 1: m.d.sync += done_slot.eq(rs.cur)
        m.d.sync += done_no.eq(rs.next_no)
        for p in rs.ports:
            m.d.comb += [p.done.eq(rs.done_pulse), p.done_slot.eq(done_slot), p.done_record_no.eq(done_no),
                         p.single_hold.eq(rs.single_hold)]

    def _status(self, m, rs):
        """Status record and the single_hold / seq_active ends (after the FSM: these assignments win). in:
        cmd.record_start, sweep_single, seg_on, restart, stop_req, phase, scan, seg_any, done_any, seg_count,
        done_pulse; drives single_hold, seq_active, status (stopped, done_any, seg_count, record_done)."""
        phase, single_hold, seg_on = rs.phase, rs.single_hold, rs.seg_on
        # ---- status (interface v3 status [0] stopped, regmap_v3.STATUS_FIELDS stopped) ----------------------------
        # (no scan group count: no v3 row; the MCU reads a roll record's length as take_len 0x5A)
        # `status` [0] stopped = the STOP acknowledge (stock 0x3E, see stop_req): 0 whenever `stop_req` = 0 (stock: 0 in every roll run in simulation);
        # 1 once halted: idle, the GRACE clocks after a DONE (WAIT: no start follows while stopped; a cut deep record is
        # DONE there 3 clocks after the `stop_req` write, STOP-DEEP D1 <= 16 clocks), or the frozen scan record
        # (a held segment sequence stays held in any sweep mode until the record start)
        with m.If(self.cmd.record_start | (~rs.sweep_single & ~seg_on)):     # after the FINISH set above: clear wins
            m.d.sync += single_hold.eq(0)
        with m.If(rs.restart):                       # a record start / layout change ends a running sequence (a new one
            m.d.sync += rs.seq_active.eq(0)          # starts from IDLE through the start rule; slot 0 FREE, see `state`)
        m.d.sync += self.status.stopped.eq((rs.stop_req & ((phase == IDLE) | (phase == WAIT) | ((phase == FILL) & rs.scan)))
                                            | single_hold)
        # interface v3 status / events (docs/46 §3): done_any = status [1] (a DONE record exists), registered once (the
        # take path keeps the comb one); record_done = event [0], one clock per finished record (= the `done` broadcast)
        m.d.sync += self.status.done_any.eq(Mux(seg_on, rs.seg_any, rs.done_any))   # segment layout: a finished segment
        m.d.comb += self.status.seg_count.eq(rs.seg_count)
        m.d.comb += self.status.record_done.eq(rs.done_pulse)
