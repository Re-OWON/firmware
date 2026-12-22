"""Self-test of truth.py (local, light; split out of truth.py, CODE-AUDIT F2-11): synthetic ramp pickles incl. a 2x
PEAK scale, a falling-step damage and the centre cases: centred PASS, a wrap 3 columns off, TRIGPOS 5 samples off, a take
with no wrap; a centred PEAK case with the wrap pair (bottom, top) and the same PEAK case 3 samples late; LANE / LANESEQ:
lane-aware PASS, lane-blind, s1 stimulus not one sample earlier, all 8 edges equal but 1 off, a / b swapped in every
element (both lists; s0 only: LANE PASS, LANESEQ FAIL) and window 1 sample early FAIL; the regmap_v3 row-name check of
REG_ROWS (clean, and one renamed row FAIL); the UIFRAME / UISHOT control pair (frame unchanged PASS, one pixel flipped FAIL with that (x,y), NATIVE-COSIM D8). Last line: SELFTEST PASS|FAIL [case results].
Usage: python3 -I fpga/verify/v3stim/truth_selftest.py   (or truth.py --selftest)"""
import os
import pickle
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))   # -I drops the script dir from sys.path
import truth                                                     # noqa: E402
from truth import *                                              # noqa: E402,F401,F403  (the row helpers judged here)


def selftest(tmp):
    """Synthetic pickles: an ideal ramp passes every row; a 2x PEAK scale fails SCALE; a falling step fails MONO;
    a min-first PEAK pair fails ORDER; an untriggered take 1 fails TRIG."""
    import tempfile

    def ramp(step, n, ph, peak=False, gain=1.0, straddle=False):
        out = []
        for k in range(n // 2):
            a = int(gain * ((ph + (2 * k + 1) * step) % 256)) - 128
            b = int(gain * ((ph + 2 * k * step) % 256)) - 128
            out += [a, b]
        if straddle:    # PEAK pairs over a wrap = (top, bottom); the merged a/b lanes are offset, so the wrap pair
            # and the next one straddle (e.g. peak words 119, -120, 119, -120)
            for k in [k for k in range(0, len(out) - 2, 2) if out[k + 2] < out[k]]:
                out[k:k + 4] = [int(gain * 255) - 128, -128] * 2
        return [x & 0xFFFF for x in out]

    def rec(n, per, hold3=False):
        # hold3: the gain < 1 holds one output code over 3 ramp codes (codes 40..42 read as 40), as seen in record_single
        return [(((c - (c in (41, 42)) - (c == 42) if hold3 else c) % 256) - 128) & 0xFFFF
                for c in (int(k / per) for k in range(n))]

    def mk(d, name, lanes_by_take, lst):
        with open(os.path.join(d, name + ".pkl"), "wb") as fh:
            pickle.dump(dict(list=lst, stim=dict(sh=11), takes=[dict(lanes=lt) for lt in lanes_by_take]), fh)

    def wrapped(n, at):
        # rising lane with one wrap: index `at` = the first sample after the drop (None: no wrap)
        return [((100 + k // 50 if at is None or k < at else -120 + (k - at) // 50) & 0xFFFF) for k in range(n)]

    def peak_centre(zip_wrap_pair, wrap_sample):
        # centre_peak_zip: take 0 = 300 ZIP (max, min) pairs (ratio 10) of a rising ramp with the wrap in pair
        # `zip_wrap_pair`; take 1 = 500 raw PEAK (min, max) pairs of 1000 samples with the wrap inside the pair at
        # sample `wrap_sample` (that pair = (bottom, top))
        def code(k, at):
            return 100 + k // 50 if k < at else -120 + (k - at) // 50
        z = []
        for p in range(300):
            lo, hi = 10 * p, 10 * p + 9
            vals = [code(x, 10 * zip_wrap_pair) for x in range(lo, hi + 1)]
            z += [max(vals), min(vals)]
        r = []
        for p in range(500):
            a, b = code(2 * p, wrap_sample + 1), code(2 * p + 1, wrap_sample + 1)
            r += [min(a, b), max(a, b)] if 2 * p != wrap_sample else [-120, 127]
        return [[x & 0xFFFF for x in z]] * 2, [[x & 0xFFFF for x in r]] * 2

    def case(k2=None, roll=None, centre=None, pcentre=None, hpos=None, **over):
        d = tempfile.mkdtemp(dir=tmp)
        if pcentre:   # centre_peak_zip: (take-0 wrap pair of 300, take-1 wrap pair start sample of 1000)
            mk(d, "centre_peak_zip", list(peak_centre(*pcentre)),
               "# trig_sample 1968\n# centre mode zip ratio 10 win_len 600 tb 15\nW 22 0000\nW 23 0001\n")
        if centre:   # centre_dual_pass: (take-0 wrap index of 300 points, take-1 wrap index of 1000 samples)
            mk(d, "centre_dual_pass", [[wrapped(300, centre[0])] * 2, [wrapped(1000, centre[1])] * 2],
               "# trig_sample 1975\n# centre mode pass ratio 1 win_len 300 tb 5\nW 22 0000\n")
        if hpos:   # centre_hpos_min / _max (D9): (name, take-1 lane, take_len per take) next to the centre_dual_zip reference
            mk(d, "centre_dual_zip", [[wrapped(300, 150)] * 2, [wrapped(1000, 500)] * 2],
               "# trig_sample 1975\n# centre mode zip ratio 10 win_len 600 tb 13\nW 22 0000\n")
            nm, v1, tl = hpos
            t, st = (3992, 3000) if nm == "min" else (0, 0)
            lst = ("# trig_sample %d\n# centre mode zip ratio 10 win_len 600 tb 13\n# take1 start %d len 1000\n"
                   "# take_len_min 4000\n# centre target none\nW 22 0000\n" % (t, st))
            with open(os.path.join(d, "centre_hpos_%s.pkl" % nm), "wb") as fh:
                pickle.dump(dict(list=lst, stim=dict(sh=11),
                                 takes=[dict(lanes=[wrapped(600, None)] * 2, take_len=n) for n in tl[:1]]
                                 + [dict(lanes=[v1] * 2, take_len=n) for n in tl[1:]]), fh)
        if roll:   # roll: (take_len per take, data per take, STATUS value after stop)
            with open(os.path.join(d, "roll.pkl"), "wb") as fh:
                pickle.dump(dict(list="", stim=dict(sh=11), reads=[dict(reg=0x0E, value=roll[2], after_write_ns=100,
                                                                         after_takes=2)],
                                 takes=[dict(take_len=n, t_ready_ns=5e4, lanes=[v, v]) for n, v in zip(roll[0], roll[1])]),
                            fh)
        if k2:   # k2_noarm list: old reload 249, take, new reload 499 (no ARM), take, ARM, take
            mk(d, "k2_noarm", k2, "W 20 00f9\nW 21 0000\nW 10 0000\nT 1000\nW 20 01f3\nW 21 0000\nT 1000\nW 10 0000\nT 1000\n")
        base = "W 20 00f9\nW 21 0000\n"
        cfg = dict(boot=[[ramp(0.6, 600, 10)] * 2] * 2,
                   peak=[[ramp(0.6, 600, 10)] * 2] * 2,
                   deep=[[ramp(0.6, 600, 10)] * 2] * 2,
                   record=[[rec(1000, 2048 / 250)] * 2] * 2)
        cfg.update(over)
        for k, v in cfg.items():
            mk(d, k, v, base + ("W 23 0001\n" if k == "peak" else ""))
        ROWS.clear()
        return judge(d)

    out = [case()]
    out.append(not case(peak=[[ramp(1.2, 600, 10)] * 2] * 2))
    out.append(case(peak=[[ramp(0.6, 600, 10, straddle=True)] * 2] * 2))   # a straddling pair keeps SCALE 1
    bad = ramp(0.6, 600, 10)
    bad[300] = (s16(bad[300]) - 5) & 0xFFFF
    out.append(not case(deep=[[bad] * 2] * 2))
    swp = ramp(0.6, 600, 10)
    a, b = s16(swp[100]), s16(swp[101])
    swp[100], swp[101] = (b - 1) & 0xFFFF, a & 0xFFFF   # min-first pair
    out.append(not case(peak=[[swp] * 2] * 2))
    out.append(not case(boot=[[ramp(0.6, 600, 10)] * 2, [ramp(0.6, 600, 90)] * 2]))
    z = dict(peak=[[ramp(23, 600, 10)] * 2] * 2, deep=[[ramp(23, 600, 10)] * 2] * 2)   # zip-like step for SCALE
    out.append(case(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 6)] * 2], **z))   # 4-code phase, wraps in the window
    out.append(not case(boot=[[ramp(23, 600, 10)] * 2, [ramp(23, 600, 70)] * 2], **z))   # 60 codes > one element: fails
    out.append(case(record=[[rec(500, 2048 / 250, hold3=True)] * 2] * 2))     # 3-code run = 3 codes
    out.append(not case(record=[[rec(500, 1.05 * 2048 / 250, hold3=True)] * 2] * 2))   # 5 % slow rate fails
    old, new = [rec(1000, 2048 / 250)] * 2, [rec(1000, 2048 / 500)] * 2
    out.append(case(k2=[old, old, new]))                  # APPLY: old until the ARM, new after it
    out.append(not case(k2=[old, new, new]))              # applied without ARM fails
    out.append(not case(k2=[old, old, old]))              # ARM did not apply fails
    rd = [[1, 2], [3, 4], [5, 6], [5, 6], [7, 8], [9, 9], [1, 1]]
    out.append(case(roll=([20, 40, 45, 45, 3, 18, 33], rd, 0x11)))
    out.append(not case(roll=([20, 40, 45, 60, 3, 18, 33], rd, 0x11)))    # held roll still growing fails
    out.append(not case(roll=([20, 40, 45, 45, 3, 18, 33], rd, 0x10)))    # not STOPPED after stop fails
    out.append(not case(roll=([20, 40, 45, 45, 3, 18, 2], rd, 0x11)))     # SCAN 0 restarted the record fails
    out.append(case(centre=(150, 500)))                   # centred: TRIGPOS + CENTRE pass
    out.append(not case(centre=(153, 500)))               # wrap 3 columns right of the centre fails CENTRE
    out.append(not case(centre=(150, 505)))               # trigger 5 samples late fails TRIGPOS
    out.append(not case(centre=(None, 500)))              # no wrap in the display take fails CENTRE
    out.append(case(pcentre=(150, 500)))                  # PEAK centred: two drops at the wrap pair, ORDER both takes
    out.append(not case(pcentre=(150, 504)))              # PEAK trigger 4 samples late fails TRIGPOS (tol 2)
    rise = lambda n, lo=-120: [(lo + k // 50) & 0xFFFF for k in range(n)]
    out.append(case(hpos=("min", wrapped(1000, 992), (4000, 4000))))      # D9 min: trigger 992 into the take, take_len = depth
    out.append(not case(hpos=("min", wrapped(1000, 995), (4000, 4000))))  # trigger 3 samples late fails TRIGPOS
    out.append(not case(hpos=("min", wrapped(1000, 992), (4000, 3999))))  # take_len below the depth fails TAKELEN
    out.append(case(hpos=("max", rise(1000), (4000, 4096))))              # D9 max: trigger = the first sample, floor = reference
    out.append(not case(hpos=("max", rise(1000, -117), (4000, 4000))))    # first sample 3 codes above the floor fails
    out.append(not case(hpos=("max", wrapped(1000, 300), (4000, 4000))))  # a wrap inside the take (trigger later) fails

    def seg(tag, count=8, late=0, time_off=0, rw_shift=0):
        """synthetic seg_dual (layout of tests.rs v3stim_scenarios seg_*): fill takes 300 / 1000 with the wrap at the
        trigger, hold takes of segments 7, 0, 5 (wrap `late` samples after it), SEG_COUNT `count` (recorder.py
        seg_count), SEG_TIME = k ramp periods + 3 clocks of sampling phase (recorder.py segment table ts, D2: segment
        0 = 0) + `time_off` on segment 5, STATUS take_ready (readout.py status [4]) and the re-window pops = the last
        hold take's words 400.. (`rw_shift` words later = a damage)"""
        def wr(n, at):
            return [((i - at) % 2000 // 8 - 100) & 0xFFFF for i in range(n)]
        sels, t = [7, 0, 5], 1975
        ops = ["W 20 0009", "W 21 0000", "W 1b 0003", "W 53 0007", "T 300", "T 1000", "D 67109", "R 1c"]
        takes = [dict(take_len=4096, lanes=[wr(300, 150)] * 2), dict(take_len=4096, lanes=[wr(1000, 500)] * 2)]
        reads, sel, nt = [], 7, 0
        hold = wr(1000, 500 + late)
        for k in sels:
            ops += ["W 53 %04x" % k, "R 54", "R 55", "R 56", "T 1000"]
        ops += ["W 58 0001", "D 200", "R 0e", "W 51 0001", "W 50 0753", "W 52 0020", "W 5b 0001", "D 200", "R 0e"]
        ops += ["R 5e"] * 32 + ["R 5f"] * 32 + ["W 59 0001"]
        fifo = {0x5E: iter(hold[400 + rw_shift:]), 0x5F: iter(hold[400 + rw_shift:])}
        for o in ops:
            p = o.split()
            if p[0] == "W" and p[1] == "53":
                sel = int(p[2], 16)
            elif p[0] == "T":
                nt += 1
                if nt > 2:                       # takes 0 / 1 = the fill takes above
                    takes.append(dict(take_len=4096, lanes=[hold] * 2))
            elif p[0] == "R":
                r = int(p[1], 16)
                ts = 0 if sel == 0 else sel * SEG_PERIOD + 3 + (time_off if sel == 5 else 0)
                v = {0x1C: count, 0x54: ts & 0xFFFF, 0x55: ts >> 16 & 0xFFFF, 0x56: ts >> 32, 0x0E: TAKE_READY}.get(r)
                v = next(fifo[r]) if v is None else v
                reads.append(dict(reg=r, value=v, after_write_ns=100, after_takes=len(takes)))
        text = "\n".join(["# trig_sample %d" % t, "# centre mode pass ratio 1 win_len 300 tb 5",
                          "# seg segments 8 sels 7 0 5", "# seg rewindow off 400 len 32"] + ops) + "\n"
        d = os.path.join(tmp, "seg_" + tag)
        os.makedirs(d)
        with open(os.path.join(d, "seg_dual.pkl"), "wb") as fh:
            pickle.dump(dict(list=text, stim=dict(sh=11), takes=takes, reads=reads), fh)
        ROWS.clear()
        return judge(d)

    out.append(seg("ok"))
    out.append(not seg("count", count=7))            # SEG_COUNT short of 2^n fails SEGCOUNT
    out.append(not seg("late", late=2))              # hold takes 2 samples late (DUAL tol 1) fail SEGPOS
    out.append(not seg("time", time_off=-SEG_PERIOD))   # segment 5 at 4 periods (< 5: a missed order) fails SEGTIME
    out.append(not seg("phase", time_off=100))       # 103 clocks off a whole period (tol 2 x 10) fails SEGTIME
    out.append(not seg("rewin", rw_shift=1))         # re-window words one later fail SEGREWIN

    def tq(tag, shift=0, gap=7 * 2048):
        # item-5 D8 trig_pulse: the checked-in list (v3/trig_pulse.lst: falling, hi 12, ramp sh 3, reload 0, holdoff
        # 12500, gain_a 0x2C = 0x3C3); takes = cosim_top.v ramp value (rca >> 3)[7:0] - 128 with the wrap 1128 clocks
        # (= samples) before trig_sample 1975 (fe_code: hi 12 is first reached at ADC code 13, (13 + 128) x 8 = 1128;
        # recorded gf s7_v3stim_pc6 trig_pulse.pkl, all 5 takes: wrap 847, trigger 1128 later, take code 12 there);
        # SEG_TIME gaps = 7 periods (tests.rs tq holdoff model: the first period after H = 12500 clocks = 7 x 2048)
        text = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "v3", "trig_pulse.lst")).read()
        wrap = 1975 - 1128 + shift
        lane = [((((k - wrap) // 8) % 256) - 128) & 0xFFFF for k in range(4000)]
        reads = [dict(reg=0x1C, value=4, after_write_ns=100, after_takes=1)]
        for i, sel in enumerate([3, 0, 1, 2]):
            ts = sel * gap
            reads += [dict(reg=r, value=v, after_write_ns=100, after_takes=1 + i)
                      for r, v in ((0x54, ts & 0xFFFF), (0x55, ts >> 16 & 0xFFFF), (0x56, ts >> 32))]
        d = os.path.join(tmp, "tq_" + tag)
        os.makedirs(d)
        with open(os.path.join(d, "trig_pulse.pkl"), "wb") as fh:
            pickle.dump(dict(list=text, stim=dict(sh=3), takes=[dict(lanes=[lane, lane])] * 5, reads=reads), fh)
        ROWS.clear()
        return judge(d)

    out.append(tq("ok"))
    out.append(not tq("pos", shift=-8))              # trigger 8 samples later after the wrap (tol 3) fails TQPOS
    out.append(not tq("adc", shift=8))               # at the ADC-code position (1120, no front-end gain) fails TQPOS
    out.append(not tq("hold", gap=3 * 2048))         # 3-period gaps = holdoff not acting (< 12500) fail TQHOLD
    out.append(not tq("long", gap=8 * 2048))         # 8 periods > H + one period fails TQHOLD

    def none(tag, name, regs_values, takes=0, sh=11, take_lens=None):
        # process-cut D5: the checked-in list with the reads none_rows expects by its docstring (regs_values = the read
        # values in list order); a damage case changes one value
        text = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "v3", name + ".lst")).read()
        regs = [int(ln.split()[1], 16) for ln in text.splitlines() if ln.startswith("R ")]
        assert len(regs) == len(regs_values), (name, regs)
        d = os.path.join(tmp, "none_" + tag)
        os.makedirs(d)
        with open(os.path.join(d, name + ".pkl"), "wb") as fh:
            tk = [dict(lanes=[[0] * 4, [0] * 4], take_len=x) for x in take_lens] if take_lens is not None \
                else [dict(lanes=[[0] * 4, [0] * 4])] * takes
            pickle.dump(dict(list=text, stim=dict(sh=sh), takes=tk,
                             reads=[dict(reg=r, value=v, after_write_ns=100, after_takes=takes)
                                    for r, v in zip(regs, regs_values)]), fh)
        ROWS.clear()
        return judge(d)

    # STATUS 0x0E, events polls 0x0F x 2, pop 0x5E, poll
    se_ok = [0x06, 0x01, 0x01, 0x0000, 0x09]
    out.append(none("se", "row_status_events", se_ok, takes=1))
    out.append(not none("se_doneany", "row_status_events", [0x04] + se_ok[1:], takes=1))       # done_any 0
    out.append(not none("se_under", "row_status_events", se_ok[:4] + [0x01], takes=1))         # pop sets no underrun
    out.append(not none("se_recdone", "row_status_events", [0x06, 0x00] + se_ok[2:], takes=1))  # no record done
    # 0xFF89 / 0xFF8A: computed for a gain that rounds to the nearest code, not recorded yet. With the gain that cut
    # 0xFF09 / 0xFF0A: the low bytes 9, 10 recorded by gf s7_v3stim_d3alane1 (V3099 'trig_mean ch1, ch2 [9, 10]'), high
    # byte 0xFF = the bits total[22:30] the pre-8.8 register read as 0xffff (fpga/build/v3stim/v3/row_trig_mean.log
    # lines 1-2); trigger.py Trigger mean = total[nb-8:nb+8]
    out.append(none("tm", "row_trig_mean", [0xFF89, 0xFF8A, 0x04]))
    out.append(not none("tm_zero", "row_trig_mean", [0, 0, 0x04]))                            # mean stuck at 0
    out.append(not none("tm_8bit", "row_trig_mean", [0xFFFF, 0xFFFF, 0x04]))                  # pre-8.8 register (no fraction)
    out.append(not none("tm_int0", "row_trig_mean", [0x0089, 0x008A, 0x04]))                  # right fraction, integer 0
    out.append(not none("tm_lowbyte", "row_trig_mean", [0x00FF, 0x00FF, 0x04]))               # low byte -1 (old rule), integer 0
    out.append(not none("tm_nogain", "row_trig_mean", [0xFF80, 0xFF80, 0x04]))                # clean ramp, front end ignored
    out.append(not none("tm_swap", "row_trig_mean", [0xFF8A, 0xFF89, 0x04]))                  # ch1 / ch2 gains swapped
    # STATUS before / after the force: 0x0C = trig_wait 3 inside the power-up timeout (trigger.py trig_wait / waiting),
    # 0x0E = + done_any (recorded fpga/build/v3stim/v3/row_cmd_force.log lines 1-2, gf s7_v3stim_pc5, V2740)
    out.append(none("cf", "row_cmd_force", [0x0C, 0x0E], takes=1))
    out.append(not none("cf_none", "row_cmd_force", [0x0C, 0x0C], takes=1))                   # force without effect
    out.append(not none("cf_wait0", "row_cmd_force", [0x00, 0x02], takes=1))                  # trig_wait 0 at power-up
    out.append(not none("cf_notake", "row_cmd_force", [0x0C, 0x0E], takes=0))                 # pending take never READY
    out.append(none("rp", "row_ref_ptr", [0x00, 0x10]))
    out.append(not none("rp_none", "row_ref_ptr", [0x00, 0x00]))                              # overrun of a REF lane not wired
    # 16 periods of 2^19 clocks per 2^23 window; ticks = 15 x 2^19 + 3
    stv = [16, 0, 0, 0x80, 15, 0, 3, 0x78]                                                    # low word first
    out.append(none("st", "row_stats", stv))
    out.append(not none("st_order", "row_stats", [0, 16, 0x80, 0, 0, 15, 0x78, 3]))           # high word first
    out.append(not none("st_zero", "row_stats", [0] * 8))                                     # counter dead
    out.append(not none("st_ticks", "row_stats", stv[:6] + [0x403, 0x78]))                     # ticks off by 1024
    # row_take_short (none_rows TAKESHORT; list pre_len 0x400f, post_len 0x4011, reload 249): cut record = need 16423
    # (recorder.py:93 need) + 1000 waiting elements (< one ramp period 2^19 / 250 = 2098, replay.py RAMP) + 8000
    # written after the trigger: take_len 25423 (recorder.py:301 live.length = count), take_short = post 16408 - 8000
    # = 8408 (recorder.py:463-464 end_idx - last_idx); complete record: take_len 32768 (recorder.py:107 count =
    # capacity, wrapped), take_short 0 (recorder.py:302); the take's own take_len read = R 0x5A (replay.py 'P')
    tks = [25423, 8408, 32768, 0]
    out.append(none("ts", "row_take_short", tks, take_lens=[25423, 32768]))
    out.append(not none("ts_zero", "row_take_short", [25423, 0, 32768, 0], take_lens=[25423, 32768]))     # not cut
    out.append(not none("ts_end", "row_take_short", [25423, 8408 + 4096, 32768, 0], take_lens=[25423, 32768]))  # wrong end
    out.append(not none("ts_full", "row_take_short", [25423, 8408, 32768, 64], take_lens=[25423, 32768]))  # complete cut
    out.append(not none("ts_post", "row_take_short", [25423, 16408, 32768, 0], take_lens=[25423, 32768]))  # nothing after
    out.append(not none("ts_claim", "row_take_short", tks, take_lens=[25000, 32768]))                       # other take
    # process-cut D5 gen (gen_rows): synthetic DAC streams of the checked-in lists from the docs/42 model: plain playback
    # = table point (phase >> 30) of the staircase (clean jumps: a segment plays its lower point, gen_core.py weight 0 at
    # jump position 7) through gen_stage; burst gate = phase held at 0 outside [start, start + N x P) (docs/42 §3)
    def gen_case(tag, name, blocks, pts_fix=None, n_cut=0, gain_fix=None, text_fix=None):
        text = open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "v3", name + ".lst")).read()
        text = text_fix(text) if text_fix else text
        pts, bl = gen_list(text)
        if pts_fix:
            pts = [pts_fix(k, v) for k, v in enumerate(pts)]
        sm = []
        for b, spec in zip(bl, blocks):
            r = b["rows"]
            step = r[0x84] | r[0x85] << 16 | (r[0x86] & 0xFF) << 32
            gain = r[0x88] if gain_fix is None else gain_fix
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
        dd = os.path.join(tmp, "gen_" + tag)
        os.makedirs(dd)
        with open(os.path.join(dd, name + ".pkl"), "wb") as fh:
            pickle.dump(dict(list=text, stim={}, takes=[], reads=[], samples=sm), fh)
        ROWS.clear()
        judge(dd)
        return all(ROWS) and bool(ROWS)

    tb = [dict(phase0=0x1234567890)]
    out.append(gen_case("tab", "row_gen_table", tb))
    out.append(not gen_case("tab_cut", "row_gen_table", tb, n_cut=1))                       # one DAC sample missing (S op)
    out.append(not gen_case("tab_gain", "row_gen_table", tb, gain_fix=0xFFFF))              # gain not applied
    out.append(not gen_case("tab_rev", "row_gen_table", [dict(phase0=0x1234567890, dir=-1)]))   # table played backwards
    out.append(not gen_case("tab_lvl", "row_gen_table", tb,                                  # one level 64 codes off
                            pts_fix=lambda k, v: v + 64 if 384 <= k < 512 else v))
    out.append(not gen_case("tab_mid", "row_gen_table", [dict(mid=1)]))                     # mid code (never on)
    # row_gen_burst: the block starts 2 us = 250 clocks after the gen_mode write (idle), starts one period (625
    # clocks) apart from one period after that write
    bb = dict(starts=[375, 1000, 1625, 2250])
    out.append(gen_case("bur", "row_gen_burst", [bb]))
    out.append(not gen_case("bur_n1", "row_gen_burst", [dict(bb, ncyc=4)]))                # N + 1 cycles
    out.append(not gen_case("bur_idle", "row_gen_burst", [dict(phase0=5)]))                 # no idle (plain playback)
    out.append(not gen_case("bur_per", "row_gen_burst", [dict(bb, starts=[375, 1040, 1705])]))   # period 665
    out.append(not gen_case("bur_lead", "row_gen_burst", [dict(bb, lead=70, phase0=0x2345678901)]))  # gate on late
    # row_gen_manual: block 0 idle, one burst after each burst command (start 70 clocks into the block)
    mb = [dict(starts=[]), dict(starts=[70]), dict(starts=[70])]
    out.append(gen_case("man", "row_gen_manual", mb))
    out.append(not gen_case("man_rep", "row_gen_manual", [mb[0], dict(starts=[70, 695]), mb[2]]))   # automatic repeat
    out.append(not gen_case("man_none", "row_gen_manual", [mb[0], dict(starts=[]), mb[2]]))         # command ignored
    out.append(not gen_case("man_early", "row_gen_manual", [dict(mb[0], starts=[300]), mb[1], mb[2]]))  # burst untriggered
    out.append(not gen_case("man_two", "row_gen_manual", mb,                                # two commands, one burst
                            text_fix=lambda t: t.replace("W a9 0001\n", "W a9 0001\n" * 2, 1)))
    # LANE (NEXT-IMAGE D3a): merged record stream x(r) = ((r + bofs) // 2) % 256 (cosim ramp sh 0, b = a + bofs);
    # wrap (first sample after the drop) at r = 1536 - bofs = trigger element 768 (s0 slot 0) / 767 (s1 slot 1).
    # lane-aware readout: window from the trigger sample - 500 + 32; lane-blind: from the trigger element's first sample.
    # Front end: the 0x24..0x2D rows of the checked-in v3stim/v3/lane_single_s0.lst (adc_ofs a 0 / b 1, over / under
    # thresholds, clamp, gain 0x3C3) through fe_code, pad group a at even r (cosim_top.v adc a = rv, adc b = rv + bofs).
    # shift: window `shift` samples late (-1 = 1 sample early) in every list; swap: lists whose elements carry (b, a).
    fe_rows = "W 24 0000\nW 25 0001\nW 26 007e\nW 27 007d\nW 28 0382\nW 29 0381\nW 2a 7e82\nW 2b 7e82\nW 2c 03c3\nW 2d 03c3\n"

    def lane_case(tag, aware, s1_bofs=1, shift=0, swap=()):
        dd = os.path.join(tmp, "lane_" + tag)
        os.makedirs(dd)
        w = list_regs(fe_rows)
        for name, bofs in LANE_LISTS:
            trig = 1536 - bofs
            st = (trig if aware else trig & ~1) - 500 + 32 + shift
            stim_b = s1_bofs if name.endswith("s1") else 0

            def word(r):
                r ^= 1 if name in swap else 0
                return fe_code(w, "ab"[r & 1], (((r + stim_b) // 2) % 256) - 128) & 0xFFFF
            v = [word(st + i) for i in range(1000)]
            text = "# trig_sample 1504\n# take1 start 1036 len 1000\n" + fe_rows + "T 1000\nT 1000\n"
            with open(os.path.join(dd, name + ".pkl"), "wb") as fh:
                pickle.dump(dict(list=text, stim=dict(sh=0, bofs=stim_b), takes=[dict(lanes=[v, v])] * 2), fh)
        ROWS.clear()
        judge(dd)
        return list(ROWS)     # [LANE, LANESEQ]

    both = ("lane_single_s0", "lane_single_s1")
    out.append(lane_case("aware", True) == [True, True])
    out.append(lane_case("blind", False) == [False, False])             # s1 edge one index later
    out.append(not any(lane_case("stim", True, s1_bofs=0)))             # s1 stimulus not one sample earlier
    out.append(lane_case("late1", True, shift=1)[0] is False)            # D6: all 8 equal but 1 off
    out.append(lane_case("swap", True, swap=both)[1] is False)           # D7: a / b swapped in every element
    out.append(lane_case("swap_s0", True, swap=both[:1]) == [True, False])  # D7 alone: LANE blind to the s0 swap
    out.append(lane_case("early1", True, shift=-1) == [False, False])    # D7: window 1 sample early
    # MERGE (NEXT-IMAGE D3b): merged CH1 stream a = ramp, b = ramp + 64 (cosim bofs), 2 samples per element, gain 0.94
    # (record_single pickles: codes -119..118); phase 1 = the window starts on pair sample b (lane-0 trigger record)
    def merge_case(phases, differ=False, off=False):
        takes = []
        for ph in phases:
            x = [int(0.94 * ((((s + ph) >> 1) + (64 if (s + ph) & 1 else 0)) % 256)) - 120 for s in range(4000)]
            if off:      # one element's pair broken (b - a 10 codes off) on both FIFOs
                x[201] += 10
            y = list(x)
            if differ:   # FIFO_B differs from FIFO_A in one word
                y[100] += 5
            takes.append(dict(lanes=[[c & 0xFFFF for c in x], [c & 0xFFFF for c in y]]))
        return merge_judge(dict(stim=dict(sh=3, bofs=64), takes=takes))

    out.append(merge_case([0, 1])[0] and merge_case([1, 0])[0])
    out.append(merge_case([0, 1])[1].count("phase 1") == 1)
    out.append(not merge_case([0, 1], differ=True)[0])
    out.append(not merge_case([1, 1], off=True)[0])
    # LCD pins: a synthetic LCD capture of the compositor pins. Model sources: pin word layout cosim_top.v lcd_q; frame
    # 375 clocks x 264 lines, hsync hpos 1..4, vsync lines 1..4, picture hpos 52..371 x lines 17..256, sync active low
    # (compose.py H_TOTAL / V_TOTAL / H_START / V_START, stage 4 ~hs3 / ~vs3); the capture starts mid frame (offset) and holds two frame periods + 1 like replay.py 'L 198000'
    def lcd_words(colour_at, offset):
        out = []
        for i in range(198000):
            k = (i + offset) % (375 * 264)
            line, hpos = divmod(k, 375)
            de = 17 <= line <= 256 and 52 <= hpos <= 371
            rgb = colour_at(line - 17, hpos - 52) if de else 0
            out.append(rgb | (0 if 1 <= hpos <= 4 else 1) << 16 | (0 if 1 <= line <= 4 else 1) << 17 | de << 18)
        return out

    def span3_case(tag, ev=(0x14, 0x14)):
        dd = os.path.join(tmp, "span3_" + tag)
        os.makedirs(dd)
        with open(os.path.join(dd, "row_span3.pkl"), "wb") as fh:
            pickle.dump(dict(list="# v3stim row_span3 selftest\n", stim={}, takes=[], samples=[],
                             reads=[dict(reg=0x0F, value=ev[0], after_write_ns=0, after_takes=0),
                                    dict(reg=0x0F, value=ev[1], after_write_ns=0, after_takes=0)], lcd=[]), fh)
        ROWS.clear()
        judge(dd)
        return all(ROWS) and len(ROWS) == 1
    out.append(span3_case("ok", ev=(0x04, 0x14)))
    out.append(not span3_case("ev", ev=(0x04, 0x04)))                                 # lane 3 without event [4]
    # UIFRAME / UISHOT control pair (NATIVE-COSIM D8): an expected frame file, the same frame as LCD pins (lcd_words above,
    # capture of 198000 clocks like replay.py 'L 198000') and as the 0x63 shot pops -> every row PASS; one pixel flipped in
    # the pins -> UIFRAME FAIL naming that pixel; one pixel flipped in the pops -> UISHOT FAIL naming it
    import contextlib
    import io
    frame = [[(r * 7 + c * 13) & 0xFFFF for c in range(320)] for r in range(240)]
    expdir = os.path.join(tmp, "uiexp")
    os.makedirs(expdir)
    with open(os.path.join(expdir, "ui_selftest_0.rgb565"), "wb") as fh:
        fh.write(b"".join(w.to_bytes(2, "big") for r in frame for w in r))
    truth.EXP_DIR = expdir

    def ui_case(tag, lcd_flip=None, shot_flip=None):
        pins = [r[:] for r in frame]
        if lcd_flip:
            pins[lcd_flip[1]][lcd_flip[0]] ^= 0x0020
        pops = [w for r in frame for w in r]
        if shot_flip:
            pops[shot_flip[1] * 320 + shot_flip[0]] ^= 0x0001
        dd = os.path.join(tmp, "ui_" + tag)
        os.makedirs(dd)
        with open(os.path.join(dd, "ui_selftest.pkl"), "wb") as fh:
            pickle.dump(dict(list="# v3stim ui_selftest\n", stim={}, takes=[], samples=[], reads=[],
                             lcd=[dict(clocks=198000, words=lcd_words(lambda r, c: pins[r][c], 41000), after_writes=3)],
                             pops=[dict(reg=0x63, words=pops, after_writes=3)]), fh)
        ROWS.clear()
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            judge(dd)
        txt = buf.getvalue()
        return all(ROWS) and len(ROWS) == 2, txt, os.path.exists(os.path.join(dd, "ui_selftest_0.png"))
    ok, txt, png = ui_case("ok")
    out.append(ok and png and "UIFRAME ui_selftest 0 PASS diff=0/76800 first=none" in txt
               and "UISHOT ui_selftest PASS popped=76800/76800 diff=0/76800" in txt)
    ok, txt, _ = ui_case("pin", lcd_flip=(123, 45))
    out.append(not ok and "UIFRAME ui_selftest 0 FAIL diff=1/76800 first=(123,45," in txt and "UISHOT ui_selftest FAIL" in txt)
    ok, txt, _ = ui_case("pop", shot_flip=(7, 200))
    out.append(not ok and "UIFRAME ui_selftest 0 PASS" in txt and "UISHOT ui_selftest FAIL popped=76800/76800 diff=1/76800 first=(7,200," in txt)
    # REG_ROWS literals vs regmap_v3 (X2-19): the checked-in table matches; one renamed row is reported
    out.append(regmap_check() == [])
    out.append(regmap_check({0x20: "sample_reload_hi", 0x21: "sample_reload_hi"}) == [(0x20, "sample_reload_hi", "sample_reload_lo")])
    print("SELFTEST %s %s" % ("PASS" if all(out) else "FAIL", out))
    return all(out)


if __name__ == "__main__":
    sys.exit(0 if selftest(tempfile.mkdtemp()) else 1)
