#!/usr/bin/env python3
"""PLL0 and the outputs of PLL3 of the board hds2102_ls against the two tables of their settings in
docs/developer/50-lvds-board.md (last column). Fault it catches: both parameter sets start from the
values of the board HDS307S, so a change there moves the loop or a phase of the converter link, the
clock for the ADC or the pixel clock here, and the scope shows no lock, wrong samples or a bad
picture. Reads both files, writes nothing. Usage: link_pll_test.py (from anywhere, no argument).
Exit 0 = equal, 1 = a difference, 2 = usage."""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from boards.hds2102_ls.clock_params import PLL0_PARAMS, PLL3_PARAMS  # noqa: E402

PAGE = "docs/developer/50-lvds-board.md"
COLUMNS = " | HDS307S original | HDS307S ours | LVDS original | LVDS ours |"
# first cell of the head of each table -> the parameters it is held against, and whether the table
# states the outputs only
TABLES = (("Setting", "PLL0", PLL0_PARAMS, False), ("Output", "PLL3", PLL3_PARAMS, True))


def table_params(text, first_cell):
    """the parameters that the last column of the table states, an output that is off as its enable"""
    rows = text.split("| " + first_cell + COLUMNS + "\n", 1)[1].split("\n\n", 1)[0].splitlines()[1:]
    params = {}
    for row in rows:
        cells = [cell.strip() for cell in row.strip("|").split("|")]
        names = re.findall(r"`(\w+)`", cells[0])
        if not names[0].startswith("CLKC"):
            params.update(zip(names, cells[-1].split(), strict=True))
        elif cells[-1] == "off":
            params[names[0] + "_ENABLE"] = "DISABLE"
        else:
            values = cells[-1].split(" / ")
            params.update(zip([names[0] + part for part in ("_DIV", "_CPHASE", "_FPHASE")], values, strict=True))
            params[names[0] + "_ENABLE"] = "ENABLE"
    return params


def file_params(pll_params, outputs_only):
    """the same from clock_params.py; a parameter of an output that is off says nothing"""
    enabled = {k: pll_params.get("CLKC%d_ENABLE" % k, "DISABLE") for k in range(5)}
    params = {"CLKC%d_ENABLE" % k: value for k, value in enabled.items()}
    for name, value in pll_params.items():
        output = re.match(r"CLKC(\d)_(?!ENABLE)", name)
        if output:
            if enabled[int(output[1])] == "ENABLE":
                params[name] = str(value)
        elif name == "FIN" and not outputs_only:
            params[name] = "%g" % float(value)
        elif not name.startswith("CLKC") and not outputs_only:
            params[name] = str(value)
    return params


def main():
    if len(sys.argv) > 1:
        print(__doc__)
        return 2
    with open(os.path.join(ROOT, PAGE), encoding="utf-8") as page:
        text = page.read()
    wrong = count = 0
    for first_cell, pll, pll_params, outputs_only in TABLES:
        said = table_params(text, first_cell)
        used = file_params(pll_params, outputs_only)
        count += len(used)
        for name in sorted(said.keys() | used.keys()):
            if said.get(name) != used.get(name):
                wrong += 1
                print("%s %s: the table says %s, clock_params.py %s" % (pll, name, said.get(name), used.get(name)))
    print("LINK_PLL_TEST %s %d parameters" % ("FAIL" if wrong else "PASS", count))
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
