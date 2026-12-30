#!/usr/bin/env python3
"""Builds a release: REOWON.UPP, Scope.upp and manifest.json from one committed tree.

  release_pack.py OUT_DIR BUNDLE [CHECKED]

OUT_DIR   a new directory; gets the three files only after every check passed
BUNDLE    the directory of an FPGA image build: fpga.bin and stamp.txt; for another board than the HDS307S also fpga.pads (image_pads.sh),
          unless fpga-images.pads of toolchain/flash has the record of this image
CHECKED   a directory with release/hds307s-fw and boot/hds307s-boot, the ELF files whose size, stack and tests were checked (the
          artifact `firmware` of check.yml): the app and the bootloader built here have to be the same bytes
Last line: VERDICT release BUILT | VERDICT release FAIL: <reason>. Exit 0 = BUILT, 1 = FAIL, 2 = wrong usage.

REOWON.UPP (update_file.py) holds five parts: bootloader and app, built here from the checked-out commit; the FPGA image of BUNDLE; the RAM loader
and the restore image, which are the files loader_image.bin and <board>-fpga-restore.bin of toolchain/flash and not built here. A .pin file
holds the sha256 of its image, and the words `no scope run` behind it as long as that image has not run on a scope: then the build says so in a line NOTE.
The environment variable HDS_BOARD (default hds307s) names the board of the release; the file and manifest.json carry its name (board_tags.py).
Scope.upp is the same RAM loader as an update of the original bootloader (upp.py), with the start code of loader_start.py in front.
manifest.json names the version (that of mcu/Cargo.toml), the commit, the compiler and the tools, and length and sha256 of each part and of both files.
Refused, each with its own message: an uncommitted tree, an FPGA image of another board, a board without a restore image, an FPGA or restore image
of another board than the HDS307S without the record that its pads were compared with the original image (package.check_pad_record), an app compiled for another register map than the FPGA image, a loader or restore image
that is not the one of its .pin, a part that holds a path of the build host, an app or a bootloader that is not the one of CHECKED."""
import hashlib
import json
import os
import re
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "flash"))
import board_tags  # noqa: E402
import boot_own_images  # noqa: E402
import loader_start  # noqa: E402
import package  # noqa: E402
import update_file  # noqa: E402
import upp  # noqa: E402
from flashmap import APP_BASE  # noqa: E402

TOOLCHAIN = os.path.dirname(HERE)
FLASH = os.path.join(TOOLCHAIN, "flash")           # .bin and .pin of each pinned_file
NO_SCOPE_RUN = "no scope run"                      # behind the sha256 in a .pin file
FILE = "REOWON.UPP"
LOADER_PACKAGE = "Scope.upp"                       # the one name the original bootloader looks for
BUILD_FAULTS = (AssertionError, OSError, ValueError, subprocess.CalledProcessError, package.BuildError, boot_own_images.Refused)


class ReleaseError(Exception):
    pass


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check_clean():
    status = boot_own_images.git("status", "--porcelain", "--", ".")
    if status:
        raise ReleaseError("uncommitted tree, the build ids would name no commit: " + status.splitlines()[0])


def pinned_file(name):
    """The file name of the pinned image `name` without .bin or .pin: one loader for every board, a restore image of its own for each."""
    return "loader_image" if name == "loader" else board_tags.FPGA_BOARD + "-fpga-restore"


def read_pin(name, directory=FLASH):
    """(sha256, True when that image has run on a scope) of the .pin file of `name`."""
    path = os.path.join(directory, pinned_file(name)) + ".pin"
    try:
        with open(path, encoding="ascii") as f:
            pin = re.fullmatch(f"([0-9a-f]{{64}})( {NO_SCOPE_RUN})?", f.read().strip())
    except OSError as e:
        raise ReleaseError(f"no pinned {name} image: {e.filename}: {e.strerror}") from None
    if not pin:
        raise ReleaseError(f"{path} is damaged: wanted one sha256, and behind it nothing or `{NO_SCOPE_RUN}`")
    return pin.group(1), pin.group(2) is None


def pinned_image(name, directory=FLASH):
    """The bytes of the .bin file of `name`; refused unless they are the ones of its .pin file."""
    pinned, _ran = read_pin(name, directory)
    try:
        with open(os.path.join(directory, pinned_file(name)) + ".bin", "rb") as f:
            image = f.read()
    except OSError as e:
        raise ReleaseError(f"no pinned {name} image: {e.filename}: {e.strerror}") from None
    if sha(image) != pinned:
        raise ReleaseError(f"the {name} image has sha256 {sha(image)[:12]}, its pin names {pinned[:12]}: not the pinned one")
    return image


def restore_image(directory=FLASH):
    """The bytes of the restore image of the board this tree is built for."""
    path = os.path.join(directory, pinned_file("restore") + ".bin")
    if not os.path.exists(path):
        raise ReleaseError(f"there is no restore image for the board {board_tags.FPGA_BOARD} ({path}): without it a scope with a damaged FPGA image "
                           "cannot start again, so no release file is made for this board")
    image = pinned_image("restore", directory)
    try:
        package.check_bitstream(image, package.SLOT_B_LENGTH, "slot B")
        package.check_pad_record(path, image, "restore")
    except (AssertionError, package.BuildError) as e:
        raise ReleaseError(f"restore image: {e}") from None
    return image


def tools(bundle):
    """{tool: version}: the pin files, for nextpnr the stamp of the image, for Rust the compiler."""
    pins = {}
    for name in ("amaranth", "yosys", "prjeagle"):
        with open(os.path.join(TOOLCHAIN, name + "_pin.txt")) as f:
            lines = [line.strip() for line in f if line.strip() and not line.startswith("#")]
        pins[name] = next((line[len("commit="):] for line in lines if line.startswith("commit=")), lines[-1])
    pins["nextpnr"] = package.stamp_word(os.path.join(bundle, "fpga.bin"), "fork", r"\w+")
    rustc = [boot_own_images.cargo_bin("rustc"), "-V"]
    pins["rustc"] = subprocess.run(rustc, cwd=boot_own_images.MCU, capture_output=True, text=True, check=True).stdout.strip()
    return pins


def parts_of(pack):
    """{name: bytes} of the five parts of an update_file.Package."""
    return {"loader": pack.loader, "bootloader": pack.bootloader, "app": pack.app, "fpga": pack.fpga.image, "restore": pack.restore}


def check_no_host_path(parts):
    for name, data in parts.items():
        for path in ("/home/", boot_own_images.ROOT):
            if path.encode() in data:
                raise ReleaseError(f"part {name} holds the path {path} of the build host")


def check_same(images, checked, work):
    """The raw images of the ELF files in `checked` are the built ones. The ELF files may differ: their debug data names the target directory."""
    os.makedirs(work)
    for name, elf in (("bootloader", "boot/hds307s-boot"), ("app", "release/hds307s-fw")):
        try:
            image = boot_own_images.raw_binary(os.path.join(checked, elf), work, name)
        except BUILD_FAULTS as e:
            raise ReleaseError(f"no checked {name}: {e}") from e
        built = images[name + ".bin"]
        if image != built:
            raise ReleaseError(f"the {name} built here (sha256 {sha(built)[:12]}, {len(built)} B) is not the checked one ({sha(image)[:12]}, {len(image)} B)")


def build_parts(work, bundle, loader, restore, checked=None):
    """(update_file.Package, facts of the manifest), built in the new directory `work`."""
    commit = boot_own_images.git("rev-parse", "HEAD")
    try:
        built, images = boot_own_images.build(os.path.join(work, "own"))
        # the ELF where cargo put it: the register constants of its build lie beside it, not beside its copy in the build directory
        fpga = package.fpga_of(bundle, os.path.join(boot_own_images.TARGET, "release", "hds307s-fw"))
        facts = {"commit": commit, "board": board_tags.BOARD, "app_build": built["app_build"], "fpga": {"id": "%04x" % fpga.image_id, "map_rev": fpga.map_rev},
                 "tools": tools(bundle)}
    except BUILD_FAULTS as e:
        raise ReleaseError(f"build: {e}") from e
    if checked is not None:
        check_same(images, checked, os.path.join(work, "checked"))
    check_clean()
    if built["commit"] != commit or boot_own_images.git("rev-parse", "HEAD") != commit:
        raise ReleaseError("HEAD moved during the build")
    # the header has room for 40 digits; manifest.json has the whole id of a SHA-256 repository
    pack = update_file.Package(commit[:40], APP_BASE, loader, images["bootloader.bin"], images["app.bin"], fpga, restore, board_tags.BOARD)
    check_no_host_path(parts_of(pack))
    return pack, facts


def loader_package(loader):
    """The bytes of Scope.upp with the image `loader`."""
    try:
        return upp.encode(upp.stock_package(loader_start.app_section(loader)))
    except ValueError as e:
        raise ReleaseError(f"{LOADER_PACKAGE}: {e}") from None


def write_release(out, pack, facts):
    """OUT must not exist; REOWON.UPP and Scope.upp of `pack` and manifest.json (`facts`, then length + sha256 of each part and of both files)."""
    blob = update_file.build(pack)
    if update_file.parse(blob) != pack:
        raise ReleaseError(f"{FILE} does not read back")
    scope = loader_package(pack.loader)
    measure = lambda data: {"length": len(data), "sha256": sha(data)}
    manifest = {**facts, "parts": {name: measure(data) for name, data in parts_of(pack).items()}, "file": {"name": FILE, **measure(blob)},
                "loader_package": {"name": LOADER_PACKAGE, **measure(scope)}}
    os.makedirs(out)
    for name, data in ((FILE, blob), (LOADER_PACKAGE, scope)):
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)
    with open(os.path.join(out, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=1)
    return manifest


def release(out, bundle, checked=None, images=FLASH):
    if os.path.lexists(out):
        raise ReleaseError(f"{out} exists already")
    check_clean()
    loader, restore = pinned_image("loader", images), restore_image(images)
    for name in ("loader", "restore"):
        if not read_pin(name, images)[1]:
            print(f"NOTE the {name} image for the board {board_tags.FPGA_BOARD} has not run on a scope ({pinned_file(name)}.pin)", flush=True)
    work = tempfile.mkdtemp(prefix="release_")
    print("build directory", work, flush=True)
    pack, facts = build_parts(work, bundle, loader, restore, checked)
    return write_release(out, pack, {"version": boot_own_images.APP_VERSION, **facts})


def main(args):
    if len(args) not in (2, 3) or any(a.startswith("-") for a in args):
        print(__doc__, file=sys.stderr)
        return 2
    try:
        manifest = release(*args)
    except ReleaseError as e:
        if os.environ.get("GITHUB_ACTIONS"):   # an annotation: readable without a login, the log is not
            print("::error title=REOWON.UPP::" + str(e).replace("\n", " "))
        print("VERDICT release FAIL: " + str(e))
        return 1
    if len(args) == 3:
        print("bootloader and app are the checked ones")
    print(f"wrote {args[0]}: {FILE} {manifest['file']['length']} B: " + ", ".join(f"{n} {m['length']} B" for n, m in manifest["parts"].items()))
    print(f"wrote {args[0]}: {LOADER_PACKAGE} {manifest['loader_package']['length']} B")
    print("VERDICT release BUILT")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
