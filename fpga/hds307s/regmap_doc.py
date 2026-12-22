# docs/46 register tables (§1-§4) rendered from regmap_v3 (the Row doc column + WINDOWS + IMAGE_CAPS): `python3 -I
# fpga/hds307s/regmap_v3.py --write-docs` rewrites them, the plain run (and the MCU host test docs46_current.rs) fails
# when docs/46 is stale. The prose around the tables is hand-written.
# Row.doc: a note = one table row (§1 for Row.base rows, else §4) headed by this row; follower rows carry the head row's
# address; See(where) = explained in the docs/46 prose (status, events). DOC_WINDOWS (§2) = content per WINDOWS entry;
# DOC_IMAGES (§3) = (image, build, reduced, test flag, rows beyond the always-present ones), caps word from image_caps.
import os
import re

DOC_WINDOWS = {
    "facade": "base ABI rows above + 0x0E status, 0x0F events",
    "recorder": "arm, run, scan, stop, run/hold, pre/post trigger lengths, depth",
    "frontend": "sample rate, interleave, peak, front-end arithmetic per ADC lane",
    "trigger": "force, source, slope, sweep, level mode, levels, running means; serial pattern trigger 0x40-0x48, 0x4B "
               "(the base rows 0x49 / 0x4A between them are answered by pads.py)",
    "fectl": "channel enables, relays and gain, offset PWMs, DMM aux lines, buzzer; base row 0xAD backlight",
    "readout": "take window, take / release, FIFOs",
    "xy": "XY plot",
    "compose": "screenshot read-back 0x60-0x65 (caps [11]); trace span layers 0x68-0x6F; REF layers, grid, progress "
               "0x70-0x7F; palette 0xC0-0xCD (base rows)",
    "gen": "",
    "unit_page1": "unit test bank: layout revision 0x90 (caps [8]), page 1 0x91-0x9F (test-flag and unit images, docs/44, "
                  "caps [12])",
    "pads": "capture phase (clocks.py), sleep, base row 0xBE image ID",
    "unit_tdc": "unit test TDC rows (docs/44, `regmap_v3.TEST_ROWS`, caps [8])",
    "unit_probe": "unit test pull probe rows 0xE0-0xE9 (docs/44, caps [9])",
    "stats": "snapshot strobe + per-channel rows",
}
DOC_IMAGES = [
    ("product", "default", False, False, "screenshot read-back 0x60-0x65 (no other debug row)"),
    ("test flag", "`HDS_TEST_FLAG=1`", False, True, "page 1, screenshot read-back"),
    ("unit test (docs/44)", "`HDS_REDUCED=1`", True, False,
     "product + page 1, TDC, pull probe"),
]
DOC_46 = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "docs", "46-register-map.md")


def _table_rows(rm, base):
    """[(rows, note)] of §1 (base) / §4: a head row (its doc is a note) with the rows that name it, by head address"""
    heads = [r for r in rm.ROWS if isinstance(r.doc, str) and not isinstance(r.doc, rm.See) and r.base == base]
    return [((h.addr,) + tuple(sorted(f.addr for f in rm.ROWS if f.doc == h.addr and not isinstance(f.doc, str))), h.doc)
            for h in sorted(heads, key=lambda r: r.addr)]


def _addr_label(rows):
    """0x10 | 0x16/0x17 (two adjacent rows) | 0x31-0x38 (a run of adjacent rows) | 0x88, 0x8F"""
    if len(rows) == 1:
        return "0x%02X" % rows[0]
    if list(rows) == list(range(rows[0], rows[0] + len(rows))):
        return ("0x%02X/0x%02X" if len(rows) == 2 else "0x%02X-0x%02X") % (rows[0], rows[-1])
    return ", ".join("0x%02X" % a for a in rows)


def _names_label(rm, rows):
    """row names joined; a run name0 .. nameN (> 2 rows, numbered from 0 in order) = name0..N"""
    names = [rm.ROW[a].name for a in rows]
    stem = names[0].rstrip("0123456789")
    if len(names) > 2 and all(n == "%s%d" % (stem, k) for k, n in enumerate(names)):
        return "%s0..%d" % (stem, len(names) - 1)
    return ", ".join(names)


def _row_table(rm, entries, last):
    out = ["| addr | name | kind | %s |" % last, "|---|---|---|---|"]
    for rows, note in entries:
        kinds = [rm.ROW[a].kind for a in rows]
        kind = kinds[0] if len(set(kinds)) == 1 else ", ".join(kinds)
        out.append("| %s | %s | %s | %s |" % (_addr_label(rows), _names_label(rm, rows), kind, note))
    return out




def doc_tables(rm):
    """docs/46 tables {marker name: [markdown lines]}: §1 base, §2 windows, §3 images, §4 blocks"""
    win = ["| window | owner | content |", "|---|---|---|"]
    for (lo, hi), name in sorted((span, name) for name, ranges in rm.WINDOWS.items() for span in ranges):
        win.append("| 0x%02X-0x%02X | %s | %s |" % (lo, hi, name, DOC_WINDOWS[name]))
    img = ["| image | build | caps | rows beyond the always-present ones |", "|---|---|---|---|"]
    for image, build, reduced, test, rows in DOC_IMAGES:
        caps = rm.image_caps(reduced, test)
        bits = " ".join("[%d]" % b for b in range(15, -1, -1) if caps >> b & 1)
        img.append("| %s | %s | 0x%04X = %s | %s |" % (image, build, caps, bits, rows))
    return {"base": _row_table(rm, _table_rows(rm, True), "note"), "windows": win, "images": img,
            "blocks": _row_table(rm, _table_rows(rm, False), "meaning")}


def doc_check(rm):
    """doc column: every row has a note, a head row's address or See(); a follower names a note row of its own section;
    §1 = the base rows; one content per window"""
    heads = {r.addr: r for r in rm.ROWS if isinstance(r.doc, str)}
    assert all(r.doc is not None for r in rm.ROWS), "docs/46: a v3 row without doc"
    for r in rm.ROWS:
        if isinstance(r.doc, int):
            h = heads.get(r.doc)
            assert h is not None and not isinstance(h.doc, rm.See) and h.base == r.base and h.addr < r.addr, \
                "docs/46: row 0x%02X names no head row 0x%02X of its section" % (r.addr, r.doc)
    assert not any("|" in r.doc for r in rm.ROWS if isinstance(r.doc, str)), "'|' in a note"
    assert {r.addr for r in rm.ROWS if isinstance(r.doc, rm.See)} == {0x0E, 0x0F}, "docs/46: prose rows = status, events"
    assert set(DOC_WINDOWS) == set(rm.WINDOWS), "docs/46 §2: one content per window"
    assert not any("|" in t for t in DOC_WINDOWS.values()), "'|' in a window content"


def docs_render(rm, text):
    """docs/46 text with each table between its markers '<!-- regmap_v3 table NAME ... -->' and
    '<!-- regmap_v3 table NAME end -->' replaced by doc_tables(rm)[NAME]"""
    lines = text.split("\n")
    for name, table in doc_tables(rm).items():
        end = [i for i, ln in enumerate(lines) if ln.startswith("<!-- regmap_v3 table %s end " % name)]
        start = [i for i, ln in enumerate(lines) if ln.startswith("<!-- regmap_v3 table %s " % name) and i not in end]
        assert len(start) == 1 and len(end) == 1 and start[0] < end[0], "docs/46: markers of table %s" % name
        lines[start[0] + 1:end[0]] = table
    return "\n".join(lines)


def main(rm, argv):
    """the plain run of regmap_v3.py after check(): docs/46 current = 0, stale = 1; --write-docs rewrites the tables.
    A job tree without docs/ (build host, `gf.sh -i fpga`) has no docs/46 to compare."""
    doc_check(rm)
    if not os.path.exists(DOC_46):
        print("DOCS docs/46 not in this tree: tables not compared")
        return 0
    with open(DOC_46) as f:
        old = f.read()
    section = old.split("\n## 7. Revision history", 1)[-1]
    history = re.findall(r"(?m)^\| ([\d.]+) \| ", section)
    current = "%d.%d" % (rm.MAP_REV >> 8, rm.MAP_REV & 0xFF)
    assert history[-1:] == [current], "docs/46 Revision history: the last revision is %s, MAP_REV = %s" % (history[-1:], current)
    new = docs_render(rm, old)
    n = sum(len(t) - 2 for t in doc_tables(rm).values())
    if "--write-docs" in argv:
        if new != old:
            with open(DOC_46, "w") as f:
                f.write(new)
        print("DOCS docs/46 tables written (%d table rows)" % n)
    elif new != old:
        print("DOCS docs/46 STALE: its tables differ from regmap_v3.py (python3 -I fpga/hds307s/regmap_v3.py --write-docs)")
        return 1
    else:
        print("DOCS docs/46 tables current (%d table rows)" % n)
    return 0
