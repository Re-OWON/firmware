# The emitted Verilog of the undamaged design, made once and handed on to every check and to place
# and route (cwd = fpga/; make needs Amaranth, check does not):
#   python -m scope.emit_store make STORE     STORE is new: every target of targets(), one emit each
#   python3 -I scope/emit_store.py check STORE
# With HDS_VERILOG=STORE (absolute), emit.py copies its output from there when the package it runs
# from and its board (HDS_BOARD) are those of the store; a changed copy of the package (a damage run)
# is emitted.
# Exit: 0 = made / good, 1 = an emit failed / STORE is of other sources or a file differs, 2 = usage.
import glob, hashlib, os, re, shutil, subprocess, sys

PACKAGE = os.path.dirname(os.path.abspath(__file__))
FPGA = os.path.dirname(PACKAGE)
PINS = os.path.join(FPGA, "..", "toolchain")
sys.path.insert(0, FPGA)
from boards import NAME as BOARD_NAME  # noqa: E402

SUMS, SOURCE = "SHA256SUMS", "source.sha256"
# HDS_BUILD of fpga/scope/verify/chip/verify.sh
CHECK_BUILD = "C0DE"


def file_sum(path):
    with open(path, "rb") as f:
        return hashlib.sha256(f.read()).hexdigest()


def source_sum():
    """sha256 over the names and contents of what emit.py is made of (this package, common and
    boards with their pins.csv), the Amaranth pin and the name of the board"""
    files = {"amaranth_pin.txt": os.path.join(PINS, "amaranth_pin.txt")}
    for pattern in ("scope/*.py", "common/*.py", "boards/*.py", "boards/*/*.py", "boards/*/pins.csv"):
        for path in glob.glob(os.path.join(glob.escape(FPGA), pattern)):
            files[os.path.relpath(path, FPGA)] = path
    text = "".join("%s  %s\n" % (file_sum(files[n]), n) for n in sorted(files))
    return hashlib.sha256((text + "board %s\n" % BOARD_NAME).encode()).hexdigest()


def key(blk, spec=None):
    """the folder of a target of this board in the store; spec = the image (top.ImageSpec) of top and
    chip"""
    return "-".join([BOARD_NAME, blk] + ([] if spec is None else [spec.kind, "%04x" % spec.build]))


def listed(store):
    """name -> sum of the files of the store"""
    with open(os.path.join(store, SUMS)) as f:
        return {name: digest for digest, name in (line.rstrip("\n").split("  ", 1) for line in f)}


def fault(store):
    """why the store is not the Verilog of this package, or None"""
    try:
        sums = listed(store)
        bad = [n for n in sorted(sums) if file_sum(os.path.join(store, n)) != sums[n]]
        if bad or SOURCE not in sums:
            return "differs from its %s: %s" % (SUMS, " ".join(bad) or SOURCE)
        with open(os.path.join(store, SOURCE)) as f:
            if f.read().strip() != source_sum():
                return "was made of other sources"
    except (OSError, ValueError) as e:
        return "is not readable: %s" % e
    return None


def take(store, target, out):
    """copy the files of `target` to `out`; False: this package is a changed copy, emit it. A store
    that lacks the target or holds a changed file ends the emit"""
    try:
        with open(os.path.join(store, SOURCE)) as f:
            if f.read().strip() != source_sum():
                return False
        files = {n: s for n, s in listed(store).items() if os.path.dirname(n) == target}
        if not files:
            sys.exit("emit FAILED: %s has no %s (targets() of emit_store.py)" % (store, target))
        for name, digest in files.items():
            if file_sum(os.path.join(store, name)) != digest:
                sys.exit("emit FAILED: %s/%s differs from its %s" % (store, name, SUMS))
        os.makedirs(out, exist_ok=True)
        for name in files:
            shutil.copyfile(os.path.join(store, name), os.path.join(out, os.path.basename(name)))
    except OSError as e:
        sys.exit("emit FAILED: HDS_VERILOG: %s" % e)
    return True


def targets():
    """(target, environment) of everything the checks and the image take from emit.py: each block, the
    chip of every image kind of this board with the build word of the checks, the chip of the FPGA image, and the top
    and chip without a build word that fpga/common/verify/emit_sums_tree.sh lists. The restore chip has its own
    emit, which takes nothing from a store"""
    from .emit import classes
    with open(os.path.join(PINS, "package", "image.pin")) as f:
        pin = dict(re.findall(r"(?m)^(\w+)=(.*)$", f.read()))
    images = [(kind, CHECK_BUILD) for kind in classes()["chip"].KINDS]
    images += [(pin["image_kind"], pin["build"]), (pin["image_kind"], "0")]
    return [(b, {}) for b in classes() if b not in ("top", "chip")] + \
        [("chip", {"HDS_IMAGE": kind, "HDS_BUILD": build}) for kind, build in images] + \
        [("top", {"HDS_IMAGE": pin["image_kind"]})]


def make(store):
    from .emit import image_spec
    os.makedirs(store)
    env = {k: v for k, v in os.environ.items() if k not in ("HDS_VERILOG", "HDS_IMAGE", "HDS_BUILD")}
    names = []
    for blk, image in targets():
        folder = key(blk, image_spec(image) if image else None)
        done = subprocess.run([sys.executable, "-m", "scope.emit", blk, os.path.join(store, folder)],
                              cwd=FPGA, env=dict(env, **image))
        if done.returncode:
            sys.exit("emit_store: %s FAILED" % folder)
        names += [folder + "/" + n for n in sorted(os.listdir(os.path.join(store, folder)))]
    with open(os.path.join(store, SOURCE), "w") as f:
        f.write(source_sum() + "\n")
    with open(os.path.join(store, SUMS), "w") as f:
        f.writelines("%s  %s\n" % (file_sum(os.path.join(store, n)), n) for n in names + [SOURCE])
    print("EMIT_STORE made %d files, source %s" % (len(names), source_sum()[:12]))


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("make", "check") or not os.path.isabs(sys.argv[2]):
        sys.exit(print("usage: emit_store.py make|check STORE (an absolute path)", file=sys.stderr) or 2)
    if sys.argv[1] == "make":
        make(sys.argv[2])
    else:
        why = fault(sys.argv[2])
        if why:
            sys.exit("emit_store: %s %s" % (sys.argv[2], why))
        print("EMIT_STORE OK")
