# The board the design is built for. Everything that depends on the board (pins, pad settings, pad
# sites, clock parameters, LCD scan) is a constant of one package fpga/boards/<board>/; the design and
# the flow scripts read it as `from boards import BOARD`. The environment variable HDS_BOARD = <board>
# chooses the package (default hds307s); a name without a package ends the program with exit code 1.
# Standard library only.
import importlib
import os
import sys

NAME = os.environ.get("HDS_BOARD") or "hds307s"
_HERE = os.path.dirname(os.path.abspath(__file__))
_BOARDS = sorted(d for d in os.listdir(_HERE) if os.path.isfile(os.path.join(_HERE, d, "__init__.py")))
if NAME not in _BOARDS:
    sys.exit("HDS_BOARD=%s: no such board, fpga/boards has: %s" % (NAME, " ".join(_BOARDS)))
BOARD = importlib.import_module("." + NAME, __name__).BOARD
