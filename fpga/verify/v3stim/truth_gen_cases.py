"""Self-test cases of truth_gen.py: GENTABLE / GENBURST / GENMANUAL, GENNOISE."""
import random

from truth_bench import lst, run_dir, write_pkl
from truth_gen import DAC_NS, gen_list, gen_raw, gen_stage


def gen_rows_cases(bench):
    """GEN* rows: synthetic DAC streams of the checked-in lists from the docs/developer/42-gen.md model: plain
    playback = table point (phase >> 30) of the staircase (clean jumps: a segment plays its lower
    point, gen_core.py weight 0 at jump position 7) through gen_stage; burst gate = phase held at 0
    outside [start, start + N x P) (docs/developer/42-gen.md, "Burst gate")"""
    def case(name, blocks, pts_fix=None, n_cut=0, gain_fix=None, text_fix=None, step_fix=None):
        text = lst(name)
        text = text_fix(text) if text_fix else text
        pts, bl = gen_list(text)
        if pts_fix:
            pts = [pts_fix(k, v) for k, v in enumerate(pts)]
        sm = []
        for b, spec in zip(bl, blocks):
            r = b["rows"]
            step = r[0x84] | r[0x85] << 16 | (r[0x86] & 0xFF) << 32
            gain = r[0x88] if gain_fix is None else gain_fix
            step = step_fix(step) if step_fix else step
            per, ncyc = (1 << 40) // step, spec.get("ncyc", r.get(0x8A, 0))
            raw = []
            for i in range(b["n"] - (n_cut if not sm else 0)):
                t = (i + 1) * int(b["gap"]) // DAC_NS
                if spec.get("mid"):
                    raw.append(gen_raw(0x2000))
                    continue
                if t < spec.get("lead", 0) or "starts" not in spec:
                    ph = (spec.get("phase0", 0) + spec.get("dir", 1) * t * step) % (1 << 40)
                else:
                    s0 = [x for x in spec["starts"] if x <= t < x + ncyc * per]
                    ph = (t - s0[0]) * step % (1 << 40) if s0 else 0
                raw.append(gen_raw(gen_stage(pts[ph >> 30], gain, 0)))
            sm.append(dict(gap_ns=b["gap"], raw=raw, first_after_write_ns=b["gap"], after_writes=0))
        dd = bench.new_dir("gen")
        write_pkl(dd, name, text, [], stim={}, samples=sm)
        return run_dir(dd)[0]
    out = []
    tb = [dict(phase0=0x1234567890)]
    r = case("row_gen_table", tb)
    out.append(bench.good(r[-1][0], "table playback", r))
    names = sorted({x for x, _, _ in r})
    bench.table.append(("GEN*", "rows %s" % "/".join(names), True))
    gen_fail = lambda res: any(not o for _, _, o in res)
    dmg = []

    def d(label, res):
        ok = gen_fail(res)
        bench.table.append(("GEN*", "damaged " + label, ok))
        dmg.append(ok)
    d("table: one DAC sample missing", case("row_gen_table", tb, n_cut=1))
    d("table: gain not applied", case("row_gen_table", tb, gain_fix=0xFFFF))
    d("table: played backwards", case("row_gen_table", [dict(phase0=0x1234567890, dir=-1)]))
    d("table: one level 64 codes off", case("row_gen_table", tb, pts_fix=lambda k, v: v + 64 if 384 <= k < 512 else v))
    dmg.append(bench.only("GENTABLE", "table: frequency 2 % high (every dwell within 2 clocks)",
                    case("row_gen_table", tb, step_fix=lambda st: st * 102 // 100)))
    d("table: mid code (never on)", case("row_gen_table", [dict(mid=1)]))
    # row_gen_burst: the block starts 2 us = 250 clocks after the gen_mode write (idle), starts one
    # period (625 clocks) apart
    bb = dict(starts=[375, 1000, 1625, 2250])
    rb = case("row_gen_burst", [bb])
    out.append(bench.good(rb[-1][0], "burst", rb))
    d("burst: N + 1 cycles", case("row_gen_burst", [dict(bb, ncyc=4)]))
    d("burst: no idle (plain playback)", case("row_gen_burst", [dict(phase0=5)]))
    d("burst: period 665", case("row_gen_burst", [dict(bb, starts=[375, 1040, 1705])]))
    d("burst: gate on late", case("row_gen_burst", [dict(bb, lead=70, phase0=0x2345678901)]))
    # row_gen_manual: block 0 idle, one burst after each burst command (start 70 clocks into the
    # block)
    mb = [dict(starts=[]), dict(starts=[70]), dict(starts=[70])]
    rm = case("row_gen_manual", mb)
    out.append(bench.good(rm[-1][0], "manual burst", rm))
    d("manual: automatic repeat", case("row_gen_manual", [mb[0], dict(starts=[70, 695]), mb[2]]))
    d("manual: command ignored", case("row_gen_manual", [mb[0], dict(starts=[]), mb[2]]))
    d("manual: burst untriggered", case("row_gen_manual", [dict(mb[0], starts=[300]), mb[1], mb[2]]))
    d("manual: two commands, one burst", case("row_gen_manual", mb,
                                              text_fix=lambda t: t.replace("W a9 0001\n", "W a9 0001\n" * 2, 1)))
    d("manual: only block 0 (no burst command in the list)", case("row_gen_manual", mb[:1], text_fix=lambda t: t[:t.index("W a9 0001")]))
    return all(out) and all(dmg)


def noise_rows_cases(bench):
    """GENNOISE: the list's staircase (one level per 16 DAC clocks) + noise words from Python's
    generator: 4 random bytes summed, - 510, >> (7 - level) (docs/developer/46-register-map.md row 0x87)"""
    def case(level=6, hold=1, level_fix=None, cut=0, repeat4=False):
        text = lst("row_gen_noise")
        pts, bl = gen_list(text)
        r, rnd = bl[0]["rows"], random.Random(5)
        step = r[0x84] | r[0x85] << 16 | r[0x86] << 32
        raw, noise = [], 0
        for i in range(bl[0]["n"] - cut):
            if i % hold == 0:
                noise = (sum(rnd.randrange(256) for _ in range(4)) - 510) >> (7 - level) if level else 0
            v = pts[(i + 5) * step % (1 << 40) >> 30]
            if repeat4:                                # +a +a -a -a, a = the level's sigma
                noise = (148 << level >> 7) * (1, 1, -1, -1)[i % 4]
            raw.append(gen_raw(gen_stage(level_fix(v) if level_fix else v, r[0x88], 0) + noise))
        dd = bench.new_dir("noise")
        write_pkl(dd, "row_gen_noise", text, [], stim={}, samples=[dict(gap_ns=8.0, raw=raw)])
        return run_dir(dd)[0]
    return all([bench.good("GENNOISE", "level 6", case()), bench.damaged("GENNOISE", "no noise", case(level=0)),
                bench.damaged("GENNOISE", "level 5", case(level=5)), bench.damaged("GENNOISE", "level 7", case(level=7)),
                bench.damaged("GENNOISE", "a word held for 2 clocks", case(hold=2)),
                bench.damaged("GENNOISE", "one level 200 codes off", case(level_fix=lambda v: v + 200 if v == 0x1388 else v)),
                bench.damaged("GENNOISE", "one DAC sample missing", case(cut=1)),
                bench.only("GENNOISE", "noise +a +a -a -a (lag 1 right)", case(repeat4=True))])
