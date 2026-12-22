# Host read-out engine (spec docs/35): `cmd_take` (stock 0x3A) takes a record (host reader), places the window, and fills one FIFO per
# channel (`fifo_a` / `fifo_b`, stock 0x4B / 0x4C) through a resampler (resample.py); `status` [4] take_ready (stock 0x3B) = 1 once both hold the prefill; reads pop; `cmd_release` (stock 0x4D)
# releases. Not built (not in interface v3, docs/46 §5): interpolation (stock 0x54, MODE_INTERP) and the full-record mode
# (stock 0x39 / 0x4E) - the MCU interpolates, and no firmware uses the full mode.
# Clock domain: core. Ports: slot (SlotPort, reader 'host') + rd (StoreRead) to recorder / store, fifo_ch1 / fifo_ch2
# (FifoRead) to the facade; status record: take_ready (v3 status [4]), take_len (the taken record's element count,
# v3 0x5A) and take_short (its elements missing to the nominal end, v3 0x5C, STOP-DEEP D2); settings = the native readout
# record (register window 0x50-0x5F, docs/46 §4). Re-window (v3 0x5B, B27-FORCE-NORMAL D5): the claimed record again
# through the window rows as now written, no new take (one record per claim: docs/35 'request').
# Segmented memory (S4-6 D3): v3 0x53 seg_sel goes to the recorder (a hold take then answers that segment, a run-mode
# take the newest finished one); the take's answer carries the segment layout, registered here as the store word
# mask / base (iface.record_words); 0x54-0x56 seg_time = the recorder's timestamp at seg_sel.
# Verification: fpga/verify/readout/.
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from .iface import *
from .eg4 import block_ram, carry_split, keep_reg, read_port, write_port
from .resample import Resampler, MODE_PASS, MODE_ZIP
from .reader import TakenRecord, WordFetch

FIFO_DEPTH = 1024
RETRY = 64                                    # clocks between takes while nothing is takeable


# settings record of the readout block (what the facade hands it; table rows docs/46): one field per quantity,
# its width = the sum of the rows that carry it (low word first), signed where its row is. regrecords.check_records fails
# the emit when a name, width, sign or the order differs from the register table
class ReadoutSettings(data.Struct):
    win_start: 16
    zip: 16
    win_len: 16
    run: 1
    depth: 16
    scan: 1
    seg_sel: 4


# status record of the readout block (what it reports to the facade): the read fields in read order, then its
# one-clock event pulses. regrecords.check_records compares it with the register table
class ReadoutStatus(data.Struct):
    take_ready: 1
    seg_time: 40
    take_len: 16
    take_short: 16


class Readout(wiring.Component):
    def __init__(self, slots=SLOTS_MAX):
        self.slots = slots
        super().__init__({
            "slot": Out(SlotPort),
            "rd": Out(StoreRead),
            "fifo_ch1": Out(FifoRead),
            "fifo_ch2": Out(FifoRead),
            "settings": In(ReadoutSettings),
            "cmd": In(Commands),
            "status": Out(ReadoutStatus),
        })

    def elaborate(self, platform):
        m = Module()
        st, cmd = self.settings, self.cmd
        PD = STORE_ADDR_BITS                             # byte pointer bits of a deep record
        WB = PD - 2                                      # word pointer bits (record relative; a slot record wraps in its slot via r_amask)

        # ---- window settings: applied at 0x3A -----------------------------------------------------------------------
        w_start, w_depth, w_len = Signal(16, name="w_start"), Signal(16, name="w_depth"), Signal(16, name="w_len")
        zip_r = Signal(16, name="zip_r")
        hold = Signal()
        scan = Signal()                                  # `scan` (stock 0x26) = 1: take the FILLING record (stock readies in scan mode)
        # ---- record (from the take) --------------------------------------------------------------------------------
        r_fmt = Signal(2, name="r_fmt")
        # the taken record (reader.TakenRecord): store geometry (iface.record_words: slot / deep / segment n, S4-6 D3),
        # word address = (wptr & r_amask) | r_abase, r_start, r_len; registered at info_due (the clock after the take's
        # ack) from the recorder's registered answer (a constant mux on slot / deep / seg_log2 / seg_idx), used from
        # CALC on (>= 1 clock later)
        rec = TakenRecord(self.slot, self.slots)
        r_amask, r_start, r_len = rec.amask, rec.start, rec.length
        r_lane = Signal(name="r_lane")                   # the record's trigger lane (RecordInfo trig_lane, info_due)
        # STOP-DEEP D3: r_short = elements between the last written one and the nominal end of a cut deep record (info
        # short, 0 for every complete record); r_span = r_len + r_short = record start -> nominal end, registered at the
        # take's info_due (one carry from the registered info port), so the window is placed from the nominal end and the
        # trigger sample stays at the MCU's Acq::trig_sample
        r_short = Signal(16, name="r_short")
        r_span = Signal(ELEM_BITS + 2, name="r_span")
        mode = Signal(2)
        # the recorder holds this reader's claim on the taken record: set at the take's ack (not none), cleared where the recorder
        # drops it (release, the next take, arm / run_hold). Gates the re-window.
        claimed = Signal(name="claimed")
        IDLE, TAKE, WAITACK, RETRYW, CALC, PLACE, LOAD, READY = range(8)
        state = Signal(range(8))
        # == (state == LOAD) | (state == READY), registered (unregistered, state decode -> req -> grant -> wptr CE took
        # 7 LUT levels):
        # load points = every state.eq into / out of LOAD and READY below (PLACE, release, arm / run_hold,
        # re-window, cmd_take); 0 clocks to the use
        active = Signal()
        prefilled = Signal()                             # both FIFOs hold the prefill (registered, section ready below)
        retry = Signal(range(RETRY))
        restart = Signal()                               # pulse: channel pipelines start at the window's first word (first_byte, not a register
                                                         # written in the same clock); a register = the PLACE clock, set
                                                         # at CALC -> PLACE (decoded from the command, cmd -> restart -> pend/take
                                                         # -> resample rp_addr/k/err missed timing); a req/release
                                                         # in the PLACE clock does not suppress it (pipelines reset, active 0)
        first_drop = Signal(2)                           # samples to drop from the first word

        peak = r_fmt == FMT_PEAK
        cap_mask = Mux(peak, r_amask, Cat(Const(1, 1), r_amask))    # elements per ring (slot / store / segment) - 1
        # first = (sample_dom ? 2 x end : end) - depth + win_start (docs/46 §4), no lead added: the MCU sends the final
        # first sample (mcu/fpgamap window.rs: display windows place the trigger sample Acq::trig_sample at column 150,
        # record takes start at 0). end = the nominal end = start + length + short (STOP-DEEP D3; short = 0: the last
        # written element + 1 as before); 16 + 17 + 16 bit operands stay below 2^18, the cap mask takes the ring modulo
        end_elem = Signal(18, name="end_elem")
        m.d.sync += end_elem.eq(r_start + r_span)   # nominal last + 1
        # w_off_m1 = start - depth - 1 = start + ~depth (19-bit two's complement) as two registered carry stages (single
        # 19-bit register-register carries took 10.0-10.3 ns); w_start/w_depth load at IDLE -> TAKE (w_off_m1 settles 2
        # clocks later, before WAITACK's ack) or at a re-window. The 1 comes back as first_raw's carry-in (first_cin):
        # DUAL / PEAK always 1 (first = end + start - depth as before), SINGLE the record's trigger lane (below)
        w_off_m1 = carry_split(m, "w_off_m1", w_start, Cat(~w_depth, Const(0b111, 3)), 19)
        # FMT_SINGLE: depth (0x1A) and start count merged samples, an element holds 2:
        # first = 2 x end + w_off_m1 + trigger lane in samples (NEXT-IMAGE D3b): the trigger sample 2 x trig + lane sits
        # at ONE window index for both pair samples (trig_sample + 1 of the lane-blind window, which placed lane 1 one
        # index later); a lane 0 record starts the window one sample before the pair-aligned one. Ring full (the depth
        # = the record's ring: the largest depth of a slot / deep / segment record): that sample is not in the record
        # (the ring holds depth samples, pair-aligned), so the carry is 1 there (record-end case: the lane-blind window,
        # only record samples; the trigger at trig_sample + lane). A ring above the depth holds it: the record keeps
        # more than depth / 2 + 1 elements before its end (HYPOTHESIS H-D3B-PRE: the arming need pre_len / 2 + PRE_ADD +
        # ARM_MARGIN elements before the trigger with the MCU split pre_len + post_len = depth + 32, mcu/scope-core
        # acq.rs AcqRegs::centred; readout tb row L)
        # PEAK (stock simulation: the stock FW writes in PEAK the read-out registers of SINGLE / DUAL ZIP):
        # PEAK = sample domain too, an element holds (min, max) per channel = 2 samples (sample_dom)
        r_single = r_fmt == FMT_SINGLE
        # ring_full: the depth (0 = 65536) reaches the record's ring in samples (SINGLE: 4 per store word, mask
        # {r_amask, 11}; a depth above the ring is a window past the ring anyway). Registered from registers: r_amask
        # loads at info_due (1 clock before end_elem, 2 before first_raw reads first_cin), w_depth at the TAKE /
        # re-window (2 clocks before first_raw reads w_off_m1); load point every clock, >= 1 clock to the use
        ring_full = Signal(name="ring_full")
        m.d.sync += ring_full.eq(((w_depth & ~Cat(Const(0b11, 2), r_amask)) != 0) | (w_depth == 0))
        first_cin = Signal(name="first_cin")             # comb: one LUT into the low stage's carry-in
        m.d.comb += first_cin.eq(~r_single | ring_full | r_lane)
        sample_dom = Signal(name="sample_dom")           # registered with r_fmt (info_due), CALC >= 2 clocks later
        m.d.sync += sample_dom.eq(r_single | peak)
        end_s = Signal(19, name="end_s")                 # registered: no mux in front of the first_raw carry
        m.d.sync += end_s.eq(Mux(sample_dom, end_elem << 1, end_elem))
        CALC_CLOCKS = 7                                   # end_elem, end_s, first_raw x2, first, first_byte, + 1
        calc_wait = Signal(range(CALC_CLOCKS + 1))
        first_raw = carry_split(m, "first_raw", end_s, w_off_m1, 19, cin=first_cin)
        first = Signal(ELEM_BITS + 1, name="first")     # elements (SINGLE: samples); registered (unregistered, carry -> cap mask ->
        m.d.sync += first.eq(first_raw[0:ELEM_BITS + 1] & Mux(sample_dom, Cat(Const(1, 1), cap_mask), cap_mask))  # peak shift took 10.0 ns)
        # first_byte registered (unregistered, end_s + w_off_m1 carry -> cap mask -> peak shift mux -> wptr took 10.1 ns);
        # its operands are registered settings, settled long before the restart (the CALC clocks lie between)
        first_byte = Signal(ELEM_BITS + 2, name="first_byte")
        # PEAK: word = first >> 1, first_drop = first & 1 (as DUAL: 2 samples per channel per word)
        m.d.sync += first_byte.eq(Mux(r_single, first, first << 1))

        # restart_set = next value of restart; each resampler gets its own keep_reg copy (fanout split: one shared
        # restart took a 4.0 ns route + 4 LUT levels to the resampler CEs), same clock as restart
        restart_set = Signal()
        m.d.sync += restart.eq(restart_set)
        # the take's port defaults + info_due default first (set at a take's ack below, reader.TakenRecord.defaults)
        rec.defaults(m, Mux(scan, TAKE_FILLING, Mux(hold, TAKE_DONE_ELSE_FILLING, TAKE_NEWER_THAN)))
        with m.If(cmd.cmd_release):
            rec.release(m)
            m.d.sync += [state.eq(IDLE), active.eq(0)]
        with m.Elif(cmd.cmd_arm | cmd.cmd_run_hold):
            # the recorder may overwrite the record from here on: the read-out ends (no slot.release: the recorder drops
            # the claim itself, recorder.py host_drop)
            m.d.sync += [state.eq(IDLE), active.eq(0)]
        with m.Elif(cmd.cmd_rewindow & claimed):
            # re-window (B27-FORCE-NORMAL D5): no slot.mark, no slot.take: a run-mode take marks the newest DONE as
            # released and answers only a later one (recorder.py host_rel / TAKE_NEWER_THAN), so a second take per
            # shadow run waited for a second record. The record (r_amask, r_abase, r_fmt, r_start, r_len) stays as taken;
            # CALC derives first from the new w_start / w_depth: w_off_m1 2 clocks + first_raw 2 + first + first_byte =
            # 6 clocks after this load, CALC_CLOCKS (7) clocks to the restart; PLACE / LOAD refill the FIFOs (READY drops)
            m.d.sync += [state.eq(CALC), calc_wait.eq(CALC_CLOCKS - 1), active.eq(0), w_start.eq(st.win_start),
                         w_depth.eq(st.depth), w_len.eq(st.win_len), zip_r.eq(st.zip)]
        with m.Elif(cmd.cmd_take):
            # HYPOTHESIS (stock simulation: run-mode 0x3A -> 0x3B after the next record DONE, 12-15 ms at 200 us):
            # a run-mode take waits for a record DONE after the request; a held SINGLE sweep has none coming
            # (hold = ~run or single_hold, docs/46 §4 row 0x12)
            run_take = st.run & ~self.slot.single_hold
            m.d.comb += self.slot.mark.eq(run_take & ~st.scan)
            m.d.sync += [state.eq(TAKE), active.eq(0), w_start.eq(st.win_start), w_depth.eq(st.depth),
                         w_len.eq(st.win_len), zip_r.eq(st.zip), hold.eq(~run_take),
                         scan.eq(st.scan)]
        with m.Else():
            with m.Switch(state):
                # the take (reader.TakenRecord): none -> retry after RETRY clocks; taken -> claimed, CALC (the record
                # loads at info_due, so CALC waits one clock more than after a re-window); mode PEAK too
                rec.take_cases(m, state, TAKE, WAITACK, none=[state.eq(RETRYW), retry.eq(RETRY - 1)],
                               taken=[claimed.eq(1), state.eq(CALC), calc_wait.eq(CALC_CLOCKS),
                                      mode.eq(Mux(zip_r[1:16] != 0, MODE_ZIP, MODE_PASS))])
                with m.Case(RETRYW):
                    m.d.sync += retry.eq(retry - 1)
                    with m.If(retry == 0):
                        m.d.sync += state.eq(TAKE)
                with m.Case(CALC):
                    # mode of the window: a take set it at the ack (same zip_r), a re-window loaded a new zip_r
                    m.d.sync += [calc_wait.eq(calc_wait - 1), mode.eq(Mux(zip_r[1:16] != 0, MODE_ZIP, MODE_PASS))]
                    with m.If(calc_wait == 0):
                        m.d.sync += state.eq(PLACE)
                        m.d.comb += restart_set.eq(1)
                with m.Case(PLACE):
                    m.d.sync += [state.eq(LOAD), active.eq(1), first_drop.eq(Mux(r_single, first_byte[0:2], first_byte[1]))]
                with m.Case(LOAD):
                    # in the commands' Else: a release / re-window / take in the clock that leaves LOAD wins
                    with m.If(prefilled):
                        m.d.sync += state.eq(READY)
        # record of the take: info / seg_log2 / seg_idx valid in the clock after the ack (info_due); r_* load there,
        # CALC's chain (end_elem .. first_byte, CALC_CLOCKS) starts from them
        rec.load(m, lambda i: [r_fmt.eq(i.fmt), r_short.eq(i.short), r_lane.eq(i.trig_lane),
                               r_span.eq(i.length + i.short)])
        # claim cleared where the recorder drops it: release, the next take, arm / run_hold (its host_drop, one clock
        # later: no ack can set the claim there, the command above left WAITACK)
        with m.If(cmd.cmd_release | cmd.cmd_take | cmd.cmd_arm | cmd.cmd_run_hold):
            m.d.sync += claimed.eq(0)

        # ---- channel pipelines: word fetch -> samples -> resampler -> FIFO ----------------------------------------------
        fifos = (self.fifo_ch1, self.fifo_ch2)
        # the word fetch (reader.WordFetch, two fetchers = the channels): grant = the channel of the request offered
        # this clock (round robin), a tag pipeline routes the answer; every channel restarts at the window's first word
        fetch = WordFetch(m, rec, self.rd, 2)
        fetch.run(m, restart, first_byte[2:2 + WB])
        counts = []
        quiet = Signal(range(8))                          # resampler pipeline flush after a restart (MAC in flight)
        quiet_done = Signal(init=1)                       # == (quiet == 0), registered with quiet (req path timing); 0 clocks to the use
        with m.If(restart):
            m.d.sync += [quiet.eq(7), quiet_done.eq(0)]
        with m.Elif(quiet != 0):
            m.d.sync += [quiet.eq(quiet - 1), quiet_done.eq(quiet == 1)]
        for c in range(2):
            rs = Resampler()
            m.submodules[f"resample{c}"] = rs
            ratio = Signal(16, name=f"ratio{c}")       # registered: zip_r set at the request, PLACE clocks later
            m.d.sync += ratio.eq(zip_r)
            m.d.comb += [rs.mode.eq(mode), rs.ratio.eq(ratio), rs.restart.eq(keep_reg(m, f"restart_rs{c}", restart_set))]
            sb = [Signal(8, name=f"sb{c}_{k}") for k in range(4)]
            sn, si = Signal(3, name=f"sn{c}"), Signal(3, name=f"si{c}")
            si_next = Signal(4, name=f"si_next{c}")         # one incrementer for the load and the drained compare
            m.d.comb += si_next.eq(si + 1)
            b = self.rd.rdata
            got = fetch.got[c]
            # drained = (si == sn) as a register (as a compare, si -> compare -> req -> grant -> store address / wptr CE
            # took 5 LUT levels and missed timing), set in every branch that loads si / sn; got and a take never meet (a
            # fetch is offered only while drained, no take until its word arrives)
            drained = Signal(init=1, name=f"drained{c}")
            got_count = Signal(3, name=f"got_count{c}")   # sn loaded with a word (r_fmt Switch below)
            m.d.comb += got_count.eq(Mux(r_fmt == FMT_SINGLE, 4, 2))
            fetch.request(m, c, active & drained & quiet_done)   # no fetch during the flush (V4: first sample masked)
            with m.If(restart):
                m.d.sync += [sn.eq(0), si.eq(0), drained.eq(1)]
            with m.Else():
                with m.If(got):
                    m.d.sync += drained.eq(0)
                    with m.Switch(r_fmt):
                        with m.Case(FMT_SINGLE):
                            m.d.sync += [sb[k].eq(b[k]) for k in range(4)] + [sn.eq(4)]
                        with m.Case(FMT_PEAK):
                            m.d.sync += [sb[0].eq(b[2 * c]), sb[1].eq(b[2 * c + 1]), sn.eq(2)]
                        with m.Default():
                            m.d.sync += [sb[0].eq(b[c]), sb[1].eq(b[2 + c]), sn.eq(2)]
                    m.d.sync += si.eq(0)
                with m.If(rs.i_valid & rs.i_ready):
                    m.d.sync += [si.eq(si_next), drained.eq(si_next == sn)]
            # first word after a restart: drop the samples before the window
            first_q = Signal(name=f"first_q{c}")
            with m.If(restart):
                m.d.sync += first_q.eq(1)
            with m.Elif(got & first_q):
                m.d.sync += [first_q.eq(0), si.eq(first_drop), drained.eq(first_drop == got_count)]
            m.d.comb += [rs.i_valid.eq(active & ~drained), rs.i_data.eq(Array(sb)[si[0:2]])]

            # FIFO: BRAM 1024 x 8, read port addressed at the next head (prefetch, docs/31 §7)
            mem = block_ram(8, FIFO_DEPTH)
            m.submodules[f"fifo{c}"] = mem
            wp_, rp_ = write_port(mem, f"fifo{c}_write"), read_port(mem, f"fifo{c}_read")
            wa, ra = Signal(10, name=f"fifo_wa{c}"), Signal(10, name=f"fifo_ra{c}")
            count = Signal(11, name=f"fifo_count{c}")
            counts.append(count)
            f = fifos[c]
            popped = f.pop & f.valid
            # read k returns element k (no dummy first read): data = the
            # BRAM head (read address ra_next -> rp_.data = mem[ra] one clock later; the BRAM output feeds the facade data_q
            # register); valid stays 0 in the clock after a write to the read address (fresh: stale BRAM read)
            nonempty_d, fresh = Signal(name=f"nonempty_d{c}"), Signal(name=f"fresh{c}")
            # count != 0 as a register loaded from count_next (as a compare, the 11-bit count compare -> valid -> facade
            # pop -> delta -> count_next loop took 11.8 ns); same value as count != 0 in every clock
            nonzero = Signal(name=f"fifo_nonzero{c}")
            # read address = plain mux of two registers (synthesis turns `popped ? ra + 1 : ra` into ra + popped, a
            # 10-bit LUT ripple behind the FIFO valid in front of the BRAM address)
            ra_plus1 = Signal(10, name=f"fifo_ra_plus1{c}", init=1)
            ra_next = Mux(popped, ra_plus1, ra)
            # fill level: one add of +1 / -1 / 0 (count + en - popped is a three-operand sum, no single carry chain)
            delta = Mux(wp_.en == popped, 0, Mux(wp_.en, 1, 0x7FF))
            count_next = count + delta
            # space registered (unregistered, count compare -> resampler stall took 9.8 ns); one clock old, so one entry more
            # margin: count <= old count + 1 < FIFO_DEPTH - 3 still holds
            space = Signal(name=f"fifo_space{c}")
            m.d.sync += space.eq(count < FIFO_DEPTH - 4)
            m.d.comb += [wp_.addr.eq(wa), wp_.data.eq(rs.o_data), wp_.en.eq(rs.o_valid & active & quiet_done),
                         rp_.addr.eq(ra_next), rs.space.eq(space),
                         f.valid.eq(nonempty_d & nonzero & ~fresh),
                         f.data.eq(Cat(rp_.data, rp_.data[7].replicate(8)))]
            # fresh without the wa == ra_next compare (fifo_nonzero -> popped -> wa == ra_next -> fresh took 5 LUT levels;
            # synthesis folds two parallel compares back into one behind the popped mux): wa, ra, count reset together and advance by en,
            # popped, en - popped, and count <= FIFO_DEPTH - 3 < 1024, so wa - ra = count (mod 1024): wa == ra <=> count 0
            # (~nonzero), wa == ra + 1 <=> count 1 (fifo_one, registered like nonzero). Same function as wa == ra_next
            one = Signal(name=f"fifo_one{c}")
            fresh_at = Mux(popped, one, ~nonzero)
            m.d.sync += [nonempty_d.eq(nonzero), fresh.eq(wp_.en & fresh_at)]
            with m.If(restart | ~active):
                m.d.sync += [wa.eq(0), ra.eq(0), ra_plus1.eq(1), count.eq(0), nonempty_d.eq(0), nonzero.eq(0), one.eq(0)]
            with m.Else():
                m.d.sync += [wa.eq(wa + wp_.en), ra.eq(ra_next), ra_plus1.eq(Mux(popped, (ra_plus1 + 1)[:10], ra_plus1)),
                             count.eq(count_next)]
                # count_next != 0 without the count carry (pop -> count_next carry -> != 0 took 10.7 ns):
                # a write alone makes it nonzero, a pop alone leaves count - 1, otherwise unchanged
                with m.If(wp_.en & ~popped):
                    m.d.sync += [nonzero.eq(1), one.eq(~nonzero)]
                with m.Elif(popped & ~wp_.en):
                    m.d.sync += [nonzero.eq(count != 1), one.eq(count == 2)]

        # ---- ready (`status` [4] take_ready, stock 0x3B): both FIFOs hold the prefill = min(0x20 + 1, FIFO_DEPTH - 24) -------------------------------
        thr = Signal(11)
        m.d.sync += thr.eq(Mux(w_len >= FIFO_DEPTH - 25, FIFO_DEPTH - 24, w_len + 1))
        # prefill reached, registered (two 11-bit count >= thr compares into the state enable took 10.0 ns): READY one
        # clock later; only sampled in LOAD (counts reset at PLACE, so no count of the previous window leaks in)
        # compares on carry chains (as LUT logic: 7 levels thr -> prefilled)
        below = [counts[c] < thr for c in range(2)]
        m.d.sync += prefilled.eq((state == LOAD) & ~below[0] & ~below[1])
        # take_len (v3 0x5A): element count of the taken record = r_len (latched at info_due), saturated at 0xFFFF;
        # holds until the next take's WAITACK (a FILLING roll take: the count so far, docs/46 §4)
        len_saturated = r_len[ELEM_BITS:] != 0
        take_len = Signal(16, name="take_len")       # named: verify.sh damage R matches `assign take_len = ...`
        m.d.comb += take_len.eq(Mux(len_saturated, 0xFFFF, r_len[0:16]))
        m.d.comb += self.status.take_len.eq(take_len)
        # take_short (v3 0x5C): the taken record's info short (saturated at 0xFFFF by the recorder), same validity as
        # take_len; 0 for a complete record and a FILLING take
        m.d.comb += self.status.take_short.eq(r_short)
        m.d.comb += self.status.take_ready.eq(state == READY)
        # segmented memory (S4-6 D3/D4): 0x53 seg_sel to the recorder (its hold take's segment, the table read), 0x54-0x56
        # = the recorder's registered timestamp at seg_sel
        m.d.comb += [self.slot.seg_sel.eq(st.seg_sel), self.status.seg_time.eq(self.slot.seg_time)]
        return m
