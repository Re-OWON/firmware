#!/usr/bin/env python3
"""PLL0 and the outputs of PLL3 of the board hds2102_ls against the two tables of their settings in
docs/developer/50-lvds-board.md (last column). Fault it catches: both parameter sets start from the
values of the board HDS307S, so a change there moves the loop or a phase of the converter link, the
clock for the ADC or the pixel clock here, and the scope shows no lock, wrong samples or a bad
picture. The same for PLL0 of the board of the HDS2202 models, whose table stands here (TABLE_2202).
Reads the files, writes nothing. Usage: link_pll_test.py (from anywhere, no argument).
Exit 0 = equal, 1 = a difference, 2 = usage."""
import os
import re
import sys

ROOT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../../..")
sys.path.insert(0, os.path.join(ROOT, "fpga"))
from boards.hds2102_ls.clock_params import PLL0_PARAMS, PLL3_PARAMS  # noqa: E402
from boards.lvds_pads_2202.clock_params import PLL0_PARAMS as PLL0_PARAMS_2202  # noqa: E402

PAGE = "docs/developer/50-lvds-board.md"
COLUMNS = " | HDS307S original | HDS307S ours | LVDS original | LVDS ours |"
# first cell of the head of each table -> the parameters it is held against, and whether the table
# states the outputs only
TABLES = (("Setting", "PLL0", PLL0_PARAMS, False), ("Output", "PLL3", PLL3_PARAMS, True))

COLUMNS_2202 = " | HDS2102 board | HDS2202 board |"
# an output is divider / coarse phase / fine phase; FIN is a GUESS from the clock plan, in no image.
# Only the last column is tested; the one before it states what the hardware of the HDS2102 runs, with
# outputs 1 and 4 that our design leaves off
TABLE_2202 = """
| Setting | HDS2102 board | HDS2202 board |
|---|---|---|
| `FIN` MHz | 250 | 500 |
| `REFCLK_DIV` `FBCLK_DIV` | 1 1 | 2 2 |
| `FEEDBK_PATH` | CLKC0_EXT | CLKC0_EXT |
| `CLKC0` | 4 / 3 / 0 | 2 / 1 / 0 |
| `CLKC1` | 8 / 7 / 0 | 4 / 3 / 4 |
| `CLKC2` | 4 / 3 / 0 | 8 / 7 / 0 |
| `CLKC3` | 8 / 7 / 0 | off |
| `CLKC4` | 16 / 15 / 0 | off |
| `ICP_CURRENT` `KVCO` | 13 4 | 13 4 |
| `GMC_GAIN` `GMC_TEST` | 6 15 | 6 15 |
| `LPF_CAPACITOR` `LPF_RESISTOR` | 1 2 | 1 2 |
| `FREQ_LOCK_ACCURACY` | 2 | 2 |
| `DPHASE_SOURCE` `PLLRST_ENA` | ENABLE ENABLE | ENABLE ENABLE |
| `STDBY_ENABLE` `SYNC_ENABLE` | DISABLE DISABLE | DISABLE DISABLE |

"""


def table_params(text, first_cell, columns=COLUMNS):
    """the parameters that the last column of the table states, an output that is off as its enable"""
    rows = text.split("| " + first_cell + columns + "\n", 1)[1].split("\n\n", 1)[0].splitlines()[1:]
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


def differences(pll, said, used):
    """one line per parameter that the table and the parameter set do not state alike"""
    return ["%s %s: the table says %s, clock_params.py %s" % (pll, name, said.get(name), used.get(name))
            for name in sorted(said.keys() | used.keys()) if said.get(name) != used.get(name)]


def main():
    if len(sys.argv) > 1:
        print(__doc__)
        return 2
    with open(os.path.join(ROOT, PAGE), encoding="utf-8") as page:
        text = page.read()
    pairs = [(pll, table_params(text, first_cell), file_params(pll_params, outputs_only))
             for first_cell, pll, pll_params, outputs_only in TABLES]
    said = table_params(TABLE_2202, "Setting", COLUMNS_2202)
    pairs.append(("HDS2202 PLL0", said, file_params(PLL0_PARAMS_2202, False)))
    wrong = [line for pair in pairs for line in differences(*pair)]
    # the damage: a divider of the other board must be found, and nothing else
    damaged = differences("damaged", said, file_params(dict(PLL0_PARAMS_2202, REFCLK_DIV=1), False))
    if len(damaged) != 1 + len(differences("", *pairs[-1][1:])):
        wrong.append("the damage REFCLK_DIV 1 gives %d differences: %s" % (len(damaged), damaged))
    count = sum(len(used) for _, _, used in pairs)
    print("".join(line + "\n" for line in wrong), end="")
    print("LINK_PLL_TEST %s %d parameters" % ("FAIL" if wrong else "PASS", count))
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
