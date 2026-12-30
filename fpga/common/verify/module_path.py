"""Path of a design module by its file name. Two packages of fpga/ may hold a module of the same
name (chip.py): the one of the bench's own package is meant, else the file must be in one package.
    python3 -I fpga/common/verify/module_path.py FPGA BENCH FILE
FPGA = the directory of the packages (a source copy or the tree), BENCH = the directory or the damage
table that names the FILE; its package is <package> in fpga/<package>/verify/. FILE with a package
(<package>/chip.py) is taken as it is. Prints the path; exit 1 = no such file, or two."""
import glob
import os
import re
import sys


def module_path(fpga, bench, file):
    """the path of module `file` below `fpga`; FileNotFoundError when no package or two hold it"""
    own = re.search(r"(?:^|/)fpga/([^/]+)/verify(?:/|$)", bench)
    if own and os.path.isfile(os.path.join(fpga, own[1], file)):
        return os.path.join(fpga, own[1], file)
    found = sorted(glob.glob(os.path.join(glob.escape(fpga), file if "/" in file else "*/" + file)))
    if len(found) != 1:
        raise FileNotFoundError(f"{file}: " + (f"in two packages: {' '.join(found)}" if found else f"in no package of {fpga}"))
    return found[0]


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    try:
        print(module_path(*sys.argv[1:]))
    except FileNotFoundError as error:
        sys.exit(str(error))
