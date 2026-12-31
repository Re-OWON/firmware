#!/usr/bin/env python3
"""Builds a release from one committed tree: an update file and an ELF for each board, a starter for each model, and manifest.json.

  release_pack.py [--checked DIR] OUT_DIR BUNDLE...

OUT_DIR   a new directory; gets the files only after every check passed
BUNDLE    the directory of an FPGA image build, one for each board of toolchain/flash/boards.json, in any order: fpga.bin and stamp.txt, which
          names the board; for another board than the HDS307S also fpga.pads (image_pads.sh), unless fpga-images.pads of toolchain/flash has the record
--checked DIR   holds a directory for each board, named as in boards.json, with release/hds307s-fw and boot/hds307s-boot: the ELF files whose size, stack and
          tests were checked. The app and the bootloader built here for that board have to be the same bytes
Last line: VERDICT release BUILT | VERDICT release FAIL: <reason>. Exit 0 = BUILT, 1 = FAIL, 2 = wrong usage.

file_names.py makes the name of each file. An update file (update_file.py) holds five parts. The app is built here from the checked-out commit once for each board
(HDS_BOARD): its register table and its ADC code are those of one board. The bootloader, built here too, and the RAM loader are the same in every file; the
FPGA image of the BUNDLE and the restore image are those of the board. The loader and the restore image are the files
loader_image.bin and <board>-fpga-restore.bin of toolchain/flash and not built here. A .pin file holds the sha256 of its image, and the words `no scope run`
behind it as long as that image has not run on a scope: then the build says so in a line NOTE.
For each board of SCOPE_UPP_BOARDS (upp.py) a release also has a starter for each of its models: the same RAM loader as an update of
the original bootloader, with the start code of loader_start.py in front. The owner copies it to the drive as Scope.upp.
The ELF of the app is the one of --checked, or without it the one built here, whose debug data names folders of this computer.
manifest.json names the version (that of mcu/Cargo.toml), the commit, the compiler and the tools, and in `files` each update file with its board, length and
sha256 and those of its parts; the same way in `loader_packages` the starters, with their `model`, and in `elf_files` the ELF files.
Refused, each with its own message: an uncommitted tree, a board without a BUNDLE or with two, a BUNDLE for a board that BOARDS does not list, a board of SCOPE_UPP_BOARDS
on whose scopes the loader never ran, a board without a restore image, an FPGA or restore image of another board than the HDS307S without the record that its pads were compared with the original image
(package.check_pad_record), an app compiled for another register map than the FPGA image, an app without exactly one mark of its
board or with the mark of another one (package.check_app_board), a bootloader that differs between two boards, a loader or restore image that is not the one of its .pin, a part that
holds a path of the build host, an app or a bootloader that is not the one of --checked for its board, a board without a directory there."""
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
import file_names  # noqa: E402
import loader_start  # noqa: E402
import package  # noqa: E402
import update_file  # noqa: E402
import upp  # noqa: E402
from flashmap import APP_BASE  # noqa: E402

TOOLCHAIN = os.path.dirname(HERE)
FLASH = os.path.join(TOOLCHAIN, "flash")           # .bin and .pin of each pinned image
LOADER_FILE = "loader_image"                       # the pinned loader, one for every board
CHECKED_APP = "release/hds307s-fw"                 # the ELF of the app in the directory of a board in --checked
NO_SCOPE_RUN = "no scope run"                      # behind the sha256 in a .pin file
BUILD_FAULTS = (AssertionError, OSError, ValueError, subprocess.CalledProcessError, package.BuildError, boot_own_images.Refused)


class ReleaseError(Exception):
    pass


def sha(data):
    return hashlib.sha256(data).hexdigest()


def check_clean():
    status = boot_own_images.git("status", "--porcelain", "--", ".")
    if status:
        raise ReleaseError("uncommitted tree, the build ids would name no commit: " + status.splitlines()[0])


def restore_file(board):
    """The file name of the pinned restore image of `board` (a name of boards.json), without .bin or .pin."""
    return board + "-fpga-restore"


def read_pin(name, directory=FLASH):
    """(sha256, True when that image has run on a scope) of the .pin file of the image `name`."""
    path = os.path.join(directory, name) + ".pin"
    try:
        with open(path, encoding="ascii") as f:
            pin = re.fullmatch(f"([0-9a-f]{{64}})( {NO_SCOPE_RUN})?", f.read().strip())
    except OSError as e:
        raise ReleaseError(f"no pinned image {name}: {e.filename}: {e.strerror}") from None
    if not pin:
        raise ReleaseError(f"{path} is damaged: wanted one sha256, and behind it nothing or `{NO_SCOPE_RUN}`")
    return pin.group(1), pin.group(2) is None


def pinned_image(name, directory=FLASH):
    """The bytes of the .bin file of `name`; refused unless they are the ones of its .pin file."""
    pinned, _ran = read_pin(name, directory)
    try:
        with open(os.path.join(directory, name) + ".bin", "rb") as f:
            image = f.read()
    except OSError as e:
        raise ReleaseError(f"no pinned image {name}: {e.filename}: {e.strerror}") from None
    if sha(image) != pinned:
        raise ReleaseError(f"the image {name} has sha256 {sha(image)[:12]}, its pin names {pinned[:12]}: not the pinned one")
    return image


def restore_image(board, directory=FLASH):
    """The bytes of the restore image of `board`."""
    name = restore_file(board)
    path = os.path.join(directory, name + ".bin")
    if not os.path.exists(path):
        raise ReleaseError(f"there is no restore image for the board {board} ({path}): without it a scope with a damaged FPGA image "
                           "cannot start again, so no release is made")
    image = pinned_image(name, directory)
    try:
        package.check_bitstream(image, package.SLOT_B_LENGTH, "slot B")
        package.check_pad_record(path, image, "restore", board)
    except (AssertionError, package.BuildError) as e:
        raise ReleaseError(f"restore image {name}: {e}") from None
    return image


def bundles_by_board(bundles):
    """{board: BUNDLE}, in the order of boards.json: exactly one for each board, told apart by their stamp.txt."""
    found, boards = {}, board_tags.BOARDS
    for bundle in bundles:
        try:
            board = package.stamp_board(os.path.join(bundle, "fpga.bin")) or "hds307s"
        except BUILD_FAULTS as e:
            raise ReleaseError(f"{bundle}: {e}") from None
        if board not in boards:
            raise ReleaseError(f"{bundle} is for the board {board}, which boards.json does not list")
        if board in found:
            raise ReleaseError(f"two FPGA images for the board {board}: {found[board]} and {bundle}")
        found[board] = bundle
    missing = [board for board in boards if board not in found]
    if missing:
        raise ReleaseError(f"no FPGA image for the board {', '.join(missing)}: a release serves every board")
    return {board: found[board] for board in boards}


def tools():
    """{tool: version}: the pin files, for Rust the compiler. The nextpnr of an image is in its stamp."""
    pins = {}
    for name in ("amaranth", "yosys", "prjeagle"):
        with open(os.path.join(TOOLCHAIN, name + "_pin.txt")) as f:
            lines = [line.strip() for line in f if line.strip() and not line.startswith("#")]
        pins[name] = next((line[len("commit="):] for line in lines if line.startswith("commit=")), lines[-1])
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
    for name, elf in (("bootloader", "boot/hds307s-boot"), ("app", CHECKED_APP)):
        try:
            image = boot_own_images.raw_binary(os.path.join(checked, elf), work, name)
        except BUILD_FAULTS as e:
            raise ReleaseError(f"no checked {name}: {e}") from e
        built = images[name + ".bin"]
        if image != built:
            raise ReleaseError(f"the {name} built here (sha256 {sha(built)[:12]}, {len(built)} B) is not the checked one ({sha(image)[:12]}, {len(image)} B)")


def build_board(work, board, bundle):
    """(manifest of the build, its images, the FPGA image of `bundle`) for one board, in a new directory in `work`."""
    built, images = boot_own_images.build(os.path.join(work, board), board)
    # the ELF where cargo put it, before the build for the next board: the register table of its build lies beside it, not beside its copy in `work`
    fpga = package.fpga_of(bundle, os.path.join(boot_own_images.TARGET, "release", "hds307s-fw"), board)
    package.check_app_board(images["app.bin"], board)
    return built, images, fpga


def app_elf(work, board, checked=None):
    """The ELF of the app for `board` that a release holds, after build_packs()."""
    with open(os.path.join(work, board, "app.elf") if checked is None else os.path.join(checked, board, CHECKED_APP), "rb") as f:
        return f.read()


def build_packs(work, bundles, loader, restores, checked=None):
    """({board: update_file.Package}, facts of the manifest); bootloader and app are built once for each board, in the new directory `work`."""
    commit = boot_own_images.git("rev-parse", "HEAD")
    builds = {}
    for board, bundle in bundles.items():
        try:
            builds[board] = build_board(work, board, bundle)
        except BUILD_FAULTS as e:
            raise ReleaseError(f"build for the board {board}: {e}") from e
        if checked is not None:
            check_same(builds[board][1], os.path.join(checked, board), os.path.join(work, "checked", board))
    if len({images["bootloader.bin"] for _built, images, _fpga in builds.values()}) != 1:
        raise ReleaseError("the bootloader differs between the boards: a release has one bootloader for every board")
    try:
        app_build, = {built["app_build"] for built, _images, _fpga in builds.values()}
        facts = {"commit": commit, "app_build": app_build, "tools": tools()}
    except BUILD_FAULTS as e:
        raise ReleaseError(f"build: {e}") from e
    check_clean()
    if any(built["commit"] != commit for built, _images, _fpga in builds.values()) or boot_own_images.git("rev-parse", "HEAD") != commit:
        raise ReleaseError("HEAD moved during the build")
    # the header has room for 40 digits; manifest.json has the whole id of a SHA-256 repository
    packs = {board: update_file.Package(commit[:40], APP_BASE, loader, images["bootloader.bin"], images["app.bin"], fpga, restores[board], board)
             for board, (_built, images, fpga) in builds.items()}
    for pack in packs.values():
        check_no_host_path(parts_of(pack))
    return packs, facts


def loader_packages(loader):
    """{model: (board, bytes)} of every starter a release holds with the image `loader`: one for each model of a board of SCOPE_UPP_BOARDS."""
    try:
        models = board_tags.models()
        return {models[tag]: (board, upp.encode(plain)) for board in upp.scope_upp_boards()
                for tag, plain in upp.board_packages(loader_start.app_section(loader), board).items()}
    except ValueError as e:
        raise ReleaseError(f"Scope.upp: {e}") from None


def loader_entries(updates, app_build):
    """The list `loader_packages` of manifest.json for what loader_packages() gives."""
    return [{"name": file_names.starter_name(board, model, app_build), "model": model, "board": board, **measure(blob)} for model, (board, blob) in updates.items()]


def measure(data):
    return {"length": len(data), "sha256": sha(data)}


def write_release(out, packs, elfs, updates, facts, nextpnr):
    """OUT must not exist; the update file of each of `packs`, the files `updates` of loader_packages(), the ELF files `elfs` ({board: bytes}) and
    manifest.json (`facts`, then the measures of what was written). `nextpnr`: {board: the version that made its FPGA image}."""
    app_build, blobs, files = facts["app_build"], {}, []
    for board, pack in packs.items():
        name, blob = file_names.update_name(board, app_build), update_file.build(pack)
        if update_file.parse(blob) != pack:
            raise ReleaseError(f"{name} does not read back")
        blobs[name] = blob
        files.append({"name": name, "board": board, **measure(blob),
                      "fpga": {"id": "%04x" % pack.fpga.image_id, "map_rev": pack.fpga.map_rev, "nextpnr": nextpnr[board]},
                      "parts": {part: measure(data) for part, data in parts_of(pack).items()}})
    starters = loader_entries(updates, app_build)
    elf_files = [{"name": file_names.elf_name(board, app_build), "board": board, **measure(elf)} for board, elf in elfs.items()]
    blobs.update((row["name"], updates[row["model"]][1]) for row in starters)
    blobs.update((row["name"], elfs[row["board"]]) for row in elf_files)
    manifest = {**facts, "files": files, "loader_packages": starters, "elf_files": elf_files}
    os.makedirs(out)
    for name, data in blobs.items():
        with open(os.path.join(out, name), "wb") as f:
            f.write(data)
    with open(os.path.join(out, "manifest.json"), "w") as f:
        json.dump(manifest, f, indent=1)
    return manifest


def release(out, bundles, checked=None, images=FLASH):
    if os.path.lexists(out):
        raise ReleaseError(f"{out} exists already")
    check_clean()
    bundles = bundles_by_board(bundles)
    loader, restores = pinned_image(LOADER_FILE, images), {board: restore_image(board, images) for board in bundles}
    updates = loader_packages(loader)
    for name in (LOADER_FILE, *map(restore_file, bundles)):
        if not read_pin(name, images)[1]:
            print(f"NOTE the image {name} has not run on a scope ({name}.pin)", flush=True)
    work = tempfile.mkdtemp(prefix="release_")
    print("build directory", work, flush=True)
    packs, facts = build_packs(work, bundles, loader, restores, checked)
    nextpnr = {board: package.stamp_word(os.path.join(bundle, "fpga.bin"), "fork", r"\w+") for board, bundle in bundles.items()}
    elfs = {board: app_elf(work, board, checked) for board in packs}
    return write_release(out, packs, elfs, updates, {"version": boot_own_images.APP_VERSION, **facts}, nextpnr)


def main(args):
    checked = None
    if args[:1] == ["--checked"]:
        checked, args = (args + [""])[1], args[2:]
    if len(args) < 2 or checked == "" or any(a.startswith("-") for a in args):
        print(__doc__, file=sys.stderr)
        return 2
    try:
        manifest = release(args[0], args[1:], checked)
    except (ReleaseError, board_tags.BoardError) as e:
        if os.environ.get("GITHUB_ACTIONS"):   # an annotation: readable without a login, the log is not
            print("::error title=Release::" + str(e).replace("\n", " "))
        print("VERDICT release FAIL: " + str(e))
        return 1
    if checked is not None:
        print("bootloader and app of each board are the checked ones")
    for file in manifest["files"]:
        print(f"wrote {args[0]}: {file['name']} {file['length']} B: " + ", ".join(f"{n} {m['length']} B" for n, m in file["parts"].items()))
    for file in manifest["loader_packages"] + manifest["elf_files"]:
        print(f"wrote {args[0]}: {file['name']} {file['length']} B")
    print("VERDICT release BUILT")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
