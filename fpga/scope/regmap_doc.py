# docs/developer/46-register-map.md tables (Base ABI, Windows, image_kind, Block windows) rendered from
# regmap_v3 (the Row doc column + WINDOWS + IMAGE_KINDS): `python3 -I fpga/scope/regmap_v3.py
# --write-docs` rewrites them, the plain run (and the code gate, check `regdoc`) fails when
# docs/46 is stale. The prose around the tables is hand-written. Row.doc: a note = one table row
# (base table for Row.base rows, else block table) headed by this row; follower rows carry the head
# row's address; See(where) = explained in the docs/46 prose (status, events, link rows). The tables
# show the rows of every board, so they are the same for each HDS_BOARD. DOC_WINDOWS =
# content per WINDOWS entry; DOC_IMAGES = (image kind, build, rows beyond the always-present ones).
import os
import re

from scope import rows_pads

DOC_WINDOWS = {
    "facade": "base ABI rows above + 0x0E status, 0x0F events",
    "recorder": "arm, run, roll, stop, run/hold, lengths before and after the trigger, sequence, ring layout, segment count",
    "frontend": "sample rate, interleave, peak, front-end arithmetic per ADC lane",
    "trigger": "force, source, slope, sweep, level mode, levels, running means; serial pattern trigger 0x40-0x48 "
               "(the base rows 0x49 / 0x4A between them are answered by pads.py)",
    "link": "only on a board with a serial link to the ADC: docs/developer/50-lvds-board.md, section 5",
    "fectl": "channel enables, relays and gain, offset PWMs, DMM aux lines, buzzer; base row 0xAD backlight; "
             "display setup word 0xFC",
    "readout": "take window, take / release, FIFOs",
    "xy": "XY plot",
    "compose": "screenshot read-back 0x60-0x64; trace span layers 0x68-0x6F; REF layers, grid, progress "
               "0x70-0x7F; palette 0xC0-0xCD (base rows)",
    "gen": "",
    "unit_page1": "unit test bank: layout revision 0x90 (unit image), page 1 0x91-0x9F (debug and unit images, docs/44)",
    "pads": "capture phase (clocks.py), sleep, base row 0xBE image ID",
    "unit_tdc": "unit test TDC rows (docs/44, `regmap_v3.TEST_ROWS`, unit image)",
    "stats": "snapshot strobe + per-channel rows",
}
DOC_IMAGES = [
    ("product", "default", "none"),
    ("debug", "`HDS_IMAGE=debug`", "unit test page 1 0x91-0x9F"),
    ("unit", "`HDS_IMAGE=unit`", "unit test rows 0x90-0x9F, TDC (docs/44)"),
]
DOC_46 = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "docs", "developer", "46-register-map.md")


def _rows_of_all_boards(rm):
    """{address: Row}: the rows of the board of this run and the capture phase rows, which only a board
    with a phase stepper has. The link rows of another board are left out: they are in no table"""
    return {r.addr: r for r in (*rows_pads.CAPTURE, *rm.ROWS)}


def _table_rows(rm, row, base):
    """[(rows, note)] of the base table / the block tables: a head row (its doc is a note) with the
    rows that name it, by head address. row: {address: Row}"""
    heads = [r for r in row.values() if isinstance(r.doc, str) and not isinstance(r.doc, rm.See) and r.base == base]
    return [((h.addr,) + tuple(sorted(f.addr for f in row.values() if f.doc == h.addr and not isinstance(f.doc, str))), h.doc)
            for h in sorted(heads, key=lambda r: r.addr)]


def _addr_label(rows):
    """0x10 | 0x16/0x17 (two adjacent rows) | 0x31-0x38 (a run of adjacent rows) | 0x88, 0x8F"""
    if len(rows) == 1:
        return "0x%02X" % rows[0]
    if list(rows) == list(range(rows[0], rows[0] + len(rows))):
        return ("0x%02X/0x%02X" if len(rows) == 2 else "0x%02X-0x%02X") % (rows[0], rows[-1])
    return ", ".join("0x%02X" % a for a in rows)


def _names_label(row, rows):
    """row names joined; a run name0 .. nameN (> 2 rows, numbered from 0 in order) = name0..N"""
    names = [row[a].name for a in rows]
    stem = names[0].rstrip("0123456789")
    if len(names) > 2 and all(n == "%s%d" % (stem, k) for k, n in enumerate(names)):
        return "%s0..%d" % (stem, len(names) - 1)
    return ", ".join(names)


def _row_table(row, entries, last):
    out = ["| addr | name | kind | %s |" % last, "|---|---|---|---|"]
    for rows, note in entries:
        kinds = [row[a].kind for a in rows]
        kind = kinds[0] if len(set(kinds)) == 1 else ", ".join(kinds)
        out.append("| %s | %s | %s | %s |" % (_addr_label(rows), _names_label(row, rows), kind, note))
    return out




def doc_tables(rm):
    """docs/46 tables {marker name: [markdown lines]}: base, windows, images, blocks"""
    row = _rows_of_all_boards(rm)
    win = ["| window | owner | content |", "|---|---|---|"]
    for (lo, hi), name in sorted((span, name) for name, ranges in rm.WINDOWS.items() for span in ranges):
        win.append("| 0x%02X-0x%02X | %s | %s |" % (lo, hi, name, DOC_WINDOWS[name]))
    img = ["| image kind | value | build | rows beyond the always-present ones |", "|---|---|---|---|"]
    for image, build, rows in DOC_IMAGES:
        img.append("| %s | %d | %s | %s |" % (image, rm.IMAGE_KINDS[image], build, rows))
    return {"base": _row_table(row, _table_rows(rm, row, True), "note"), "windows": win, "images": img,
            "blocks": _row_table(row, _table_rows(rm, row, False), "meaning")}


def doc_check(rm):
    """doc column: every row has a note, a head row's address or See(); a follower names a note row
    of its own table; the base table = the base rows; one content per window"""
    heads = {r.addr: r for r in rm.ROWS if isinstance(r.doc, str)}
    assert all(r.doc is not None for r in rm.ROWS), "docs/46: a v3 row without doc"
    for r in rm.ROWS:
        if isinstance(r.doc, int):
            h = heads.get(r.doc)
            assert h is not None and not isinstance(h.doc, rm.See) and h.base == r.base and h.addr < r.addr, \
                "docs/46: row 0x%02X names no head row 0x%02X of its section" % (r.addr, r.doc)
    assert not any("|" in r.doc for r in rm.ROWS if isinstance(r.doc, str)), "'|' in a note"
    assert {r.addr for r in rm.ROWS if isinstance(r.doc, rm.See)} == {rm.ADDR["status"], rm.ADDR["events"]} | {r.addr for r in rm.ROWS if r.owner == "link"}, \
        "docs/46: prose rows = status, events and the link rows"
    assert [i for i, *_ in DOC_IMAGES] == list(rm.IMAGE_KINDS), "docs/46, image_kind: one line per image kind"
    assert set(DOC_WINDOWS) == set(rm.WINDOWS), "docs/46, Windows: one content per window"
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
    """the plain run of regmap_v3.py after check(): docs/46 current = 0, stale = 1; --write-docs
    rewrites the tables. A job tree without docs/ has no docs/46 to compare."""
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
        print("DOCS docs/46 STALE: its tables differ from regmap_v3.py (python3 -I fpga/scope/regmap_v3.py --write-docs)")
        return 1
    else:
        print("DOCS docs/46 tables current (%d table rows)" % n)
    return 0
