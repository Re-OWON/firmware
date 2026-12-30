"""Self-test cases of truth_centre.py: TRIGPOS / CENTRE, SEGCOUNT / SEGPOS / SEGTIME / SEGREWIN,
LANE / LANESEQ."""
from truth_bench import lst
from truth_centre import LANE_LISTS, SEG_PERIOD, TAKE_READY
from truth_ramp import ramp_take
from truth_rows import fe_code, take_rows, trigger_index
from truth_text import list_regs


def wrapped(n, at):
    """rising lane with one wrap: index `at` = the first sample after the drop (None: no wrap)"""
    return [(100 + k // 50 if at is None or k < at else -120 + (k - at) // 50) for k in range(n)]


def centre_rows_cases(bench):
    """TRIGPOS / CENTRE of the centre_* lists: the wrap sits at the trigger element of take 1
    (window sample = trigger index from row 0x50), take 0 shows it in column 150 of 300"""
    def pk(late=0):
        # take 0 = 300 (max, min) pairs (ratio 10) of a rising ramp with the wrap at pair 150;
        # take 1 = the ramp's own PEAK elements, its wrap 100 clocks into the element at window
        # sample 500 + late
        code = lambda k: 100 + k // 50 if k < 1500 else -120 + (k - 1500) // 50
        z = [x for p in range(300) for x in (code(10 * p + 9), code(10 * p))]
        return [[z] * 2, ramp_take(lst("centre_peak_zip"), 1, (1 << 19) - 100 - (500 + late) // 2 * 500)]

    def case(name, lbt, extra=()):
        specs = {name: (lst(name), lbt, {})}
        for e in extra:
            specs[e] = (lst(e), [[wrapped(300 if e == "x" else 600, 150)] * 2, [wrapped(1000, 500)] * 2], {})
        return bench.lists_case("centre", specs)[0]
    out = [bench.good("CENTRE", "dual pass, wrap at 150 / 500", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2]))]
    out.append(bench.good("TRIGPOS", "dual pass, wrap at the trigger", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(bench.damaged("CENTRE", "dual pass, wrap 3 columns off", case("centre_dual_pass", [[wrapped(300, 153)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(bench.damaged("TRIGPOS", "dual pass, trigger 5 samples late", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, 505)] * 2])))
    out.append(bench.damaged("CENTRE", "dual pass, no wrap in take 0", case("centre_dual_pass", [[wrapped(300, None)] * 2, [wrapped(1000, 500)] * 2])))
    out.append(bench.damaged("TRIGPOS", "dual pass, no wrap in take 1", case("centre_dual_pass", [[wrapped(300, 150)] * 2, [wrapped(1000, None)] * 2])))
    # TRIGPOS tolerance 0: the recorded centre_* lists all read +0
    late1 = [[wrapped(300, 150)] * 2, [wrapped(1000, 501)] * 2]
    out.append(bench.only("TRIGPOS", "dual pass, trigger 1 sample late", case("centre_dual_pass", late1)))
    out.append(bench.only("TRIGPOS", "peak zip, trigger 2 samples late", case("centre_peak_zip", pk(2))))
    k64 = [[[x for x in wrapped(300, 150) for _ in (0, 1)]], [wrapped(1000, 501)]]
    out.append(bench.only("TRIGPOS", "k64 zip (single), trigger 1 late", case("centre_k64_zip", k64)))
    out.append(bench.good("CENTRE", "peak zip, pair 150 / sample 500", case("centre_peak_zip", pk())))
    out.append(bench.good("TRIGPOS", "peak zip, wrap pair at 500", case("centre_peak_zip", pk())))
    out.append(bench.damaged("TRIGPOS", "peak zip, trigger 4 samples late", case("centre_peak_zip", pk(4))))
    # no peak detection: one sample of the interval stored twice; then the order turned round
    z, r = pk()
    out.append(bench.good("ORDER", "peak zip, take 1 = (min, max) of every interval", case("centre_peak_zip", pk())))
    out.append(bench.only("ORDER", "peak zip, both samples of every pair equal", case("centre_peak_zip", [
        z, [[x for a in v[0::2] for x in (a, a)] for v in r]])))
    out.append(bench.damaged("ORDER", "peak zip, take 1 max first", case("centre_peak_zip", [
        z, [[x for a, b in zip(v[0::2], v[1::2]) for x in (b, a)] for v in r]])))
    # hpos: trigger near the window's edges, take 1 starts 993 samples before the trigger / at it
    zref = [[wrapped(600, 300)] * 2, [wrapped(1000, 500)] * 2]
    rise = [(-120 + k // 50) for k in range(1000)]
    mn = lambda w: case("centre_hpos_min", [[wrapped(600, None)] * 2, [wrapped(1000, w)] * 2])
    out.append(bench.good("TRIGPOS", "hpos min, wrap at 993", bench.lists_case("centre", {
        "centre_hpos_min": (lst("centre_hpos_min"), [[wrapped(600, None)] * 2, [wrapped(1000, 993)] * 2], {})})[0]))
    out.append(bench.damaged("TRIGPOS", "hpos min, trigger 3 samples late", mn(996)))
    mx = lambda v: bench.lists_case("centre", {"centre_hpos_max": (lst("centre_hpos_max"), [[wrapped(600, None)] * 2, [v] * 2], {}),
                                          "centre_dual_zip": (lst("centre_dual_zip"), zref, {})})[0]
    out.append(bench.good("TRIGPOS", "hpos max, no wrap, floor = the zip floor", mx(rise)))
    out.append(bench.damaged("TRIGPOS", "hpos max, a wrap inside the take", mx(wrapped(1000, 300))))
    return all(out)


def list_reads(text, value_of):
    """pickle reads for the list's R ops, in list order: value_of(reg, sel, takes so far) with sel =
    the SEG_SEL (W 53) last written; the takes so far = the T / P ops before the read (replay.py:
    after_takes)"""
    out, sel, nt = [], 0, 0
    for ln in text.splitlines():
        p = ln.split()
        if p[:2] == ["W", "53"]:
            sel = int(p[2], 16)
        elif p[:1] in (["T"], ["P"]):
            nt += 1
        elif p[:1] == ["R"]:
            reg = int(p[1], 16)
            out.append(dict(reg=reg, value=value_of(reg, sel, nt), after_write_ns=100, after_takes=nt))
    return out


def seg_rows_cases(bench):
    """SEGCOUNT / SEGPOS / SEGTIME / SEGREWIN (and the fill takes' TRIGPOS / CENTRE) of seg_dual:
    the two fill takes (pass window of 300 / 1000, wrap at the trigger), three hold takes of
    segments 7, 0, 5 (wrap `late` samples after the trigger), SEG_COUNT 8, SEG_TIME of segment k = k
    ramp periods + 1 clock of sampling phase (segment 0 = 0; the trigger lands on the first sample
    after its wrap, within 2 x (reload + 1) = 2 clocks, docs/developer/47-record-contract.md, "Segment
    time"), STATUS take_ready, and the re-window pops = the last hold take from sample 400 on
    (`rw_shift` samples later = a damage)"""
    text = lst("seg_dual")

    def case(count=8, late=0, time_off=0, rw_shift=0):
        # 1 code per 8 samples: a shift shows
        hold = [((i - 500 - late) % 2000 // 8 - 128) for i in range(1000)]
        words = [(a & 0xFF) | (b & 0xFF) << 8 for a, b in zip(hold[400 + rw_shift:], hold[400 + rw_shift:])]
        pops = iter(words)

        def val(reg, sel, nt):
            ts = 0 if sel == 0 else sel * SEG_PERIOD + 1 + (time_off if sel == 5 else 0)
            return {0x1C: count, 0x54: ts & 0xFFFF, 0x55: ts >> 16 & 0xFFFF, 0x56: ts >> 32, 0x0E: TAKE_READY}.get(
                reg) if reg != 0x5E else next(pops)
        lbt = [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2] + [[hold] * 2] * 3
        return bench.lists_case("seg", {"seg_dual": (text, lbt, dict(reads=list_reads(text, val)))})[0]
    out = [bench.good("SEGCOUNT", "8 segments", case()), bench.good("SEGPOS", "wrap at the trigger", case()),
           bench.good("SEGTIME", "periods + 1 clock", case()), bench.good("SEGREWIN", "pops = the hold take from 400", case())]
    out.append(bench.damaged("SEGCOUNT", "SEG_COUNT 7", case(count=7)))
    out.append(bench.damaged("SEGPOS", "hold takes 2 samples late", case(late=2)))
    out.append(bench.only("SEGPOS", "hold takes 1 sample late (tolerance 0)", case(late=1)))
    out.append(bench.damaged("SEGTIME", "segment 5 at 4 periods", case(time_off=-SEG_PERIOD)))
    out.append(bench.damaged("SEGTIME", "103 clocks off a whole period", case(time_off=100)))
    out.append(bench.damaged("SEGREWIN", "pops one sample later (SEGREWIN shift)", case(rw_shift=1)))
    return all(out)


def lane_rows_cases(bench):
    """LANE / LANESEQ of lane_single_s0 / _s1 (SINGLE, one lane of 1000 samples per take, trigger at
    window sample 500): window sample i = merged sample r = i - trigger - bofs + shift, pad code ((r
    + stim_b) // 2) % 256 - 128 on group a (even r) / b (odd r) through fe_code (the list's own
    0x24..0x2D rows); swap = the groups exchanged; blind = lane-blind readout (the s1 window one
    sample early)"""
    both = ("lane_single_s0", "lane_single_s1")

    def case(shift=0, stim_b1=1, swap=(), blind=False):
        specs = {}
        for name, bofs in LANE_LISTS:
            text = lst(name)
            w = list_regs(text)
            near = trigger_index(take_rows(text)[0])
            sb = stim_b1 if bofs else 0
            s = shift - (1 if blind and bofs else 0)

            def code(i):
                r = i - near - bofs + s
                g = "ab"[(r & 1) ^ (name in swap)]
                return fe_code(w, g, (((r + sb) // 2) % 256) - 128)
            v = [code(i) for i in range(1000)]
            specs[name] = (text, [[v]], dict(stim=dict(sh=0, bofs=sb)))
        return bench.lists_case("lane", specs)[0]
    pick = lambda res, row_name: [o for r, _, o in res if r == row_name]
    out = [bench.good("LANE", "edges at the trigger", case()), bench.good("LANESEQ", "every sample on the model", case())]
    out.append(bench.damaged("LANE", "lane-blind s1 window", case(blind=True)))
    out.append(bench.damaged("LANE", "all 8 edges one sample late", case(shift=1)))
    out.append(bench.damaged("LANE", "s1 stimulus not one sample earlier", case(stim_b1=0)))
    out.append(bench.damaged("LANESEQ", "a / b swapped in both lists", case(swap=both)))
    r = case(swap=both[:1])
    out.append(pick(r, "LANE") == [True] and pick(r, "LANESEQ") == [False])
    bench.table.append(("LANESEQ", "damaged swap in s0 alone (LANE passes)", out[-1]))
    out.append(bench.damaged("LANESEQ", "window one sample early", case(shift=-1)))
    return all(out)
