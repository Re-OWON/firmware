# Facade tb, register interface v3 (build host, amaranth venv; run by fpga/verify/facade/verify.sh): Facade()
# under amaranth.sim, the EXMC bus (the MCU's external memory bus) driven in 125 MHz clock steps (write: NWE low 10
# clocks; read: d_out sampled 15 clocks after NOE).
# Rows (docs/46 §1, §3): map_rev / caps / build words, status levels (no side effect), events sticky + W1C
# (record done, take ready rising edge, span swap, FIFO underrun, stream overrun, commit error), an event in the
# clearing write stays set, the write-stream rows (regmap_v3.WSTREAM: data words, pointers, gen_jump) = one word at
# their own address, take_len (0x5A) = the readout's taken-record length on the bus, every S row (regmap_v3.COMMANDS)
# = one clock of its command and no stream word, the stats rows 0xF4-0xF7 / 0xFC-0xFF in the docs/46
# packing read straight from the stats record (no facade pair snapshot), APPLY rows pending until the record-start bus
# write, then every consumer at once, cmd.record_start = one clock per record-start bus write (ARM, run 0 -> 1, stop
# release 1 -> 0) on that apply edge, none for other writes, FIFO underrun also for a read whose valid drops before its
# pop (the facade owns the pop decision), the 40-bit generator phase step; caps-gated rows (regmap_v3 ROW_CAPS,
# X9-TESTFLAG): on the test-image caps (regmap_v3.image_caps test=True) the screenshot rows work, on a second facade
# with the product caps the rows of the test image alone ignore writes (tb_rows.py checks every absent row with caps = 0).
# Every row of the table (settings routing, read and write sweep of all addresses, absent rows, power-up values, events
# against their clear): tb_rows.py, run from here, counted in RESULT v3.
# Timed section (tb_timed, EXMC-FACADE D3/D4): the bus on a ns time base in the chip tb's write / mode-A read shapes and
# the stock mode-1 shapes, strobe phase swept 0..7 ns per write path / read kind ("SWEEP" lines); a FIFO model with a
# live source (readout.py pop & valid); the F1 case and the D6 window sweep count apart ("RESULT f1"); the bus limits of
# docs/41 section 2 (tb_limits): distance of back-to-back writes, smallest gap between two reads, late address, one stray
# sample on NOE, on NWE and on the address.
# Usage: cd fpga && $AMARANTH_PY verify/facade/tb_v3.py DIR   (DIR holds the hds307s package: fpga/ or a
# damaged copy). Last line: RESULT v3 ok=N bad=M
import os
import sys
sys.path.insert(0, sys.argv[1])

from amaranth.hdl import Signal
from amaranth.sim import Simulator

from hds307s.facade import Facade
from hds307s import regmap_v3 as V
from hds307s.iface import WRITE_GAP_MIN
from hds307s.regmap_v3 import image_caps
import tb_rows                      # every row of the register table (rows.tsv); models the flip-flop cell of keep_reg

rows_ok = tb_rows.run()             # first: these checks also name the row when a broken table stops the sections below

if not rows_ok:                     # the table is refused: Facade() cannot be built
    print("RESULT f1 ok=0 bad=0 (not run)")
    print(f"RESULT v3 ok={tb_rows.res['ok']} bad={tb_rows.res['bad']}")
    sys.exit(0)

CAPS, BUILD = image_caps(False, test=True), 0xBEEF          # test image: every debug row present
PRODUCT_CAPS = image_caps(False, test=False)                 # product image: no debug row (gen_mod rows only)
A = V.ADDR
EV = {n: 1 << b for n, b in V.EVENTS.items()}
dut = Facade(caps=CAPS, build=BUILD)
x = dut.exmc
res = dict(tb_rows.res)           # RESULT v3 counts the table checks and the sections below
res_f1 = {"ok": 0, "bad": 0}      # F1 case (D4) + D6 window sweep: its own RESULT line (valid_q, EXMC-FACADE D6)


def chk(got, exp, what, bucket=None):
    """count one check in bucket (default res; res_f1 = the F1 checks, judged apart, see tb_timed); True = ok"""
    bucket = res if bucket is None else bucket
    if got == exp:
        bucket["ok"] += 1
        return True
    bucket["bad"] += 1
    fmt = (lambda v: f"0x{v:04x}") if isinstance(got, int) and isinstance(exp, int) else repr
    print(f"BAD {what}: got {fmt(got)} exp {fmt(exp)}")
    return False


async def wr(ctx, a, d):
    ctx.set(x.addr, a); ctx.set(x.d_in, d); ctx.set(x.ncs, 0)
    await ctx.tick().repeat(5)
    ctx.set(x.nwe, 0)
    await ctx.tick().repeat(10)
    ctx.set(x.nwe, 1)
    await ctx.tick()
    ctx.set(x.ncs, 1)
    await ctx.tick().repeat(4)


async def wr_seen(ctx, a, d):
    """wr() plus 8 idle clocks; returns every write-stream word (addr, data) seen meanwhile"""
    seen = []
    steps = [(x.addr, a), (x.d_in, d), (x.ncs, 0)], 5, [(x.nwe, 0)], 10, [(x.nwe, 1)], 1, [(x.ncs, 1)], 12
    for st in steps:
        if isinstance(st, list):
            for sig, v in st:
                ctx.set(sig, v)
            continue
        for _ in range(st):
            await ctx.tick()
            if ctx.get(dut.wstream.valid):
                seen.append((ctx.get(dut.wstream.addr), ctx.get(dut.wstream.data)))
    return seen


async def rd(ctx, a):
    ctx.set(x.addr, a); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
    await ctx.tick().repeat(15)
    q = ctx.get(x.d_out)
    ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
    await ctx.tick().repeat(4)
    return q


def status_sources(d):
    """status bit name -> the block status field that drives it (regmap_v3.STATUS_FIELDS, status row 0x0E)"""
    return {n: getattr(getattr(d, V.STATUS_FIELDS[n][0] + "_status"), n) for n in V.STATUS}


async def pulse(ctx, sig):
    ctx.set(sig, 1); await ctx.tick(); ctx.set(sig, 0); await ctx.tick()


async def tb(ctx):
    for s in (x.ncs, x.nwe, x.noe):
        ctx.set(s, 1)
    await ctx.tick().repeat(8)
    # base rows
    chk(await rd(ctx, A["map_rev"]), V.MAP_REV, "map_rev")
    chk(await rd(ctx, A["caps"]), CAPS, "caps")
    chk(await rd(ctx, A["build"]), BUILD, "build")
    # status: each source alone at its bit(s), then all; two reads = no side effect
    src = status_sources(dut)
    full = 0
    for name, pos in V.STATUS.items():
        lsb, width = pos if isinstance(pos, tuple) else (pos, 1)
        for v in range(1, 1 << width):
            ctx.set(src[name], v)
            await ctx.tick().repeat(2)
            chk(await rd(ctx, A["status"]), v << lsb, f"status {name}={v}")
        full |= ((1 << width) - 1) << lsb
        ctx.set(src[name], 0)
    for name, pos in V.STATUS.items():
        lsb, width = pos if isinstance(pos, tuple) else (pos, 1)
        ctx.set(src[name], (1 << width) - 1)
    await ctx.tick().repeat(2)
    chk(await rd(ctx, A["status"]), full, "status all")
    chk(await rd(ctx, A["status"]), full, "status all, 2nd read")
    for name in V.STATUS:
        ctx.set(src[name], 0)
    await ctx.tick().repeat(2)
    # events: the take-ready edge above set its bit; clear all first (W1C 0xFFFF)
    await wr(ctx, A["events"], 0xFFFF)
    chk(await rd(ctx, A["events"]), 0, "events after clear all")
    for name, (blk, field, edge) in V.EVENT_SOURCES.items():
        if blk == "facade" or edge != "pulse":       # facade-internal sources and the take-ready edge: own rows below
            continue
        sig = getattr(getattr(dut, blk + "_status"), field)
        await pulse(ctx, sig)
        chk(await rd(ctx, A["events"]), EV[name], f"event {name} set")
        chk(await rd(ctx, A["events"]), EV[name], f"event {name} sticky (read no side effect)")
        await wr(ctx, A["events"], EV[name])
        chk(await rd(ctx, A["events"]), 0, f"event {name} W1C")
    # take ready: rising edge only (a steady level does not set it again after a clear)
    ctx.set(dut.readout_status.take_ready, 1)
    await ctx.tick().repeat(2)
    chk(await rd(ctx, A["events"]), EV["take_ready"], "event take_ready on rise")
    await wr(ctx, A["events"], EV["take_ready"])
    chk(await rd(ctx, A["events"]), 0, "event take_ready: steady level, no re-set")
    # take_len (0x5A): after a take (ready), the readout's value of that take on the bus; the next take's value next
    for n in (4000, 0xFFFF, 37):
        ctx.set(dut.readout_status.take_len, n)
        await ctx.tick().repeat(2)
        chk(await rd(ctx, A["take_len"]), n, f"take_len {n} after a take")
    chk(await rd(ctx, A["take_len"]), 37, "take_len 2nd read (no side effect)")
    # take_short (0x5C, STOP-DEEP D2/D5): the readout's value of the take on the bus, independent of take_len (each row
    # its own port), saturated value passed as is; no side effect
    for n, short in ((4000, 0), (16000, 1234), (37, 0xFFFF)):
        ctx.set(dut.readout_status.take_len, n)
        ctx.set(dut.readout_status.take_short, short)
        await ctx.tick().repeat(2)
        chk(await rd(ctx, A["take_short"]), short, f"take_short {short} (take_len {n})")
        chk(await rd(ctx, A["take_len"]), n, f"take_len {n} beside take_short {short}")
    chk(await rd(ctx, A["take_short"]), 0xFFFF, "take_short 2nd read (no side effect)")
    ctx.set(dut.readout_status.take_short, 0)
    ctx.set(dut.readout_status.take_len, 0)
    ctx.set(dut.readout_status.take_ready, 0)
    await ctx.tick().repeat(2)
    # W1C clears only the written bits
    await pulse(ctx, dut.recorder_status.record_done); await pulse(ctx, dut.compose_status.span_swap)
    await wr(ctx, A["events"], EV["record_done"])
    chk(await rd(ctx, A["events"]), EV["span_swap"], "W1C leaves the unwritten bit")
    await wr(ctx, A["events"], EV["span_swap"])
    # an event during the clearing write stays set
    ctx.set(dut.recorder_status.record_done, 1)
    await wr(ctx, A["events"], EV["record_done"])
    ctx.set(dut.recorder_status.record_done, 0)
    await ctx.tick()
    chk(await rd(ctx, A["events"]), EV["record_done"], "event in the clearing write stays")
    await wr(ctx, A["events"], 0xFFFF)
    # FIFO underrun: read of fifo_a with no valid element sets it; with a valid element not
    fifo_a = A["fifo_a"]
    ctx.set(dut.fifo_ch1.valid, 1)
    await rd(ctx, fifo_a)
    chk(await rd(ctx, A["events"]), 0, "fifo read with valid: no underrun")
    ctx.set(dut.fifo_ch1.valid, 0)
    await rd(ctx, fifo_a)
    chk(await rd(ctx, A["events"]), EV["fifo_underrun"], "fifo read while empty: underrun")
    await wr(ctx, A["events"], 0xFFFF)
    # valid drops during a read (valid at rd_start, gone before rd_end, e.g. a FIFO reset): the facade pops (its
    # decision, valid_q), the source pops nothing (readout.py popped = pop & valid) -> underrun (pop & ~valid)
    ctx.set(dut.fifo_ch1.valid, 1)
    ctx.set(x.addr, fifo_a); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
    await ctx.tick().repeat(14)
    ctx.set(dut.fifo_ch1.valid, 0)
    pops = 0
    await ctx.tick()
    ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
    for _ in range(4):
        await ctx.tick()
        pops += ctx.get(dut.fifo_ch1.pop)
    chk(pops, 1, "fifo read, valid drops during the read: the facade still pops (pop decision at rd_start)")
    chk(await rd(ctx, A["events"]), EV["fifo_underrun"], "fifo read, valid drops during the read: underrun")
    await wr(ctx, A["events"], 0xFFFF)
    # commit error: low word staged, then another COMMIT group's word before the high word
    g1, g2 = V.COMMIT[0], V.COMMIT[1]
    await wr(ctx, g1[0], 0x1234); await wr(ctx, A["run"], 0); await wr(ctx, g1[-1], 0x0001)
    chk(await rd(ctx, A["events"]), 0, "commit: other (non-group) write between low and high = no error")
    await wr(ctx, g1[0], 0x1234); await wr(ctx, g2[0], 0x5678)
    chk(await rd(ctx, A["events"]), EV["commit_error"], "commit: other group's word before high = error")
    await wr(ctx, g1[-1], 0x0001); await wr(ctx, g2[-1], 0x0002)
    await wr(ctx, A["events"], 0xFFFF)
    await wr(ctx, g1[-1], 0x0001)
    chk(await rd(ctx, A["events"]), 0, "commit: high word alone = no error")
    # write-stream rows (regmap_v3.WSTREAM: data words, pointers, gen_jump 0x89) = one word at the row's own address
    looped = set()
    for ea in sorted(V.WSTREAM):
        seen = await wr_seen(ctx, ea, 0x000B)
        chk(len(seen), 1, "stream row 0x%02x: one stream word" % ea)
        chk(seen[0][0] if seen else 0, ea, "stream row 0x%02x: stream address" % ea)
        chk(seen[0][1] if seen else 0, 0x000B, "stream row 0x%02x: stream data" % ea)
        looped.add(ea)
    chk(int({A["span_ptr"], A["span_data"], A["gen_jump"], A["gen_data"], A["ref_data"]} <= looped), 1,
        "span / gen / REF rows on the write stream")
    # S rows (regmap_v3.COMMANDS, e.g. cmd_stats_snap 0xEF, cmd_span_swap 0x6A): exactly one clock of its command, no
    # other command, no write-stream word
    for ca, field in sorted(V.COMMANDS.items()):
        hits, others, words = 0, 0, 0
        steps = [(x.addr, ca), (x.d_in, 0), (x.ncs, 0)], 5, [(x.nwe, 0)], 10, [(x.nwe, 1)], 1, [(x.ncs, 1)], 12
        for st in steps:
            if isinstance(st, list):
                for sig, v in st:
                    ctx.set(sig, v)
                continue
            for _ in range(st):
                await ctx.tick()
                hits += ctx.get(getattr(dut.cmd, field))
                others += sum(ctx.get(getattr(dut.cmd, f)) for f in V.COMMANDS.values() if f != field)
                words += ctx.get(dut.wstream.valid)
        chk(hits, 1, "0x%02x %s: one cmd.%s clock" % (ca, V.V3[ca][0], field))
        chk(others, 0, "0x%02x %s: no other command" % (ca, V.V3[ca][0]))
        chk(words, 0, "0x%02x %s: no write-stream word" % (ca, V.V3[ca][0]))
    # stats rows 0xF4-0xF7 / 0xFC-0xFF (docs/46 §4): each row = its stats record field, hi row = bits 31:16 of the
    # counter (the extremes rows went in map_rev 7)
    ss = dut.stats_status
    vals = {1: dict(events=0x2ABCDEF, ticks=0x5123456), 2: dict(events=0x1357924, ticks=0x7FEDCBA)}
    for ch, v in vals.items():
        for k, val in v.items():
            ctx.set(getattr(ss, f"{k}_ch{ch}"), val)
    await ctx.tick().repeat(2)
    for ch, v in vals.items():
        exp = {"events_hi": v["events"] >> 16, "events_lo": v["events"] & 0xFFFF,
               "ticks_hi": v["ticks"] >> 16, "ticks_lo": v["ticks"] & 0xFFFF}
        for n, e in exp.items():
            chk(await rd(ctx, A[f"{n}_ch{ch}"]), e, f"stats row {n}_ch{ch} (0x{A[f'{n}_ch{ch}']:02x})")
    # high word first, then the record changes, then the low word: the low word is the new one (the stats block's
    # snapshot keeps a pair together, the facade does not)
    await rd(ctx, A["events_hi_ch1"])
    ctx.set(ss.events_ch1, 0x0004321)
    await ctx.tick().repeat(2)
    chk(await rd(ctx, A["events_lo_ch1"]), 0x4321, "events_lo after events_hi + record change = the new low word")
    chk(len(await wr_seen(ctx, A["gen_gain"], 0x0123)), 0, "settings word gen_gain: no stream word")
    # APPLY rows (docs/46 §4 row 0x10): an APPLY row write waits in the facade; the record-start bus write itself (ARM
    # 0x10, run 0 -> 1, stop release 1 -> 0) moves every pending copy to the consumers on the same edge as its command
    rs, fs, ro = dut.recorder_settings, dut.frontend_settings, dut.readout_settings

    async def wr_watch(ctx, a, d):
        """wr() plus 12 idle clocks; per clock (cmd.cmd_arm, cmd.record_start, rs.pre_len, fs.sample_div, rs.scan)"""
        got = []
        steps = [(x.addr, a), (x.d_in, d), (x.ncs, 0)], 5, [(x.nwe, 0)], 10, [(x.nwe, 1)], 1, [(x.ncs, 1)], 12
        for st in steps:
            if isinstance(st, list):
                for sig, v in st:
                    ctx.set(sig, v)
                continue
            for _ in range(st):
                await ctx.tick()
                got.append((ctx.get(dut.cmd.cmd_arm), ctx.get(dut.cmd.record_start), ctx.get(rs.pre_len), ctx.get(fs.sample_div),
                            ctx.get(rs.scan)))
        return got

    def arm_clock(got):
        k = [i for i, g in enumerate(got) if g[0]]
        return k[0] if len(k) == 1 else None

    # the commit-group rows above wrote 0x16-0x19 (APPLY rows) without an apply: the first ARM carries them
    got = await wr_watch(ctx, A["cmd_arm"], 1); k = arm_clock(got)
    chk(int(k is not None), 1, "apply: one cmd.cmd_arm clock per 0x10 write")
    got = await wr_watch(ctx, A["cmd_arm"], 1)
    pre0, div0 = ctx.get(rs.pre_len), ctx.get(fs.sample_div)
    await wr(ctx, A["pre_len_lo"], 0x1234); await wr(ctx, A["pre_len_hi"], 0x0001)
    await wr(ctx, A["sample_reload_lo"], 0x0009); await wr(ctx, A["sample_reload_hi"], 0x0000)
    await wr(ctx, A["peak"], 1); await wr(ctx, A["scan"], 1)
    chk(ctx.get(rs.pre_len), pre0, "apply: recorder pre_len before the apply = old")
    chk(ctx.get(fs.sample_div), div0, "apply: frontend sample_div before the apply = old")
    chk(ctx.get(fs.peak), 0, "apply: frontend peak before the apply = old")
    chk(ctx.get(rs.scan), 0, "apply: scan (0x13, an APPLY row) before the apply = old")
    got = await wr_watch(ctx, A["cmd_arm"], 1); k = arm_clock(got)
    chk(int(bool(k)), 1, "apply: ARM clock seen")
    if k:
        chk(got[k][2], 0x11234, "apply: pre_len new in the cmd.cmd_arm clock (same edge)")
        chk(got[k][3], 9, "apply: frontend sample_div new in the cmd.cmd_arm clock")
        chk(got[k][4], 1, "apply: scan new in the cmd.cmd_arm clock")
        chk(got[k - 1][2], pre0, "apply: pre_len old the clock before cmd.cmd_arm")
        chk(got[k][1], 1, "record_start: in the cmd.cmd_arm clock (ARM = record start)")
    chk(sum(g[1] for g in got), 1, "record_start: one clock per 0x10 write")
    chk(ctx.get(fs.peak), 1, "apply: frontend peak after the apply")
    chk(ctx.get(rs.peak), 1, "apply: recorder peak after the apply")
    # an APPLY COMMIT group keeps its stage: an ARM between its low and high word applies nothing of it
    await wr(ctx, A["pre_len_lo"], 0x0002)
    await wr(ctx, A["cmd_arm"], 1)
    chk(ctx.get(rs.pre_len), 0x11234, "apply group: low word alone + ARM = no half group applied")
    await wr(ctx, A["pre_len_hi"], 0x0000); await wr(ctx, A["cmd_arm"], 1)
    chk(ctx.get(rs.pre_len), 0x00002, "apply group: high word commits the group, the next ARM applies it")
    # run 0 -> 1 and stop release apply (the scan record start needs no ARM); a run write without an edge does not.
    # cmd.record_start (the recorder's restart, no edge detector there): one clock per record-start write, in the clock
    # the settings are new, one clock before the run / stop row value itself; none for other writes
    async def wr_starts(ctx, a, d):
        """wr() plus 12 idle clocks; per cmd.record_start clock (readout depth, recorder run, recorder stop_req)"""
        seen = []
        steps = [(x.addr, a), (x.d_in, d), (x.ncs, 0)], 5, [(x.nwe, 0)], 10, [(x.nwe, 1)], 1, [(x.ncs, 1)], 12
        for st in steps:
            if isinstance(st, list):
                for sig, v in st:
                    ctx.set(sig, v)
                continue
            for _ in range(st):
                await ctx.tick()
                if ctx.get(dut.cmd.record_start):
                    seen.append((ctx.get(ro.depth), ctx.get(rs.run), ctx.get(rs.stop_req)))
        return seen

    chk(len(await wr_starts(ctx, A["run"], 0)), 0, "record_start: run 0 -> 0 (no edge) none")
    chk(len(await wr_starts(ctx, A["depth"], 0x4000)), 0, "record_start: a settings write none")
    chk(ctx.get(ro.depth), 0, "apply: readout depth before the apply = old")
    seen = await wr_starts(ctx, A["run"], 1)
    chk(seen, [(0x4000, 0, 0)], "record_start: run 0 -> 1 = one clock, depth new, run still 0 (row one clock later)")
    chk(ctx.get(ro.depth), 0x4000, "apply: run 0 -> 1 applies (readout depth)")
    chk(len(await wr_starts(ctx, A["depth"], 0x2000)), 0, "record_start: a settings write none (2)")
    chk(len(await wr_starts(ctx, A["run"], 1)), 0, "record_start: run 1 -> 1 (no edge) none")
    chk(ctx.get(ro.depth), 0x4000, "apply: run 1 -> 1 (no edge) applies nothing")
    chk(len(await wr_starts(ctx, A["stop_req"], 1)), 0, "record_start: stop request 0 -> 1 none")
    chk(ctx.get(ro.depth), 0x4000, "apply: stop request applies nothing")
    seen = await wr_starts(ctx, A["stop_req"], 0)
    chk(seen, [(0x2000, 1, 1)], "record_start: stop release 1 -> 0 = one clock, depth new, stop_req still 1")
    chk(ctx.get(ro.depth), 0x2000, "apply: stop release 1 -> 0 applies")
    chk(len(await wr_starts(ctx, A["stop_req"], 0)), 0, "record_start: stop 0 -> 0 (no edge) none")
    await wr(ctx, A["cmd_arm"], 1)
    chk(ctx.get(rs.pre_len), 0x00002, "apply: an apply without a write keeps the values")
    # generator phase (docs/46 §4 rows 0x84-0x86): 40-bit phase step, 0x86 = bits 39:32 (its bits 15:8 dropped); the high word commits
    gs = dut.gen_settings
    await wr(ctx, A["gen_phase_lo"], 0x1111); await wr(ctx, A["gen_phase_mid"], 0x2222); await wr(ctx, A["gen_phase_hi"], 0x01FF)
    chk(len(gs.gen_phase), 40, "gen_phase field = 40 bit")
    chk(ctx.get(gs.gen_phase), 0xFF22221111, "gen_phase: 0x84/0x85/0x86 -> 40-bit phase step, hi = [7:0]")
    await gated_rows(ctx, dut, present=True)


async def gated_rows(ctx, d, present):
    """caps-gated rows (regmap_v3 ROW_CAPS) on facade d: present -> they work; absent -> read 0, writes ignored. The bus
    helpers wr / rd drive the global x: set to d's bus here"""
    global x
    tag = "test caps" if present else "product caps"
    x_saved, x = x, d.exmc
    try:
        # test-flag rows absent in the product unless the product image has their caps too (shotbuf: product since
        # NEXT-STAGE D2, 8ccfc43c6); gen_mod rows: in the product too
        prod = set(V.IMAGE_CAPS["product"])
        debug_rows = {a: present or c in prod for a, c in V.ROW_CAPS.items() if c in V.TEST_FLAG_CAPS}
        chk(int(all((a in d.present) == e for a, e in debug_rows.items())), 1,
            f"{tag}: every debug ROW_CAPS row present = test flag or product caps")
        shot = present or "shotbuf" in prod                    # the shot rows 0xA0-0xA5 (caps shotbuf)
        ctx.set(d.compose_status.shot_ready, 1)
        await ctx.tick().repeat(2)
        chk(await rd(ctx, A["shot_ready"]), int(shot), f"{tag}: 0xA4 shot_ready (compose ready 1)")
        ctx.set(d.compose_status.shot_ready, 0)
        await wr(ctx, A["shot_enable"], 1)
        await wr(ctx, A["shot_addr_lo"], 0x1234)
        chk(ctx.get(d.compose_settings.shot_enable), int(shot), f"{tag}: 0xA5 shot_enable write")
        chk(ctx.get(d.compose_settings.shot_start) & 0xFFFF, 0x1234 if shot else 0, f"{tag}: 0xA1 shot_addr_lo write")
        # 0xA0 strobe: one cmd.shot_strobe clock when present, none when absent
        hits = 0
        steps = [(x.addr, A["shot_strobe"]), (x.d_in, 1), (x.ncs, 0)], 5, [(x.nwe, 0)], 10, [(x.nwe, 1)], 1, [(x.ncs, 1)], 12
        for st in steps:
            if isinstance(st, list):
                for sig, v in st:
                    ctx.set(sig, v)
                continue
            for _ in range(st):
                await ctx.tick()
                hits += ctx.get(d.cmd.shot_strobe)
        chk(hits, int(shot), f"{tag}: 0xA0 shot_strobe command clocks")
        # 0xA3 read: one FIFO pop when present (word = the compose word), none and word 0 when absent
        ctx.set(d.shot.valid, 1)
        ctx.set(d.shot.data, 0x5A5A)
        await ctx.tick().repeat(2)
        ctx.set(x.addr, A["shot_fifo"]); ctx.set(x.ncs, 0); ctx.set(x.noe, 0)
        await ctx.tick().repeat(15)
        q = ctx.get(x.d_out)
        ctx.set(x.noe, 1); ctx.set(x.ncs, 1)
        pops = 0
        for _ in range(6):
            await ctx.tick()
            pops += ctx.get(d.shot.pop)
        chk(q, 0x5A5A if shot else 0, f"{tag}: 0xA3 shot_fifo read word")
        chk(pops, int(shot), f"{tag}: 0xA3 shot_fifo pops")
        ctx.set(d.shot.valid, 0)
        ctx.set(d.shot.data, 0)
        await wr(ctx, A["shot_enable"], 0)
    finally:
        x = x_saved


dutp = Facade(caps=PRODUCT_CAPS, build=BUILD)


async def tb_product(ctx):
    global x
    for sig in (dutp.exmc.ncs, dutp.exmc.nwe, dutp.exmc.noe):
        ctx.set(sig, 1)
    await ctx.tick().repeat(8)
    x_saved, x = x, dutp.exmc
    try:
        chk(await rd(ctx, A["caps"]), PRODUCT_CAPS, "product caps: 0x05 caps = image_caps(product)")
        chk(await rd(ctx, A["map_rev"]), V.MAP_REV, "product caps: map_rev")
    finally:
        x = x_saved
    await gated_rows(ctx, dutp, present=False)


# ==== ns-timed EXMC bus (EXMC-FACADE D3 / D4, review process/reviews/2026-12-12-exmc-facade-fable.md F1, F4) ==========
# The bus runs on its own time base (ns, ctx.delay), not on the core clock: every access of a row starts so that its
# strobe (NWE / NOE) falls `phase` ns after a core clock edge, phase swept 0..7 ns in 1 ns steps (core clock 8 ns, so
# every phase is covered). The other edges of an access follow its shape (fractions of the 120 MHz HCLK), so they land
# at other phases. After an access the bus is parked: NE0 high, the address on a read-only row (PARK_ADDR, a write
# sample taken too late hits nothing), the data lines inverted (released bus; a sample taken after NE0 rose reads a
# wrong word). Each row's result per (shape, phase) goes to sweep_report(): "SWEEP <path> <shape> pass=n/8 fail=[..]".
NS = 1e-9
CLK_NS = 8                         # core clock (top.py core = 125 MHz)
PHASES = range(8)                  # strobe fall, ns after a core clock edge
PARK_ADDR = A["map_rev"]           # an R row: no write path
# write shapes (ns): (address + NE0 low -> NWE fall, NWE low, NWE rise -> NE0 rise, idle after NE0 rise). Data phase of
# n HCLK = NWE low n - 1 HCLK, then 1 HCLK with NE0 low (GD32F30x user manual Rev 2.9, figures 21-7 and 21-9)
WRITE_SHAPES = {
    # fastest write of the console (console_cmd/dset.rs WRITE_DSET_MIN): address setup 5, data phase 6, idle 1 HCLK
    "dset6": (41.667, 41.667, 8.333, 8.333),
    # write of the firmware (fpga_bus.rs SNWTCFG0_WRITE): address setup 5, data phase 10, idle 1 HCLK
    "stock": (41.667, 75.0, 8.333, 8.333),
}
DATA_LATE_NS = 8                   # write data valid this long after the NWE fall: figure 21-9 starts the data with the data
                                   # phase and gives no delay (HYPOTHESIS: at most 1 HCLK)
# read shapes (ns): (address + NE0 low -> NOE fall, NOE low (d_out sampled at its end, NOE and NE0 rise), idle). The MCU
# holds NOE low 2 HCLK longer than the data phase (figures 21-6 and 21-8); the bench ends the strobe with the data phase
READ_SHAPES = {
    # read of the firmware, extended mode A (fpga_bus.rs SNTCFG0_READ): address setup 3, data phase 12, bus latency 2 HCLK
    "modeA": (25.0, 100.0, 16.667),
    # mode 1, address setup 5, data phase 10 HCLK (the vendor firmware): NOE falls with NE0 and the address
    "mode1": (0.0, 125.0, 16.667),
}
# the limits of the facade (docs/41 section 2), swept over every phase in tb_limits
READ_SHAPE_MIN_GAP = (0.0, 100.0, 16.0)        # NOE high 16 ns between two reads
ADDR_LATE_NS = 7                               # read address valid this long after the NOE fall
BURST_SPACING_NS = 192             # D4: FIFO burst, one read every 192 ns (start to start)
LIVE_LEAD_NS = 48                  # live source: element k pushed 48 ns before read k starts
F1_PUSH_NS = 40                    # F1 case: element pushed 40 ns after NOE fell (valid rises after read_at, before rd_end)

dutt = Facade(caps=CAPS, build=BUILD)       # own instance: the timed sweep starts from power-up
xt = dutt.exmc
sweep = {}                                       # (path, shape) -> {phase: all checks ok}


def chk_at(path, shape, phase, got, exp, what, bucket=None):
    ok = chk(got, exp, f"timed {path} {shape} phase {phase} ns: {what}", bucket)
    row = sweep.setdefault((path, shape), {})
    row[phase] = row.get(phase, True) and ok


def sweep_report():
    for (path, shape), row in sweep.items():
        fail = [p for p, ok in sorted(row.items()) if not ok]
        print(f"SWEEP {path} {shape} pass={len(row) - len(fail)}/{len(row)} fail={fail}")


async def wait_ns(ctx, t):
    if t > 0:
        await ctx.delay(t * NS)


async def align(ctx, phase, lead):
    """wait so that a strobe `lead` ns after now falls `phase` ns after a core clock edge"""
    await ctx.tick()
    await wait_ns(ctx, -(-lead // CLK_NS) * CLK_NS + phase - lead)


async def twr(ctx, shape, a, d):
    """one bus write in `shape` (starts now)"""
    setup, low, high, idle = WRITE_SHAPES[shape]
    ctx.set(xt.addr, a); ctx.set(xt.d_in, d ^ 0xFFFF); ctx.set(xt.ncs, 0)
    await wait_ns(ctx, setup)
    ctx.set(xt.nwe, 0)
    await wait_ns(ctx, DATA_LATE_NS)
    ctx.set(xt.d_in, d)
    await wait_ns(ctx, low - DATA_LATE_NS)
    ctx.set(xt.nwe, 1)
    await wait_ns(ctx, high)
    ctx.set(xt.ncs, 1); ctx.set(xt.addr, PARK_ADDR); ctx.set(xt.d_in, d ^ 0xFFFF)
    await wait_ns(ctx, idle)


async def twr_at(ctx, shape, phase, a, d):
    await align(ctx, phase, WRITE_SHAPES[shape][0])
    await twr(ctx, shape, a, d)


async def trd(ctx, shape, a, mid=None):
    """one bus read in `shape` (a name or its times; starts now); returns d_out at the NOE rise (None if d_oe is off
    there); mid = (ns after the NOE fall, callable) runs inside the strobe"""
    setup, low, idle = READ_SHAPES.get(shape, shape)
    ctx.set(xt.addr, a); ctx.set(xt.ncs, 0)
    await wait_ns(ctx, setup)
    ctx.set(xt.noe, 0)
    if mid:
        await wait_ns(ctx, mid[0]); mid[1](); await wait_ns(ctx, low - mid[0])
    else:
        await wait_ns(ctx, low)
    q = ctx.get(xt.d_out) if ctx.get(xt.d_oe) else None
    ctx.set(xt.noe, 1); ctx.set(xt.ncs, 1); ctx.set(xt.addr, PARK_ADDR)
    await wait_ns(ctx, idle)
    return q


async def trd_at(ctx, shape, phase, a, mid=None):
    await align(ctx, phase, READ_SHAPES[shape][0])
    return await trd(ctx, shape, a, mid)


class FifoModel:
    """one readout FIFO port as the facade sees it, with a live source (push() from the bus timeline):
    popped = pop & valid (readout.py:249); data = the BRAM word at the head, read address ra_next (readout.py:269), so
    the next element is on `data` on the pop edge itself; valid = nonempty_d & nonzero & ~fresh (readout.py:271): an
    element written on edge E is valid from edge E + 1 (fresh / nonempty_d one clock, readout.py:279, :288), the pop of
    the last element drops valid on the pop edge (nonzero = count != 1, readout.py:290). A push is written on the next
    edge (wp_.en, readout.py:269). The empty head shows the BRAM's old word, here 0 (readout.py:262 init=[], power-up)."""
    def __init__(self, port):
        self.port = port
        self.reset()

    def reset(self):
        self.mem, self.head, self.written, self.visible, self.pops = [], 0, 0, 0, 0

    def push(self, word):
        self.mem.append(word)

    def pending(self):
        return len(self.mem) - self.head

    async def run(self, ctx):
        async for _clk, _rst, pop, valid in ctx.tick().sample(self.port.pop, self.port.valid):
            if pop and valid:
                self.head += 1
                self.pops += 1
            self.visible, self.written = self.written, len(self.mem)
            ctx.set(self.port.valid, int(self.head < self.visible))
            ctx.set(self.port.data, self.mem[self.head] if self.head < self.written else 0)


fifo_ch1_model = FifoModel(dutt.fifo_ch1)
mon = {"cmd": {}, "words": [], "clocks": []}     # per clock: command strobes seen, write-stream words seen, their clocks


async def monitor(ctx):
    fields = list(V.COMMANDS.values())
    sigs = [getattr(dutt.cmd, f) for f in fields] + [dutt.wstream.valid, dutt.wstream.addr, dutt.wstream.data]
    clock = 0
    async for _clk, _rst, *v in ctx.tick().sample(*sigs):
        clock += 1
        for f, val in zip(fields, v):
            if val:
                mon["cmd"][f] = mon["cmd"].get(f, 0) + 1
        if v[-3]:
            mon["words"].append((v[-2], v[-1]))
            mon["clocks"].append(clock)


def single_row_field(row):
    """the settings field that is exactly register `row` (a direct W row: no COMMIT group, no APPLY)"""
    assert row not in V.APPLY and not any(row in g for g in V.COMMIT)
    for b in dutt.settings_blocks:
        for f, sl in V.native_sources(b).items():
            if [s[0] for s in sl] == [row]:
                return getattr(getattr(dutt, b + "_settings"), f)
    raise AssertionError(f"no single-row field on 0x{row:02x}")


async def settle(ctx):
    await ctx.tick().repeat(6)       # > wr (before D8: 2-3 clocks after NWE rise) + register / cmd / stream clock


async def tb_timed(ctx):
    for s in (xt.ncs, xt.nwe, xt.noe):
        ctx.set(s, 1)
    await ctx.tick().repeat(8)
    events_row = A["events"]
    under = EV["fifo_underrun"]
    # ---- D3 writes: one row per write path, every phase, both write shapes -----------------------------------------
    gen_gain = single_row_field(A["gen_gain"])
    gen_phase, depth = dutt.gen_settings.gen_phase, dutt.readout_settings.depth
    commit_group = (A["gen_phase_lo"], A["gen_phase_mid"], A["gen_phase_hi"])
    assert commit_group in V.COMMIT and not set(commit_group) & set(V.APPLY)
    assert A["depth"] in V.APPLY and V.APPLY_EVENTS[A["run"]] == "rise"
    snap, stream_row = A["cmd_stats_snap"], A["span_data"]
    assert V.COMMANDS[snap] == "cmd_stats_snap" and stream_row in V.WSTREAM
    for si, shape in enumerate(WRITE_SHAPES):
        for ph in PHASES:
            v = (0x1000 * (ph + 1) + 0x0101 * (si + 3)) & 0xFFFF   # per shape and phase its own word
            # direct register (gen_gain 0x88): the field = the written word
            await twr_at(ctx, shape, ph, A["gen_gain"], v); await settle(ctx)
            chk_at("direct", shape, ph, ctx.get(gen_gain), v & ((1 << len(gen_gain)) - 1), "gen_gain = written word")
            # COMMIT group (gen_phase 0x84-0x86): nothing until the high word, then all three words in one clock
            before = ctx.get(gen_phase)
            await twr_at(ctx, shape, ph, commit_group[0], v); await twr_at(ctx, shape, ph, commit_group[1], v ^ 0x5555)
            await settle(ctx)
            chk_at("COMMIT", shape, ph, ctx.get(gen_phase), before, "gen_phase unchanged before the high word")
            await twr_at(ctx, shape, ph, commit_group[2], ph + si + 1); await settle(ctx)
            chk_at("COMMIT", shape, ph, ctx.get(gen_phase), ((ph + si + 1) << 32) | ((v ^ 0x5555) << 16) | v,
                   "gen_phase = the group at its high word")
            # APPLY row (depth 0x1A): pending until the apply event run 0 -> 1 (0x12)
            await twr_at(ctx, shape, ph, A["run"], 0)
            before = ctx.get(depth)
            await twr_at(ctx, shape, ph, A["depth"], v); await settle(ctx)
            chk_at("APPLY", shape, ph, ctx.get(depth), before, "depth old before the apply")
            await twr_at(ctx, shape, ph, A["run"], 1); await settle(ctx)
            chk_at("APPLY", shape, ph, ctx.get(depth), v, "depth new after run 0 -> 1")
            # S row (cmd_stats_snap 0xEF): one clock of its command, no other command, no stream word
            mon["cmd"].clear(); mon["words"].clear()
            await twr_at(ctx, shape, ph, snap, v); await settle(ctx)
            chk_at("S", shape, ph, mon["cmd"].get("cmd_stats_snap", 0), 1, "one cmd.cmd_stats_snap clock")
            chk_at("S", shape, ph, sum(n for f, n in mon["cmd"].items() if f != "cmd_stats_snap"), 0, "no other command")
            chk_at("S", shape, ph, len(mon["words"]), 0, "no write-stream word")
            # T/P row (span_data 0x69): one word, then 4 words back to back (first at the phase: a DMA burst)
            mon["cmd"].clear(); mon["words"].clear()
            await twr_at(ctx, shape, ph, stream_row, v); await settle(ctx)
            chk_at("T/P", shape, ph, mon["words"], [(stream_row, v)], "one stream word")
            mon["words"].clear()
            burst = [(v + 17 * k) & 0xFFFF for k in range(4)]
            await align(ctx, ph, WRITE_SHAPES[shape][0])
            for w in burst:
                await twr(ctx, shape, stream_row, w)
            await settle(ctx)
            chk_at("T/P", shape, ph, mon["words"], [(stream_row, w) for w in burst], "4 back-to-back stream words")
            chk_at("T/P", shape, ph, sum(mon["cmd"].values()), 0, "no command")
    # ---- D3 reads: status, every phase, both read shapes -----------------------------------------------------------
    src = status_sources(dutt)
    await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
    for ri, shape in enumerate(READ_SHAPES):
        for ph in PHASES:
            pattern, word = ph * 7 + ri * 3 + 1, 0
            for i, (name, pos) in enumerate(V.STATUS.items()):
                lsb, width = pos if isinstance(pos, tuple) else (pos, 1)
                val = (pattern >> i) & ((1 << width) - 1)
                ctx.set(src[name], val)
                word |= val << lsb
            await ctx.tick().repeat(2)
            chk_at("status", shape, ph, await trd_at(ctx, shape, ph, A["status"]), word, "status word")
            chk_at("status", shape, ph, await trd_at(ctx, shape, ph, A["build"]), BUILD, "build word after status")
    for sig in src.values():
        ctx.set(sig, 0)
    await ctx.tick().repeat(2)
    await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)     # take_ready edges above set events[1]
    # ---- D4 FIFO reads (fifo_a 0x5E -> fifo_ch1, FifoModel): 8-word bursts at 192 ns spacing ------------------------
    fm, fifo_a = fifo_ch1_model, A["fifo_a"]
    for ri, shape in enumerate(READ_SHAPES):
        setup, low, idle = READ_SHAPES[shape]
        for ph in PHASES:
            for live in (False, True):
                path = "FIFO burst live" if live else "FIFO burst prefilled"
                elems = [(0x100 * (ph + 1) + 0x10 * (ri * 2 + live) + k) & 0xFFFF for k in range(8)]
                fm.reset()
                if not live:
                    for e in elems:
                        fm.push(e)
                await ctx.tick().repeat(4)
                got = []
                await align(ctx, ph, setup + (LIVE_LEAD_NS if live else 0))
                for k, e in enumerate(elems):
                    if live:                          # the source keeps 48 ns ahead of the reader
                        fm.push(e)
                        await wait_ns(ctx, LIVE_LEAD_NS)
                    got.append(await trd(ctx, shape, fifo_a))
                    gap = BURST_SPACING_NS - (setup + low + idle) - (LIVE_LEAD_NS if live else 0)
                    if k < len(elems) - 1:
                        await wait_ns(ctx, gap)
                await settle(ctx)
                chk_at(path, shape, ph, got, elems, "read k = element k")
                chk_at(path, shape, ph, fm.pops, 8, "8 pops")
                chk_at(path, shape, ph, ctx.get(dutt.fifo_ch1.valid), 0, "FIFO empty after the burst")
                chk_at(path, shape, ph, (await trd_at(ctx, "modeA", 0, events_row)) & under, 0, "no underrun event")
    # ---- D4 F1 case: FIFO empty at read_at, valid rises before rd_end -----------------------------------------------
    # Expected (review F1 fix, D6): the read is an underrun (events[3] set) and the element stays for the next read.
    # The pre-D6 RTL judged valid at rd_end (facade.py underrun / pop): the element was popped unread, no event (verify.sh
    # damage F); D6 judges valid_q (taken with the data). The checks count in res_f1 (RESULT f1), apart from RESULT v3.
    for ri, shape in enumerate(READ_SHAPES):
        for ph in PHASES:
            e = (0xF100 + 0x10 * ri + ph) & 0xFFFF
            fm.reset()
            await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
            await ctx.tick().repeat(4)
            await trd_at(ctx, shape, ph, fifo_a, mid=(F1_PUSH_NS, lambda e=e: fm.push(e)))
            await settle(ctx)
            ev = await trd_at(ctx, "modeA", 0, events_row)
            chk_at("F1 (after D6)", shape, ph, ev & under, under, "valid rose inside the read: events[3] set", res_f1)
            chk_at("F1 (after D6)", shape, ph, await trd_at(ctx, shape, ph, fifo_a), e,
                   "the element is kept for the next read", res_f1)
            await settle(ctx)
    # ---- D6 window sweep: one element pushed at every offset 0..40 ns (2 ns steps) after the NOE fall ---------------
    # Covers the clock where the facade takes the data (data_q on the rd_start edge) and the clocks around it: each
    # read must either return the element and pop it (no underrun) or count as an underrun and keep the element for the
    # next read; a stale word with a pop (silent slip) or an element lost fails. Both outcomes must occur per shape (else
    # the offsets missed the window). Counted in res_f1 (fails on the D6-reverted damage F).
    for ri, shape in enumerate(READ_SHAPES):
        seen = {"returned": 0, "underrun": 0}
        for ph in PHASES:
            for push_ns in range(0, 41, 2):
                e = (0xE000 + 0x400 * ri + 0x40 * ph + push_ns) & 0xFFFF
                fm.reset()
                await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
                await ctx.tick().repeat(4)
                r1 = await trd_at(ctx, shape, ph, fifo_a, mid=(push_ns, lambda e=e: fm.push(e)))
                await settle(ctx)
                pops1 = fm.pops
                ev = (await trd_at(ctx, "modeA", 0, events_row)) & under
                if ev:
                    seen["underrun"] += 1
                    r2 = await trd_at(ctx, shape, ph, fifo_a)
                    await settle(ctx)
                    got = (ev, pops1, r2, fm.pops)
                    exp = (under, 0, e, 1)
                else:
                    seen["returned"] += 1
                    got, exp = (ev, pops1, r1), (0, 1, e)
                chk_at("F1 window", shape, ph, got, exp,
                       f"element pushed {push_ns} ns after NOE fell: returned+popped or underrun+kept", res_f1)
        chk(int(seen["returned"] > 0 and seen["underrun"] > 0), 1,
            f"F1 window {shape}: both outcomes seen {seen}", res_f1)
    await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
    await tb_limits(ctx)


async def strobe_samples(ctx, strobe, levels, at=()):
    """drives `strobe` with one level per core clock, changed in the middle between two clock edges; at = {index: callable}
    runs with that level"""
    await align(ctx, CLK_NS // 2, 0)
    for i, level in enumerate(levels):
        ctx.set(strobe, level)
        if i in at:
            at[i]()
        await wait_ns(ctx, CLK_NS)


async def tb_limits(ctx):
    """the limits stated in docs/41 section 2"""
    fm, fifo_a, stream_row = fifo_ch1_model, A["fifo_a"], A["span_data"]
    # distance of the write events of back-to-back writes
    for shape in WRITE_SHAPES:
        for ph in PHASES:
            await settle(ctx)
            mon["clocks"].clear()
            await align(ctx, ph, WRITE_SHAPES[shape][0])
            for k in range(8):
                await twr(ctx, shape, stream_row, k)
            await settle(ctx)
            at = mon["clocks"]
            gap = min(b - a for a, b in zip(at, at[1:])) if len(at) == 8 else 0
            least = 15 if shape == "stock" else WRITE_GAP_MIN
            chk_at("write gap", shape, ph, gap >= least and gap >= WRITE_GAP_MIN, True, f"{gap} clocks between two writes, at least {least}")
    # smallest NOE-high gap: FIFO reads and reads of two other rows back to back
    for ph in PHASES:
        elems = [0xA000 + 0x10 * ph + k for k in range(4)]
        fm.reset()
        for e in elems:
            fm.push(e)
        await ctx.tick().repeat(4)
        await align(ctx, ph, 0)
        got = [await trd(ctx, READ_SHAPE_MIN_GAP, fifo_a) for _ in elems]
        got += [await trd(ctx, READ_SHAPE_MIN_GAP, A[row]) for row in ("build", "caps")]
        await settle(ctx)
        chk_at("read gap", "16 ns", ph, (got, fm.pops), (elems + [BUILD, CAPS], 4), "each read its own word, 4 pops")
    # late address: NOE falls first, the address follows (before it: the other row of the pair)
    for ph in PHASES:
        for row, before, exp, pops in (("fifo_a", "build", 0xB000 + ph, 1), ("build", "fifo_a", BUILD, 0)):
            fm.reset(); fm.push(0xB000 + ph)
            await ctx.tick().repeat(4)
            ctx.set(xt.addr, A[before])
            await align(ctx, ph, 0)
            q = await trd(ctx, "mode1", A[before], mid=(ADDR_LATE_NS, lambda row=row: ctx.set(xt.addr, A[row])))
            await settle(ctx)
            chk_at("late address", "mode1", ph, (q, fm.pops), (exp, pops), f"{row} read, {before} until {ADDR_LATE_NS} ns after NOE fell")
    # one wrong sample of the address around the NOE fall: never a pop
    for p in range(10):
        fm.reset(); fm.push(0xC000 + p)
        ctx.set(xt.ncs, 0); ctx.set(xt.addr, A["build"])
        await ctx.tick().repeat(4)
        await strobe_samples(ctx, xt.noe, [1] * 4 + [0] * 13 + [1] * 6, {
            p: lambda: ctx.set(xt.addr, fifo_a), p + 1: lambda: ctx.set(xt.addr, A["build"])})
        chk(fm.pops, 0, f"stray address sample {p - 4} clocks from the NOE fall: no pop")
    # one stray sample on a strobe at every place before, in and after it: one read / one write
    got = []
    for p in range(25):
        fm.reset(); fm.push(0xD000 + p); fm.push(0xD100 + p)
        ctx.set(xt.ncs, 0); ctx.set(xt.addr, fifo_a)
        await ctx.tick().repeat(4)
        levels = [1] * 6 + [0] * 13 + [1] * 6
        levels[p] ^= 1
        got.clear()
        await strobe_samples(ctx, xt.noe, levels, {18: lambda: got.append(ctx.get(xt.d_out))})     # the data phase ends
        chk((got[0], fm.pops), (0xD000 + p, 1), f"stray sample on NOE {p - 6} clocks from its fall: one read")
    for p in range(23):
        mon["words"].clear()
        ctx.set(xt.ncs, 0); ctx.set(xt.addr, stream_row); ctx.set(xt.d_in, 0xE000 + p)
        await ctx.tick().repeat(4)
        levels = [1] * 6 + [0] * 9 + [1] * 8
        levels[p] ^= 1
        await strobe_samples(ctx, xt.nwe, levels, {16: lambda: (ctx.set(xt.addr, PARK_ADDR), ctx.set(xt.d_in, 0))})
        await settle(ctx)
        chk(mon["words"], [(stream_row, 0xE000 + p)], f"stray sample on NWE {p - 6} clocks from its fall: one write")
    ctx.set(xt.ncs, 1)


# ---- commit-check rows (review 2026-12-13 S4-4 timing path D2): the COMMIT membership flags w_low / w_high (loaded
# with waddr, facade D1) against the waddr compares they replace, every ordered group pair, each group's commit clock,
# a per-clock event trace around an error write. Own facade (fresh power-up state), handles = Facade.commit_probe.
# COMMIT_EXP / EVENT_TRACE_EXP = the clocks measured on the facade before D1 (per-word waddr compares, facade.py at
# b359c4ef6~1 plus the same commit_probe handles), local amaranth 0.5.10 run 2026-12-13.
dutc = Facade(caps=CAPS, build=BUILD)
xc = dutc.exmc
flag_chk = {"clocks": 0, "bad": 0}


async def flag_checker(ctx):
    """every clock: each w_low[g] / w_high[g] = the waddr compare it replaces (same source, same enable)"""
    p = dutc.commit_probe
    lows, highs = [p["w_low"][g] for g in V.COMMIT], [p["w_high"][g] for g in V.COMMIT]
    n = len(V.COMMIT)
    async for _clk, _rst, wa, *fl in ctx.tick().sample(p["waddr"], *lows, *highs):
        flag_chk["clocks"] += 1
        for gi, g in enumerate(V.COMMIT):
            if fl[gi] != int(wa in g[:-1]) or fl[n + gi] != int(wa == g[-1]):
                if flag_chk["bad"] < 5:
                    print(f"BAD flag clock {flag_chk['clocks']}: waddr 0x{wa:02x} group {g}")
                flag_chk["bad"] += 1


def settings_now(ctx):
    from amaranth.hdl import Value
    return tuple(ctx.get(Value.cast(getattr(dutc, b + "_settings"))) for b in dutc.settings_blocks)


async def cwr(ctx, a, d, trace=None, tail=12):
    """wr() on dutc; with trace (a list): per clock from the NWE fall (t = 0 = first clock with NWE low) the tuple
    (t, wr, commit_error, event_set bit, events bit, pending per group, settings snapshot); tail = idle clocks"""
    p, bit = dutc.commit_probe, V.EVENTS["commit_error"]
    t = [0]

    async def tick(n):
        for _ in range(n):
            await ctx.tick()
            if trace is not None:
                trace.append((t[0], ctx.get(p["wr"]), ctx.get(p["commit_error"]), (ctx.get(p["event_set"]) >> bit) & 1,
                              (ctx.get(p["events"]) >> bit) & 1, tuple(ctx.get(p["pending"][g]) for g in V.COMMIT),
                              settings_now(ctx)))
            t[0] += 1
    ctx.set(xc.addr, a); ctx.set(xc.d_in, d); ctx.set(xc.ncs, 0)
    await ctx.tick().repeat(5)
    ctx.set(xc.nwe, 0)
    await tick(10)
    ctx.set(xc.nwe, 1)
    await tick(1)
    ctx.set(xc.ncs, 1)
    await tick(tail)


async def crd(ctx, a):
    ctx.set(xc.addr, a); ctx.set(xc.ncs, 0); ctx.set(xc.noe, 0)
    await ctx.tick().repeat(15)
    q = ctx.get(xc.d_out)
    ctx.set(xc.noe, 1); ctx.set(xc.ncs, 1)
    await ctx.tick().repeat(4)
    return q


def first(trace, col, val=1):
    return next((r[0] for r in trace if r[col] == val), None)


# {high word: (pending clear clock, settings change clock or None = APPLY group)}, clocks from the NWE fall
COMMIT_EXP = {0x17: (5, None), 0x19: (5, None), 0x21: (5, None), 0x3A: (5, 6), 0x3C: (5, 6), 0x86: (5, 6)}
# (wr clocks, commit_error clocks, event_set clocks, events clocks) of the error write, clocks from its NWE fall
EVENT_TRACE_EXP = ((4,), (4,), (5,), tuple(range(6, 23)))


async def tb_commit(ctx):
    for s in (xc.ncs, xc.nwe, xc.noe):
        ctx.set(s, 1)
    await ctx.tick().repeat(8)
    ev_a, ce = A["events"], EV["commit_error"]
    await cwr(ctx, ev_a, 0xFFFF)
    # every ordered pair: low word of g, then each word of h = commit error; clean up both groups (high words)
    for g in V.COMMIT:
        for h in V.COMMIT:
            if h == g:
                continue
            for a in h:
                await cwr(ctx, g[0], 0x1111); await cwr(ctx, a, 0x2222)
                chk(await crd(ctx, ev_a) & ce, ce, f"commit pair: low 0x{g[0]:02x} then 0x{a:02x} = error")
                await cwr(ctx, g[-1], 0); await cwr(ctx, h[-1], 0); await cwr(ctx, ev_a, 0xFFFF)
                chk(await crd(ctx, ev_a) & ce, 0, f"commit pair 0x{g[0]:02x}/0x{a:02x}: cleared after both highs")
        # every low word of g, a non-group write in between, then the high word = no error; the high word alone = none
        for la in g[:-1]:
            await cwr(ctx, la, 0x3333); await cwr(ctx, A["run"], 0); await cwr(ctx, g[-1], 0)
            chk(await crd(ctx, ev_a) & ce, 0, f"commit 0x{la:02x}: non-group write between low and high = no error")
        await cwr(ctx, g[-1], 0)
        chk(await crd(ctx, ev_a) & ce, 0, f"commit 0x{g[-1]:02x}: high word alone = no error")
    # each group's high word: pending clears and (direct groups) the settings change in the same clock as before D1
    got = {}
    for i, g in enumerate(V.COMMIT):
        for j, la in enumerate(g[:-1]):
            await cwr(ctx, la, 0x0101 * (i + 2) + j)
        tr = []
        await cwr(ctx, g[-1], i + 1, trace=tr)
        gi = V.COMMIT.index(g)
        clr = next((r[0] for r in tr if r[5][gi] == 0), None)
        s0 = tr[0][6]
        chg = next((r[0] for r in tr if r[6] != s0), None)
        apply_grp = bool(set(g) & set(V.APPLY))
        got[g[-1]] = (clr, None if apply_grp else chg)
        if apply_grp:
            chk(chg, None, f"commit 0x{g[-1]:02x} (APPLY group): no settings change at the high word")
            await cwr(ctx, A["cmd_arm"], 1)
    print("COMMIT clocks", {"0x%02x" % k: v for k, v in got.items()})
    for k, v in got.items():
        chk(int(v[0] is not None), 1, f"commit 0x{k:02x}: pending clears at the high word")
        if COMMIT_EXP is not None:
            chk(v, COMMIT_EXP.get(k), f"commit 0x{k:02x}: (pending clear, settings change) clock as before D1")
    chk(sorted(got), sorted(g[-1] for g in V.COMMIT), "commit clocks: every COMMIT group measured")
    # per-clock trace of commit_error / event_set / events around an error write (first group low, last group word)
    await cwr(ctx, ev_a, 0xFFFF)
    g, h = V.COMMIT[0], V.COMMIT[-1]
    await cwr(ctx, g[0], 0x4444)
    tr = []
    await cwr(ctx, h[0], 0x5555, trace=tr)
    seq = tuple(tuple(r[0] for r in tr if r[c]) for c in (1, 2, 3, 4))
    print("EVENT trace", seq)
    if EVENT_TRACE_EXP is not None:
        chk(seq, EVENT_TRACE_EXP, "commit error write: per-clock (wr, commit_error, event_set, events) as before D1")
    chk(int(len(seq[2]) == 1 and seq[3][:1] == (seq[2][0] + 1,) and seq[1] == seq[0]), 1,
        "commit error write: error in the wr clock, event_set one clock later, events sticky the clock after")
    await cwr(ctx, g[-1], 0); await cwr(ctx, h[-1], 0); await cwr(ctx, ev_a, 0xFFFF)
    chk(int(flag_chk["clocks"] > 1000), 1, f"flag checker ran ({flag_chk['clocks']} clocks)")
    chk(flag_chk["bad"], 0, "membership flags = waddr compares in every clock")


simc = Simulator(dutc)
simc.add_clock(8e-9)
simc.add_process(flag_checker)
simc.add_testbench(tb_commit)
simc.run()
if os.environ.get("TB_V3_ONLY") == "commit":       # local / debug: the commit rows alone
    print(f"RESULT v3 ok={res['ok']} bad={res['bad']}")
    sys.exit(0)

sim = Simulator(dut)
sim.add_clock(8e-9)
sim.add_testbench(tb)
sim.run()
simp = Simulator(dutp)
simp.add_clock(8e-9)
simp.add_testbench(tb_product)
simp.run()
simt = Simulator(dutt)
simt.add_clock(CLK_NS * NS)
simt.add_process(fifo_ch1_model.run)
simt.add_process(monitor)
simt.add_testbench(tb_timed)
simt.run()
sweep_report()
print(f"RESULT f1 ok={res_f1['ok']} bad={res_f1['bad']} (F1 case + D6 window sweep, valid_q)")
print(f"RESULT v3 ok={res['ok']} bad={res['bad']}")
