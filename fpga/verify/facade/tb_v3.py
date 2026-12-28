# Facade bench, bus timing (amaranth venv; run by fpga/verify/facade/verify.sh): Facade() under
# amaranth.sim, the EXMC bus (the MCU's external memory bus) driven on a nanosecond time base. Every
# row of the register table (settings routing, read and write sweep of all addresses, absent rows,
# power-up values, events against their clear, the data lines, a source moving under NOE low):
# tb_rows.py, run first from here and counted in RESULT v3. What the rows cannot reach is the bus
# timing, judged here: Timed section (tb_timed): the bus in the chip tb's write / mode-A read shapes
# and the stock mode-1 shapes, strobe phase swept 0..7 ns per write path / read kind ("SWEEP"
# lines): a direct settings row and a write-stream row (alone and four back to back), a FIFO burst
# against a model with a live source (prefetch.py HeadFifo, pop & valid), the window sweep of an
# element that becomes valid inside a read (counted apart: "RESULT f1"), and the bus limits of
# docs/41 section 2 (tb_limits): distance of back-to-back writes, smallest gap between two reads,
# late address, one stray sample on NOE, on NWE and on the address.
# Usage: cd fpga && $AMARANTH_PY verify/facade/tb_v3.py DIR   (DIR holds the hds307s package: fpga/ or a
# damaged copy). Last line: RESULT v3 ok=N bad=M
import sys
sys.path.insert(0, sys.argv[1])

from amaranth.sim import Simulator

from hds307s.facade import Facade
from hds307s import regmap_v3 as V
from hds307s.iface import WRITE_GAP_MIN
# every row of the register table (rows.tsv); models the flip-flop cell of keep_reg
import tb_rows

# first: these checks also name the row when a broken table stops the sections below
rows_ok = tb_rows.run()

if not rows_ok:                     # the table is refused: Facade() cannot be built
    print("RESULT f1 ok=0 bad=0 (not run)")
    print(f"RESULT v3 ok={tb_rows.res['ok']} bad={tb_rows.res['bad']}")
    sys.exit(0)

KIND, BUILD = V.IMAGE_KINDS["product"], 0xBEEF
A = V.ADDR
EV = {n: 1 << b for n, b in V.EVENTS.items()}
res = dict(tb_rows.res)           # RESULT v3 counts the table checks and the sections below
res_f1 = {"ok": 0, "bad": 0}      # the F1 window sweep: its own RESULT line (valid_q)


def chk(got, exp, what, bucket=None):
    """count one check in bucket (default res; res_f1 = the F1 checks, judged apart, see tb_timed);
    True = ok"""
    bucket = res if bucket is None else bucket
    if got == exp:
        bucket["ok"] += 1
        return True
    bucket["bad"] += 1
    fmt = (lambda v: f"0x{v:04x}") if isinstance(got, int) and isinstance(exp, int) else repr
    print(f"BAD {what}: got {fmt(got)} exp {fmt(exp)}")
    return False


# ==== ns-timed EXMC bus ===========================================================================
# The bus runs on its own time base (ns, ctx.delay), not on the core clock: every access of a row
# starts so that its strobe (NWE / NOE) falls `phase` ns after a core clock edge, phase swept 0..7
# ns in 1 ns steps (core clock 8 ns, so every phase is covered). The other edges of an access follow
# its shape (fractions of the 120 MHz HCLK), so they land at other phases. After an access the bus
# is parked: NE0 high, the address on a read-only row (PARK_ADDR, a write sample taken too late hits
# nothing), the data lines inverted (released bus; a sample taken after NE0 rose reads a wrong
# word). Each row's result per (shape, phase) goes to sweep_report(): "SWEEP <path> <shape> pass=n/8
# fail=[..]".
NS = 1e-9
CLK_NS = 8                         # core clock (top.py core = 125 MHz)
PHASES = range(8)                  # strobe fall, ns after a core clock edge
PARK_ADDR = A["map_rev"]           # an R row: no write path
# write shapes (ns): (address + NE0 low -> NWE fall, NWE low, NWE rise -> NE0 rise, idle after NE0
# rise). Data phase of n HCLK = NWE low n - 1 HCLK, then 1 HCLK with NE0 low (GD32F30x user manual
# Rev 2.9, figures 21-7 and 21-9)
WRITE_SHAPES = {
    # fastest write that was measured on the unit (docs/41-facade.md): address setup 5, data phase
    # 6, idle 1 HCLK
    "dset6": (41.667, 41.667, 8.333, 8.333),
    # write of the firmware (fpga_bus.rs SNWTCFG0_WRITE): address setup 5, data phase 10, idle 1
    # HCLK
    "stock": (41.667, 75.0, 8.333, 8.333),
}
# write data valid this long after the NWE fall: figure 21-9 starts the data with the data
DATA_LATE_NS = 8
                                   # phase and gives no delay (HYPOTHESIS: at most 1 HCLK)
# read shapes (ns): (address + NE0 low -> NOE fall, NOE low (d_out sampled at its end, NOE and NE0
# rise), idle). The MCU holds NOE low 2 HCLK longer than the data phase (figures 21-6 and 21-8); the
# bench ends the strobe with the data phase
READ_SHAPES = {
    # read of the firmware, extended mode A (fpga_bus.rs SNTCFG0_READ): address setup 3, data phase
    # 12, bus latency 2 HCLK
    "modeA": (25.0, 100.0, 16.667),
    # mode 1, address setup 5, data phase 10 HCLK (the vendor firmware): NOE falls with NE0 and the
    # address
    "mode1": (0.0, 125.0, 16.667),
}
# the limits of the facade (docs/41 section 2), swept over every phase in tb_limits
READ_SHAPE_MIN_GAP = (0.0, 100.0, 16.0)        # NOE high 16 ns between two reads
ADDR_LATE_NS = 7                               # read address valid this long after the NOE fall
BURST_SPACING_NS = 192             # FIFO burst, one read every 192 ns (start to start)
LIVE_LEAD_NS = 48                  # live source: element k pushed 48 ns before read k starts

dutt = Facade(build=BUILD)       # own instance: the timed sweep starts from power-up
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
    """the record FIFO port as the facade sees it (prefetch.py HeadFifo), with a live source (push()
    from the bus timeline): popped = pop & valid (HeadFifo `popped`); data = the RAM word at the
    head, read address next_head, so the next element is on `data` right after the pop edge; valid =
    shown & nonempty & ~fresh & run: an element written on edge E is valid from edge E + 1 (nonempty
    one clock, shown one more, HeadFifo `shown` / `fresh`), the pop of the last element drops valid
    on the pop edge (nonempty <- ~one). A push is written on the next edge (HeadFifo `write`). The
    empty head shows 0 here (the RAM shows its old word in HeadFifo; the facade uses `data` of a
    valid element only, `valid_q`)."""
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


record_fifo_model = FifoModel(dutt.record_fifo)


def seg_time_of(seg_sel):
    """the time the recorder model reports for a ring number (40 bit, three rows)"""
    return ((seg_sel + 1) * 0x0123456789) & (1 << 40) - 1


async def recorder_seg_time(ctx):
    """the recorder as the facade sees it, as far as seg_time goes: the time of ring seg_sel one clock after the setting
    (the answer the facade waits for in SEG_TIME_LOAD; record_capture.py reads it from the segment table)"""
    async for _clk, _rst, seg_sel in ctx.tick().sample(dutt.recorder_settings.seg_sel):
        ctx.set(dutt.recorder_status.seg_time, seg_time_of(seg_sel))


# per clock: command strobes seen, write-stream words seen, their clocks
mon = {"cmd": {}, "words": [], "clocks": []}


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
    """the settings field that is exactly register `row` (a direct W row: one word, no APPLY)"""
    assert row not in V.APPLY
    for b in dutt.settings_blocks:
        for f, rows in V.NATIVE[b]:
            if rows == (row,):
                return getattr(getattr(dutt, b + "_settings"), f)
    raise AssertionError(f"no single-row field on 0x{row:02x}")


async def settle(ctx):
    # > wr (was 2-3 clocks after NWE rise) + register / cmd / stream clock
    await ctx.tick().repeat(6)


async def tb_timed(ctx):
    for s in (xt.ncs, xt.nwe, xt.noe):
        ctx.set(s, 1)
    await ctx.tick().repeat(8)
    events_row = A["events"]
    under = EV["fifo_underrun"]
    # ---- writes: one row per write path, every phase, both write shapes --------------------------
    gen_gain = single_row_field(A["gen_gain"])
    stream_row = A["span_data"]
    assert stream_row in V.WSTREAM
    for si, shape in enumerate(WRITE_SHAPES):
        for ph in PHASES:
            # per shape and phase its own word
            v = (0x1000 * (ph + 1) + 0x0101 * (si + 3)) & 0xFFFF
            # direct register (gen_gain 0x88): the field = the written word
            await twr_at(ctx, shape, ph, A["gen_gain"], v); await settle(ctx)
            chk_at("direct", shape, ph, ctx.get(gen_gain), v & ((1 << len(gen_gain)) - 1), "gen_gain = written word")
            # T/P row (span_data 0x69): one word, then 4 words back to back (first at the phase: a
            # DMA burst)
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
    # ---- seg_time: written seg_sel, then the three time rows: the time of the new ring (held 3
    #      clocks after the write) -------
    for si, shape in enumerate(WRITE_SHAPES):
        for ph in PHASES:
            # 1 .. 15: the new time differs from the one before
            sel = (ph + 8 * si) % 15 + 1
            await twr_at(ctx, shape, ph, A["seg_sel"], sel)
            for row, lsb, width in (("seg_time_lo", 0, 16), ("seg_time_mid", 16, 16), ("seg_time_hi", 32, 8)):
                got = await trd(ctx, "mode1", A[row])
                chk_at("seg_time", shape, ph, got, seg_time_of(sel) >> lsb & (1 << width) - 1, f"{row} after a write of seg_sel")
    await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
    # ---- FIFO reads (record_fifo 0x5E -> record_fifo, FifoModel): 8-word bursts at 192 ns
    #      spacing ------------------------
    fm, fifo_row = record_fifo_model, A["record_fifo"]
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
                    got.append(await trd(ctx, shape, fifo_row))
                    gap = BURST_SPACING_NS - (setup + low + idle) - (LIVE_LEAD_NS if live else 0)
                    if k < len(elems) - 1:
                        await wait_ns(ctx, gap)
                await settle(ctx)
                chk_at(path, shape, ph, got, elems, "read k = element k")
                chk_at(path, shape, ph, fm.pops, 8, "8 pops")
                chk_at(path, shape, ph, ctx.get(dutt.record_fifo.valid), 0, "FIFO empty after the burst")
                chk_at(path, shape, ph, (await trd_at(ctx, "modeA", 0, events_row)) & under, 0, "no underrun event")
    # ---- window sweep: one element pushed at every offset 0..40 ns (2 ns steps) after the NOE
    #      fall ---------------
    # Covers the clock where the facade takes the data (data_q on the rd_start edge) and the clocks
    # around it: each read must either return the element and pop it (no underrun) or count as an
    # underrun and keep the element for the next read; a stale word with a pop (silent slip) or an
    # element lost fails. Both outcomes must occur per shape (else the offsets missed the window).
    # Counted in res_f1 (fails when the facade judges the FIFO valid at the end of the read instead
    # of at the start: damages.tsv [F]).
    for ri, shape in enumerate(READ_SHAPES):
        seen = {"returned": 0, "underrun": 0}
        for ph in PHASES:
            for push_ns in range(0, 41, 2):
                e = (0xE000 + 0x400 * ri + 0x40 * ph + push_ns) & 0xFFFF
                fm.reset()
                await twr_at(ctx, "dset6", 0, events_row, 0xFFFF)
                await ctx.tick().repeat(4)
                r1 = await trd_at(ctx, shape, ph, fifo_row, mid=(push_ns, lambda e=e: fm.push(e)))
                await settle(ctx)
                pops1 = fm.pops
                ev = (await trd_at(ctx, "modeA", 0, events_row)) & under
                if ev:
                    seen["underrun"] += 1
                    r2 = await trd_at(ctx, shape, ph, fifo_row)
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
    fm, fifo_row, stream_row = record_fifo_model, A["record_fifo"], A["span_data"]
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
        got = [await trd(ctx, READ_SHAPE_MIN_GAP, fifo_row) for _ in elems]
        got += [await trd(ctx, READ_SHAPE_MIN_GAP, A[row]) for row in ("build", "image_kind")]
        await settle(ctx)
        chk_at("read gap", "16 ns", ph, (got, fm.pops), (elems + [BUILD, KIND], 4), "each read its own word, 4 pops")
    # late address: NOE falls first, the address follows (before it: the other row of the pair)
    for ph in PHASES:
        for row, before, exp, pops in (("record_fifo", "build", 0xB000 + ph, 1), ("build", "record_fifo", BUILD, 0)):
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
            p: lambda: ctx.set(xt.addr, fifo_row), p + 1: lambda: ctx.set(xt.addr, A["build"])})
        chk(fm.pops, 0, f"stray address sample {p - 4} clocks from the NOE fall: no pop")
    # one stray sample on a strobe at every place before, in and after it: one read / one write
    got = []
    for p in range(25):
        fm.reset(); fm.push(0xD000 + p); fm.push(0xD100 + p)
        ctx.set(xt.ncs, 0); ctx.set(xt.addr, fifo_row)
        await ctx.tick().repeat(4)
        levels = [1] * 6 + [0] * 13 + [1] * 6
        levels[p] ^= 1
        got.clear()
        # the data phase ends
        await strobe_samples(ctx, xt.noe, levels, {18: lambda: got.append(ctx.get(xt.d_out))})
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


simt = Simulator(dutt)
simt.add_clock(CLK_NS * NS)
simt.add_process(record_fifo_model.run)
simt.add_process(monitor)
simt.add_process(recorder_seg_time)
simt.add_testbench(tb_timed)
simt.run()
sweep_report()
print(f"RESULT f1 ok={res_f1['ok']} bad={res_f1['bad']} (F1 window sweep, valid_q)")
print(f"RESULT v3 ok={res['ok']} bad={res['bad']}")
