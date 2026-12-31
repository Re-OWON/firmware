#!/usr/bin/env python3
"""The boards of a release as the job lists of check.yml: two lines for GITHUB_OUTPUT.

  python3 -I toolchain/ci/board_jobs.py SEEDS      SEEDS = the input of a run by hand, a JSON list like [4, 7]; empty = none

Reads toolchain/flash/boards.json (board_tags.py beside it) and toolchain/package/image.pin, the recipes of the FPGA images. Writes nothing.
  boards=[{"board", "name"}, ..]                      board = HDS_BOARD, name = the board as a release names it
  images=[{"board", "name", "seed", "verilog"}, ..]   seed = that of a run by hand, "" = the one of the recipe; verilog = the store of
                                                      the job `verilog`, "" = it has nothing for this board, and pnr.sh makes it
Exit: 0 = printed, 1 = a board without a recipe or seeds that are none (stderr), 2 = usage."""
import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(HERE, "..", "flash"))
import board_tags  # noqa: E402

RECIPES = os.path.join(HERE, "..", "package", "image.pin")
# The board of the plain keys of image.pin: the store of emit_store.py holds its chip alone. It is also the one whose image needs no
# pad record (package.check_pad_record), so the one that a run by hand can build with another seed.
PLAIN_BOARD = board_tags.fpga_board(board_tags.UNNAMED_BOARD)
VERILOG = "/tmp/verilog"


def seeds_of(text):
    """The seeds of a run by hand; [] = none given."""
    if not text:
        return []
    try:
        seeds = json.loads(text)
    except ValueError:
        seeds = None
    if not isinstance(seeds, list) or not seeds or not all(type(s) is int and s >= 0 for s in seeds) or len(set(seeds)) != len(seeds):
        sys.exit("board_jobs: the seeds have to be a JSON list of different numbers, for example [4, 7], and not " + text)
    return seeds


def job_lists(seeds, recipes=RECIPES):
    """(boards, images) of a run with these seeds."""
    with open(recipes, encoding="utf-8") as f:
        keys = set(re.findall(r"(?m)^([\w.]+)=.", f.read()))
    boards = [{"board": board_tags.fpga_board(name), "name": name} for name in board_tags.release_files()]
    images = []
    for row in boards:
        plain = row["board"] == PLAIN_BOARD
        missing = [k for k in ("image_kind", "build", "seed") if ("" if plain else row["board"] + ".") + k not in keys]
        if missing:
            sys.exit(f"board_jobs: a release has a file for the board {row['board']}, and image.pin has no {' and no '.join(missing)} for its FPGA image")
        images += [{**row, "seed": str(seed), "verilog": VERILOG if plain else ""} for seed in (plain and seeds or [""])]
    return boards, images


def main(args):
    if len(args) != 1 or args[0].startswith("-"):
        print(__doc__.splitlines()[2].strip(), file=sys.stderr)
        return 2
    for name, rows in zip(("boards", "images"), job_lists(seeds_of(args[0]))):
        print(f"{name}={json.dumps(rows)}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
