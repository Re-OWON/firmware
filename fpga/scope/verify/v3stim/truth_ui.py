"""The rows of truth.py for the LCD pins and the screenshot port: ui_* and boot_full (UIFRAME,
UISHOT), ui_xy (XYDOTS) and row_span3 (SPAN3EVENT)."""
import os

from signs import s16, s8
from truth_rows import fe_code, reads_of
from truth_text import list_regs


# ---- the LCD pins of the compositor decoded from the 'L' captures of the replay ------------
# lcd_q (cosim_top.v lcd_q) = {1'b0, de, vsync, hsync, rgb[15:0]}: rgb = bits 15:0, hsync 16, vsync
# 17, de 18, sync active high; a frame = the
# pixel clocks between two vsync rising edges, a picture row = one de run (picture
# lines 17..256, 320 columns)


def lcd_frame(words):
    """the first complete frame of a pin capture -> rows of RGB565 (one list per de run), None when
    no two vsync edges"""
    v = [(w >> 17) & 1 for w in words]
    edges = [i for i in range(1, len(v)) if v[i - 1] == 0 and v[i] == 1]
    if len(edges) < 2:
        return None
    rows, run, pd = [], None, 0
    for w in words[edges[0]:edges[1]]:
        de = (w >> 18) & 1
        if de:
            if not pd:
                run = []
                rows.append(run)
            run.append(w & 0xFFFF)
        pd = de
    return rows


def span_rows(report, name, d):
    """row_span3 (three span words at column 150 on lanes 0..2 through span_ptr {lane [11:9], column
    [8:0]} + span_data, cmd_span_swap, two EVENTS reads around span_ptr lane 7; the LCD checks of
    this list are the ui_* lists, UIFRAME):
      SPAN3EVENT  EVENTS read 1 (after the swap): [2] span swap = 1, [4] stream overrun = 0; read 2
                  (span_ptr = lane 7): [4] = 1 (docs/developer/46-register-map.md row 0x68: an absent lane
                  sets event [4])."""
    ev = reads_of(d, 0x0F)
    report.row("SPAN3EVENT", name, len(ev) == 2 and ev[0] >> 2 & 1 == 1 and ev[0] >> 4 & 1 == 0 and ev[1] >> 4 & 1 == 1,
        "events after the swap / after span_ptr lane 7: %s" % ["0x%02x" % e for e in ev])


# ---- ui_* lists: the fw's own display writes (mcu/fpgamap/src/tests.rs ui_lists) replayed on the
#      top ------------
# Expected frame of the n-th 'L' capture of <list> = <list>_<n>.rgb565 in the directory of the
# expected frames (d["exp_dir"], EXP_DIR unless judge() is given another; RGB565 big-endian,
# 320 x 240 row-major, glass::compose::Layers::row over the overlay words the list wrote); PNG of
# the decoded LCD pins = <list>_<n>.png in the pickle dir (d["dir"]).
EXP_DIR = os.path.join(os.path.dirname(os.path.abspath(__file__)), "v3")
UI_W, UI_H = 320, 240


def write_png(path, rows):
    """RGB565 rows -> a truecolour PNG (stdlib zlib / struct only)"""
    import struct
    import zlib
    raw = bytearray()
    for r in rows:
        raw.append(0)
        for w in r:
            raw += bytes(((w >> 11 & 31) * 255 // 31, (w >> 5 & 63) * 255 // 63, (w & 31) * 255 // 31))

    def chunk(tag, data):
        c = struct.pack(">I", len(data)) + tag + data
        return c + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", len(rows[0]), len(rows), 8, 2, 0, 0, 0))
    with open(path, "wb") as fh:
        fh.write(png + chunk(b"IDAT", zlib.compress(bytes(raw), 6)) + chunk(b"IEND", b""))


def frame_diff(got, want):
    """(differing pixels of 76800, first (x, y, got, want) or None); got = rows (None = no frame),
    want = 240 rows"""
    if got is None or len(got) != UI_H or any(len(r) != UI_W for r in got):
        return UI_W * UI_H, None
    bad = [(x, y, got[y][x], want[y][x]) for y in range(UI_H) for x in range(UI_W) if got[y][x] != want[y][x]]
    return len(bad), (bad[0] if bad else None)


def first_text(first):
    return "none" if first is None else "(%d,%d,0x%04x,0x%04x)" % first


def read_expected(exp_dir, name, n):
    try:
        raw = open(os.path.join(exp_dir, "%s_%d.rgb565" % (name, n)), "rb").read()
    except OSError:
        return None
    if len(raw) != UI_W * UI_H * 2:
        return None
    w = [raw[i] << 8 | raw[i + 1] for i in range(0, len(raw), 2)]
    return [w[y * UI_W:(y + 1) * UI_W] for y in range(UI_H)]


XY_COLOUR = 0xA3DF                        # docs/developer/39-compose.md, "Contract", layers: the XY dot
XY_COL, XY_ROW, XY_SIZE = 61, 20, 200     # its box: screen columns 61..260, rows 20..219


def overlay_codes(text):
    """the 320 x 240 overlay codes the list wrote (docs/developer/39-compose.md, "Contract", overlay: 0x03 =
    word address, each 0x01 word = 4 pixels, pixel 4 w + k = nibble k, then the address + 1, 19199
    -> 0); a pixel never written = None"""
    px, ptr = [None] * (UI_W * UI_H), 0
    for p in (ln.split() for ln in text.splitlines()):
        if p[:2] == ["W", "03"]:
            ptr = int(p[2], 16)
        elif p[:2] == ["W", "01"]:
            v = int(p[2], 16)
            px[4 * ptr:4 * ptr + 4] = [v >> 4 * k & 15 for k in range(4)]
            ptr = (ptr + 1) % (UI_W * UI_H // 4)
    return px


def xy_dots(text, stim):
    """XYDOTS: the screen pixels (x, y) that show an XY dot, or a reason string when the list draws
    none. docs/developer/38-render.md, "Contract": per element (CH1, CH2) y = ((s + off) * scale >> 10) + pos
    per channel, a dot only when both lie in -100..99, plane column 100 + y1, row 99 - y2, plane bit
    column / 2 = 2 screen columns; docs/developer/39-compose.md, "Contract": box at column 61, row 20, visible
    where the overlay code is 0. Samples: the sawtooth on both groups, b = a + bofs codes
    (cosim_top.v), through fe_code; the record holds a whole ramp period and at least one element
    per ramp code, so every one of the 256 code pairs is drawn."""
    w = list_regs(text)
    clocks = (w.get(0x20, 0) | w.get(0x21, 0) << 16) + 1
    if not w.get(0xD0, 0) & 1 or w.get(0xA0, 0) & 3 != 3 or w.get(0x22, 0) & 1 or w.get(0x23, 0) & 1:
        return "XY off, a channel off or not DUAL"
    if clocks > 1 << stim["sh"] or (w.get(0x16, 0) + 1 + w.get(0x18, 0)) * clocks < 256 << stim["sh"]:
        return "the record does not hold every ramp code"
    key, dots = overlay_codes(text), set()

    def y(s, ch):
        off, scale, pos = (w.get(0xD1 + 3 * ch + k, 0) for k in range(3))
        return ((s + s16(off)) * scale >> 10) + s16(pos)
    for x in range(256):
        a, b = fe_code(w, "a", s8(x)), fe_code(w, "b", s8(x + stim.get("bofs", 0)))
        if a is None or b is None:
            return "no front-end rows (0x2C/0x2D) or a GND lane"
        y1, y2 = y(a, 0), y(b, 1)
        if -100 <= y1 <= 99 and -100 <= y2 <= 99:
            sx, sy = XY_COL + 2 * ((100 + y1) // 2), XY_ROW + 99 - y2
            dots.update((c, sy) for c in (sx, sx + 1) if key[sy * UI_W + c] == 0)
    return dots or "no dot inside the box"


def xy_rows(report, name, d):
    """XYDOTS <list>: in every 'L' capture the pixels of the XY box with an overlay code 0 that have
    the dot colour are exactly xy_dots (missing / extra counted apart). Returns the dots for the
    UIFRAME expectation (empty set: none)."""
    dots, frames = xy_dots(d["list"], d["stim"]), [lcd_frame(c["words"]) for c in d.get("lcd", [])]
    if isinstance(dots, str) or not frames:
        report.row("XYDOTS", name, False, dots if isinstance(dots, str) else "no LCD capture")
        return set()
    key, det, ok = overlay_codes(d["list"]), [], True
    for n, f in enumerate(frames):
        if f is None or len(f) != UI_H or any(len(r) != UI_W for r in f):
            ok = False
            det.append("capture %d: no complete frame" % n)
            continue
        got = {(x, y) for y in range(XY_ROW, XY_ROW + XY_SIZE) for x in range(XY_COL, XY_COL + XY_SIZE)
               if f[y][x] == XY_COLOUR and key[y * UI_W + x] == 0}
        ok = ok and got == dots
        det.append("capture %d: %d dot pixels, %d missing %s, %d extra %s" % (
            n, len(got), len(dots - got), sorted(dots - got)[:2], len(got - dots), sorted(got - dots)[:2]))
    report.row("XYDOTS", name, ok, "want %d dot pixels; %s" % (len(dots), "; ".join(det)))
    return dots


def ui_rows(report, name, d):
    """UIFRAME <list> <n>: every 'L' capture decoded (lcd_frame) equals its expected frame file
    pixel for pixel; diff=<k>/76800 and the first differing pixel (x, y, rtl, expected); the decoded
    frame is written as <list>_<n>.png. UISHOT <list>: the words popped from the 0x63 shot FIFO
    (replay.py 'N') are the 76800 pixels of the LCD-pin frame of the same list."""
    frames = []
    dots = xy_rows(report, name, d) if name == "ui_xy" else ()
    files = 0                                   # expected frame files <list>_0, _1, .. of the list
    while os.path.exists(os.path.join(d["exp_dir"], "%s_%d.rgb565" % (name, files))):
        files += 1
    if files != len(d.get("lcd", [])):          # a list that lost its L op judges no frame
        report.line(False, "UIFRAME %s - FAIL captures %d, expected frame files %d"
                    % (name, len(d.get("lcd", [])), files))
    for n, c in enumerate(d.get("lcd", [])):
        got = lcd_frame(c["words"])
        frames.append(got)
        want = read_expected(d["exp_dir"], name, n)
        for x, y in dots if want else ():          # ui_xy: the file is the picture without the dots
            want[y][x] = XY_COLOUR
        if want is None:
            diff, first = UI_W * UI_H, None
            detail = "no expected frame file %s_%d.rgb565" % (name, n)
        else:
            diff, first = frame_diff(got, want)
            detail = ""
        if got is not None and len(got) == UI_H and all(len(r) == UI_W for r in got):
            write_png(os.path.join(d["dir"], "%s_%d.png" % (name, n)), got)
        report.line(diff == 0, "UIFRAME %s %d %s diff=%d/76800 first=%s%s"
                    % (name, n, "PASS" if diff == 0 else "FAIL", diff, first_text(first), " " + detail if detail else ""))
    shot = [w for p in d.get("pops", []) if p["reg"] == 0x63 for w in p["words"]]
    if shot:
        lcd = frames[-1] if frames else None
        want = None if lcd is None or len(lcd) != UI_H or any(len(r) != UI_W for r in lcd) else lcd
        if len(shot) != UI_W * UI_H or want is None:
            diff, first = UI_W * UI_H, None
        else:
            diff, first = frame_diff([shot[y * UI_W:(y + 1) * UI_W] for y in range(UI_H)], want)
        ok = diff == 0
        report.line(ok, "UISHOT %s %s popped=%d/76800 diff=%d/76800 first=%s"
                    % (name, "PASS" if ok else "FAIL", len(shot), diff, first_text(first)))
