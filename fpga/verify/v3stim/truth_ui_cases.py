"""Self-test cases of truth_ui.py: SPAN3EVENT, UIFRAME / UISHOT, XYDOTS; ROWLIST of
truth_status.py."""
import os

import truth_ui
from truth_bench import HERE, lst, run_dir, write_pkl
from truth_rows import fe_code
from truth_text import list_regs


def lcd_words(colour_at, offset):
    """a synthetic LCD capture of the compositor pins: pin word layout cosim_top.v lcd_q; frame 375
    clocks x 264 lines, hsync hpos 1..4, vsync lines 1..4, picture hpos 52..371 x lines 17..256,
    sync active low (compose.py H_TOTAL / V_TOTAL / H_START / V_START); the capture starts mid frame
    (offset) and holds two frame periods + 1 (replay.py 'L 198000')"""
    out = []
    for i in range(198000):
        k = (i + offset) % (375 * 264)
        line, hpos = divmod(k, 375)
        de = 17 <= line <= 256 and 52 <= hpos <= 371
        rgb = colour_at(line - 17, hpos - 52) if de else 0
        out.append(rgb | (0 if 1 <= hpos <= 4 else 1) << 16 | (0 if 1 <= line <= 4 else 1) << 17 | de << 18)
    return out


def span_ui_rows_cases(bench):
    """SPAN (row_span3: the two events polls), UIFRAME / UISHOT (an expected frame file, the same
    frame as LCD pins and as the 0x63 shot pops: every row PASS; one pixel flipped in the pins:
    UIFRAME FAIL naming it; one in the pops: UISHOT FAIL)"""
    def span3(ev):
        dd = bench.new_dir("span3")
        write_pkl(dd, "row_span3", "# v3stim row_span3 selftest\n", [], stim={},
                  reads=[dict(reg=0x0F, value=e, after_write_ns=0, after_takes=0) for e in ev])
        return run_dir(dd)[0]
    out = [bench.good("SPAN3EVENT", "lane 7 event [4]", span3((0x04, 0x14))), bench.damaged("SPAN3EVENT", "lane 7 without event [4]", span3((0x04, 0x04)))]
    frame = [[(r * 7 + c * 13) & 0xFFFF for c in range(320)] for r in range(240)]
    expdir = bench.new_dir("uiexp")
    with open(os.path.join(expdir, "ui_selftest_0.rgb565"), "wb") as fh:
        fh.write(b"".join(w.to_bytes(2, "big") for r in frame for w in r))
    truth_ui.EXP_DIR = expdir

    def ui(lcd_flip=None, shot_flip=None):
        pins = [r[:] for r in frame]
        if lcd_flip:
            pins[lcd_flip[1]][lcd_flip[0]] ^= 0x0020
        pops = [w for r in frame for w in r]
        if shot_flip:
            pops[shot_flip[1] * 320 + shot_flip[0]] ^= 0x0001
        dd = bench.new_dir("ui")
        write_pkl(dd, "ui_selftest", "# v3stim ui_selftest\n", [], stim={},
                  lcd=[dict(clocks=198000, words=lcd_words(lambda r, c: pins[r][c], 41000), after_writes=3)],
                  pops=[dict(reg=0x63, words=pops, after_writes=3)])
        res, txt = run_dir(dd)
        return res, txt, os.path.exists(os.path.join(dd, "ui_selftest_0.png"))
    res, txt, png = ui()
    ok = bench.good("UIFRAME", "frame = file", res) and bench.good("UISHOT", "pops = file", res) and png \
        and "UIFRAME ui_selftest 0 PASS diff=0/76800 first=none" in txt \
        and "UISHOT ui_selftest PASS popped=76800/76800 diff=0/76800" in txt
    res, txt, _ = ui(lcd_flip=(123, 45))
    d1 = bench.damaged("UIFRAME", "pin (123,45) flipped", res) and "UIFRAME ui_selftest 0 FAIL diff=1/76800 first=(123,45," in txt
    res, txt, _ = ui(shot_flip=(7, 200))
    d2 = bench.damaged("UISHOT", "pop (7,200) flipped", res) and "UIFRAME ui_selftest 0 PASS" in txt \
        and "UISHOT ui_selftest FAIL popped=76800/76800 diff=1/76800 first=(7,200," in txt
    # the list lost its L op: no capture, frame file exists
    dd = bench.new_dir("ui")
    saved = truth_ui.EXP_DIR
    truth_ui.EXP_DIR = bench.new_dir("uiexp")
    with open(os.path.join(truth_ui.EXP_DIR, "ui_selftest_0.rgb565"), "wb") as fh:
        fh.write(bytes(320 * 240 * 2))
    write_pkl(dd, "ui_selftest", "# v3stim ui_selftest\n", [], stim={})
    d3 = bench.damaged("UIFRAME", "no L capture, one expected frame file", run_dir(dd)[0])
    truth_ui.EXP_DIR = saved
    dd = bench.new_dir("rowx")
    write_pkl(dd, "row_unlisted", "# v3stim row_unlisted\n", [], stim={})
    d4 = bench.damaged("ROWLIST", "row_* list that no branch names", run_dir(dd)[0])
    return all(out) and ok and d1 and d2 and d3 and d4


def xy_rows_cases(bench):
    """XYDOTS and the UIFRAME of ui_xy: the checked-in expected picture with the dots of a sampled
    record (elements walk along the ramp, docs/38-render.md, "Contract" on each) as LCD pins"""
    text, saved = lst("ui_xy"), truth_ui.EXP_DIR
    truth_ui.EXP_DIR = os.path.join(HERE, "v3")
    w, key = list_regs(text), truth_ui.overlay_codes(text)

    def case(bofs=64, swap=False, down=False, dots=True, flip=None):
        px = truth_ui.read_expected("ui_xy", 0)
        for i in range(w[0x16] + 1 + w[0x18] if dots else 0):
            c = i * (w[0x20] + 1) >> 11
            # scale 1024 = 1.0, off and pos 0
            y = [fe_code(w, "a", c % 256 - 128), fe_code(w, "b", (c + bofs) % 256 - 128)]
            y1, y2 = y[::-1] if swap else y
            if min(y) >= -100 and max(y) <= 99:
                col, line = 61 + (100 + y1) // 2 * 2, 19 + (100 + y2 if down else 99 - y2)
                for x in (col, col + 1):
                    if key[line * 320 + x] == 0:
                        px[line][x] = 0xA3DF
        if flip:
            px[flip[1]][flip[0]] ^= 0x0020
        dd = bench.new_dir("xy")
        write_pkl(dd, "ui_xy", text, [], stim=dict(sh=11, bofs=64),
                  lcd=[dict(clocks=198000, words=lcd_words(lambda r, c: px[r][c], 41000), after_writes=3)])
        return run_dir(dd)[0]
    r = case()
    out = [bench.good("XYDOTS", "every code pair a dot", r), bench.good("UIFRAME", "ui_xy picture + dots", r),
           bench.damaged("XYDOTS", "axes exchanged", case(swap=True)), bench.damaged("XYDOTS", "Y down", case(down=True)),
           bench.damaged("XYDOTS", "no dots", case(dots=False)), bench.damaged("XYDOTS", "CH2 = CH1", case(bofs=0)),
           bench.damaged("UIFRAME", "ui_xy one pixel outside the dots", case(flip=(5, 5)))]
    truth_ui.EXP_DIR = saved
    return all(out)
