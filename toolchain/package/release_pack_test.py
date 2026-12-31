#!/usr/bin/env python3
"""Host test of release_pack.py: a release is written from what the build gives, and each refusal comes with its own message, before OUT_DIR exists.

Only git, cargo, rustc, objcopy and the two readers of the register map are stubbed (no firmware build); a bundle is an fpga.bin with its stamp.txt.
The test of the comparison with the original files takes its helpers (noise, plant, fails, good, pack_of) from here.
Run: python3 -I toolchain/package/release_pack_test.py (no argument). Last line: VERDICT release_pack PASS|FAIL; exit 0 = PASS, 1 = FAIL."""
import contextlib
import io
import json
import os
import random
import struct
import sys
import tempfile
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import release_pack  # noqa: E402
import board_tags  # noqa: E402  (release_pack.py puts ../flash on the path)
import boot_own_images  # noqa: E402
import loader_start  # noqa: E402
import package  # noqa: E402
import update_file  # noqa: E402
import upp  # noqa: E402

BOARDS = ("hds307s", "hds2102_ls", "hds2202_ls")   # the packages of fpga/boards/ of the three boards
CODES = dict(zip(BOARDS, (0, 1, 2)))               # BOARD.code of each
HDS2102 = "hds2102_ls-fpga-restore"
HEAD = "c" * 64                                    # the id of a commit in a SHA-256 repository
rng = random.Random(1224)
noise = lambda n: bytes(rng.randrange(256) for _ in range(n))


def plant(content, offset, run):
    return content[:offset] + run + content[offset + len(run):]


def good():
    return {"loader": noise(9000), "bootloader": noise(4000), "app": app_for(noise(9000), "hds307s"), "fpga": noise(5000), "restore": noise(5000)}


def pack_of(parts, board="hds307s"):
    return update_file.Package("c" * 40, release_pack.APP_BASE, parts["loader"], parts["bootloader"], parts["app"],
                               update_file.Fpga(parts["fpga"], 0x1234, 7), parts["restore"], board)


def fails(want, call, *args):
    """True when call raises ReleaseError whose message holds every string of `want`; prints what it got otherwise."""
    try:
        call(*args)
    except release_pack.ReleaseError as e:
        if all(w in str(e) for w in want):
            print("  ok   ", str(e)[:150])
            return True
        print("  WRONG MESSAGE", str(e), "wanted", want)
        return False
    print("  NO FAILURE, wanted", want)
    return False


def app_for(app, board):
    """`app` with the mark of `board` (mcu/fw/src/board_mark.rs)."""
    return plant(app, 0x600, package.app_mark(CODES[board]))


def fake_app(board):
    """An app image boot_own_images.check_images takes: vectors at the app base, the build id of HEAD, for `board`."""
    build_id = (boot_own_images.APP_VERSION + "+" + HEAD[:9]).encode()
    return app_for(plant(boot_own_images.app_image(5000, 1), 0x400, b"\0" + build_id + b"\0"), board)


def release_name(what, extension):
    """The name of a file of the release of HEAD; `what`: its board and kind."""
    return f"reowon-{what}-{boot_own_images.APP_VERSION}-{HEAD[:9]}.{extension}"


def fake_fpga():
    """A bitstream head with the multiboot trigger package.check_bitstream asks for."""
    return plant(plant(noise(2000), 0x20, b"\xCC\x55\xAA\x33"), 0x38, b"\xC3\0\0\x06\0\0\0\1")


class Fixture:
    """What release() reads, in the directory `tmp`: a tree at HEAD, the pinned images, a bundle of each board, and what the compiler gives."""

    def __init__(self, tmp):
        self.checked, package.PAD_RECORDS = None, os.path.join(tmp, "fpga-images.pads")
        self.tmp, self.status, self.heads, self.builds, self.elf_ids = tmp, "", [], 0, (0x1234, 7)     # heads: HEAD at the next questions
        self.board = None                  # the one cargo builds for
        self.apps = {board: fake_app(board) for board in BOARDS}
        self.bootloaders = dict.fromkeys(BOARDS, plant(noise(2000), 0, struct.pack("<II", 0x2000F000, 0x08000201)))
        self.pinned = {"loader_image": noise(3000), **{board + "-fpga-restore": fake_fpga() for board in BOARDS}}
        self.fpga = {board: fake_fpga() for board in BOARDS}
        for name, image in self.pinned.items():
            self.pin(name, image)
        for board in BOARDS:
            os.makedirs(self.path(board))
            self.bundle(board)
        self.bundles = [self.path(board) for board in BOARDS]
        boot_own_images.git, boot_own_images.cargo, boot_own_images.raw_binary = self.git, self.cargo, self.raw_binary
        boot_own_images.cargo_bin = lambda _name: "echo"             # rustc is asked for its version only
        package.regmap_ids, package.elf_regs = lambda _kind: (0x1234, 7, 1), lambda _elf: self.elf_ids

    def path(self, *names):
        return os.path.join(self.tmp, *names)

    def pin(self, name, image, pinned=None):
        with open(self.path(name + ".bin"), "wb") as f:
            f.write(image)
        with open(self.path(name + ".pin"), "w") as f:
            f.write((pinned or release_pack.sha(image)) + "\n")
        board = name.removesuffix("-fpga-restore")
        if board in BOARDS[1:]:
            self.pad_record(name, image, board, "restore")

    def pad_record(self, name, image, board="hds2102_ls", kind="product"):
        """The record of image_pads.sh beside the image `name` of another board than the HDS307S, which has none."""
        with open(self.path(name + ".pads"), "w") as f:
            f.write(f"board={board}\nimage={kind}\nimage_sha256={release_pack.sha(image)}\n")

    def bundle(self, board, kind="product", stamped=True):
        """The files of the bundle of `board`; stamped=False: a stamp from before the word `board=`."""
        with open(self.path(board, "fpga.bin"), "wb") as f:
            f.write(self.fpga[board])
        with open(self.path(board, "stamp.txt"), "w") as f:
            f.write(f"DEVIATIONS: fork=8520994n3 image={kind}{' board=' + board if stamped else ''}\n")
        if board in BOARDS[1:]:
            self.pad_record(os.path.join(board, "fpga"), self.fpga[board], board)

    def git(self, *args):
        if args[0] == "status":
            return self.status
        assert args[0] == "rev-parse", args
        return HEAD[:9] if "--short=9" in args else self.heads.pop(0) if self.heads else HEAD

    def cargo(self, *_args, board=None, cwd=None):
        """Builds nothing; `cwd` (mcu/fw for the app) has no part in the stand-in images."""
        self.board = board

    def raw_binary(self, elf, out, name):
        if elf.startswith(self.tmp):       # an ELF of CHECKED; its stand-in is the raw image
            with open(elf, "rb") as f:
                return f.read()
        self.builds += 1
        with open(os.path.join(out, name + ".elf"), "wb") as f:
            f.write(b"ELF" + self.built(name)[self.board])
        with open(os.path.join(out, name + ".bin"), "wb") as f:
            f.write(self.built(name)[self.board])
        return self.built(name)[self.board]

    def built(self, name):
        """{board: the image `name` the compiler gives for it}"""
        return {"app": self.apps, "bootloader": self.bootloaders}[name]

    def release(self, out="out"):
        return release_pack.release(self.path(out), self.bundles, self.checked, self.tmp)

    def refused(self, *want):
        """release() fails with this message and leaves no OUT_DIR."""
        return fails(want, self.release) and not os.path.lexists(os.path.join(self.tmp, "out"))


def is_loader_package(scope, loader, tag):
    """The original bootloader takes `scope` on a scope of the model tag `tag` with V8.8.2 or older V8 and leaves the FPGA flash alone; the app section starts `loader`."""
    plain = upp.decode(scope)
    head, code = upp.parse(plain), struct.pack("<%dI" % len(loader_start.START_CODE), *loader_start.START_CODE)
    (section,), app = head["sections"], plain[0xC8:]
    stack, reset = struct.unpack_from("<II", app)
    same = [head["crc32_ok"], section["crc32_ok"], (section["type"], section["offset"], section["size"]) == (1, 0xC8, 0x10000),
            struct.unpack_from("<I4xII", plain, 0x20) == (0, 0, 0), (head["model"], head["version"]) == (tag, "V8.8.2"),
            app == code + loader + b"\xFF" * (0x10000 - len(code) - len(loader)), len(code) <= 128, stack == 0x20002000,
            reset % 2 == 1 and 8 <= reset - loader_start.ORIGINAL_APP_BASE < len(code)]
    print("  %s    the Scope.upp of %s is an update of the original bootloader with the start code and the loader %s" % (("ok  ", tag, "") if all(same) else ("WRONG", tag, same)))
    return all(same)


def writes_the_release(f):
    """A file for each board under its name and manifest.json, nothing else. Each file holds the app, the FPGA image and the restore image of its own
    board, also when the bundles come in the other order: the wrong one drives outputs against outputs of the chips around the FPGA from the next power-on."""
    f.bundles.reverse()
    f.bundle("hds307s", stamped=False)     # an old stamp is the HDS307S
    manifest = f.release("good")
    f.bundles.reverse()
    f.bundle("hds307s")
    names = {board: release_name(f"{board}-update", "upp") for board in BOARDS}
    held = {}
    for name in os.listdir(f.path("good")):
        with open(f.path("good", name), "rb") as file:
            held[name] = file.read()
    written = json.loads(held["manifest.json"])
    with open(os.path.join(boot_own_images.MCU, "Cargo.toml"), "rb") as cargo_toml:
        version = tomllib.load(cargo_toml)["workspace"]["package"]["version"]
    measure = lambda data: {"length": len(data), "sha256": release_pack.sha(data)}
    updates = [release_name(f"hds307s-starter_{model}", "upp") for model in ("hds307s", "hds272s", "hds272", "hds242s", "hds242")]
    elfs = {board: release_name(f"{board}-app", "elf") for board in BOARDS}
    same = [sorted(held) == sorted([*names.values(), *updates, *elfs.values(), "manifest.json"]), written == manifest, written["version"] == version,
            written["commit"] == HEAD, written["app_build"].endswith("+" + HEAD[:9]), [file["name"] for file in written["loader_packages"]] == updates,
            [file["board"] for file in written["files"]] == list(names),
            written["elf_files"] == [{"name": elfs[board], "board": board, **measure(b"ELF" + f.apps[board])} for board in BOARDS]]
    for file, board in zip(written["files"], BOARDS):
        parts = {"loader": f.pinned["loader_image"], "bootloader": f.bootloaders[board], "app": f.apps[board], "fpga": f.fpga[board],
                 "restore": f.pinned[board + "-fpga-restore"]}
        blob = held[names[file["board"]]]
        same += [file == {"name": names[file["board"]], "board": file["board"], **measure(blob), "fpga": {"id": "1234", "map_rev": 7, "nextpnr": "8520994n3"},
                          "parts": {name: measure(data) for name, data in parts.items()}},
                 update_file.parse(blob) == pack_of(parts, file["board"])]
    print("  %s    the release has a file for each board with its own images, and the manifest measures them %s" % (("ok  ", "") if all(same) else ("WRONG", same)))
    return all(same) and fails(["exists already"], f.release, "good")


def makes_a_scope_upp_for_the_boards_of_the_switch(f):
    """A board of SCOPE_UPP_BOARDS has one for each of its models: the original bootloader refuses that of another model tag. For a board whose loader never
    ran on a scope the release is refused before the build: behind the update its owner may have a scope that does not start."""
    saved, built = (upp.SCOPE_UPP_BOARDS, board_tags.tried_tags), f.builds
    try:
        board_tags.tried_tags = lambda: {"HDS272SE_1"}
        upp.SCOPE_UPP_BOARDS = ("hds307s", "hds2102_ls")
        ok = [f.refused("SCOPE_UPP_BOARDS names the board hds2102_ls"), f.builds == built]
        upp.SCOPE_UPP_BOARDS = ("hds307s",)
        listed, tags = f.release("switched")["loader_packages"], {
            "HDS307S": "HDS272SE_1", "HDS272S": "HDS272S_1", "HDS272": "HDS272_1", "HDS242S": "HDS242S_1", "HDS242": "HDS242_1"}
    finally:
        upp.SCOPE_UPP_BOARDS, board_tags.tried_tags = saved
    starter = lambda model: release_name(f"hds307s-starter_{model.lower()}", "upp")
    ok.append(sorted(n for n in os.listdir(f.path("switched")) if "-starter_" in n) == sorted(map(starter, tags)))
    for (model, tag), entry in zip(tags.items(), listed, strict=True):
        with open(f.path("switched", starter(model)), "rb") as file:
            blob = file.read()
        ok += [entry == {"name": starter(model), "model": model, "board": "hds307s", "length": len(blob), "sha256": release_pack.sha(blob)},
               is_loader_package(blob, f.pinned["loader_image"], tag)]
    return all(ok)


def asks_for_one_image_of_each_board(f):
    """A release without the file of a board leaves its owners with none; of two images for one board nobody knows which was meant."""
    every = f.bundles
    ok, built = [], f.builds
    for bundles, want in ((every[:1], "no FPGA image for the board hds2102_ls, hds2202_ls"), (every[1:], "no FPGA image for the board hds307s"),
                          (every[:2], "no FPGA image for the board hds2202_ls"), ([*every, every[0]], "two FPGA images for the board hds307s")):
        f.bundles = bundles
        ok.append(f.refused(want))
    f.bundles = every
    with open(f.path("hds2102_ls", "stamp.txt"), "w") as stamp:
        stamp.write("DEVIATIONS: fork=8520994n3 image=product board=other\n")
    ok.append(f.refused("for the board other, which boards.json"))
    f.bundle("hds2102_ls")
    return all(ok) and f.builds == built


def refuses_before_the_build(f):
    built, ok = f.builds, []
    f.status = " M mcu/boot/src/main.rs"
    ok.append(f.refused("uncommitted tree"))
    f.status = ""
    for name, image in f.pinned.items():
        other = image[:-1] + bytes([image[-1] ^ 1])
        f.pin(name, other, release_pack.sha(image))
        ok.append(f.refused(f"the image {name} has sha256 " + release_pack.sha(other)[:12], "its pin names " + release_pack.sha(image)[:12]))
        f.pin(name, image, release_pack.sha(image)[:63])
        ok.append(f.refused(f"{name}.pin is damaged"))
        f.pin(name, image)
        os.rename(f.path(name + ".pin"), f.path("away"))
        ok.append(f.refused(f"no pinned image {name}"))
        os.rename(f.path("away"), f.path(name + ".pin"))
    f.pin(HDS2102, noise(2000))
    ok.append(f.refused("no bitstream with a multiboot trigger"))
    os.rename(f.path(HDS2102 + ".bin"), f.path("away"))
    ok.append(f.refused("no restore image for the board hds2102_ls"))
    f.pin(HDS2102, f.pinned[HDS2102])
    return all(ok) and f.builds == built


def refuses_what_was_built(f):
    ok = []
    f.elf_ids = (0x1234, 6)
    ok.append(f.refused("compiled for FPGA image id 1234 map_rev 6, the image is id 1234 map_rev 7"))
    f.elf_ids = (0x1234, 7)
    f.bundle("hds307s", "debug")
    ok.append(f.refused("is a debug image"))
    f.bundle("hds307s")
    f.heads = [HEAD, "d" * 64]             # build_parts asks first, then the build
    ok.append(f.refused("HEAD moved"))
    f.heads = []
    app = f.apps["hds307s"]
    f.apps["hds307s"] = plant(app, 0x800, b"/home/")
    ok.append(f.refused("part app holds the path /home/"))
    f.apps["hds307s"] = app
    f.bootloaders["hds2102_ls"] += b"\0"
    ok.append(f.refused("the bootloader differs between the boards"))
    f.bootloaders["hds2102_ls"] = f.bootloaders["hds307s"]
    return all(ok)


def builds_the_app_for_its_board(f):
    """The app of another board does not start the ADC of the scope: after the update there is no trace. An app that does not say its board, or that
    says two, is refused like it."""
    ok, own = [], f.apps
    f.apps = {**own, "hds307s": own["hds2102_ls"], "hds2102_ls": own["hds307s"]}
    ok.append(f.refused("build for the board hds307s", "not the one for the board hds307s: its mark has the board code 1, and that board has the code 0"))
    f.apps = dict.fromkeys(BOARDS, own["hds307s"])
    ok.append(f.refused("build for the board hds2102_ls", "not the one for the board hds2102_ls: its mark has the board code 0"))
    f.apps = {**own, "hds2102_ls": plant(own["hds2102_ls"], 0x600, bytes(8))}
    ok.append(f.refused("build for the board hds2102_ls", "the app does not name its board"))
    for second in BOARDS:
        f.apps = {**own, "hds2102_ls": plant(own["hds2102_ls"], 0x700, package.app_mark(CODES[second]))}
        ok.append(f.refused("build for the board hds2102_ls", f"holds 2 marks of a board, with the codes 1 {CODES[second]}"))
    f.apps = own
    return all(ok)


def asks_for_the_pad_record(f):
    """An image whose pads were never compared with those of the original image can drive a wrong pin of the LVDS board from the next power-on. The FPGA
    image and the restore image each need the record of image_pads.sh, for these bytes and this board. The HDS307S is released without one."""
    ok = []
    for name, image, kind, other in ((os.path.join("hds2102_ls", "fpga"), f.fpga["hds2102_ls"], "product", "restore"),
                                     (HDS2102, f.pinned[HDS2102], "restore", "product")):
        os.remove(f.path(name + ".pads"))
        ok.append(f.refused(name + ".pads", "no record"))
        f.pad_record(name, image + b"\0", kind=kind)
        ok.append(f.refused(name + ".pads", "of another image"))
        f.pad_record(name, image, "lvds_pads", kind)
        ok.append(f.refused(name + ".pads", "for the board lvds_pads"))
        f.pad_record(name, image, kind=other)
        ok.append(f.refused(name + ".pads", f"the record of a {other} image, and this is the {kind} image"))
        f.pad_record(name, image, kind=kind)
    return all(ok)


def finds_the_pad_record_in_the_tree(f):
    """The public pipeline builds the FPGA image and has no original image to compare it with: the record in the repository, looked up by the sha256 of
    the image, is the only one there. An image built with other bytes has none and is refused, and so is one whose own record a failed run emptied."""
    name, own = os.path.join("hds2102_ls", "fpga"), f.fpga["hds2102_ls"]
    beside = f.path(name + ".pads")
    f.pad_record(name, own[:-1] + b"\0")
    with open(beside) as one:
        records = "# the records of the product images\n" + one.read()
    f.pad_record(name, own)
    with open(beside) as one, open(package.PAD_RECORDS, "w") as tree:
        tree.write(one.read() + records)
    open(beside, "w").close()
    ok = [f.refused("fpga.pads", "no record")]
    os.remove(beside)
    ok.append(bool(f.release("from_the_tree")))
    f.fpga["hds2102_ls"] = own[:-1] + bytes([own[-1] ^ 1])
    f.bundle("hds2102_ls")
    os.remove(beside)
    ok.append(f.refused("fpga.pads", "no record", release_pack.sha(f.fpga["hds2102_ls"])))
    f.fpga["hds2102_ls"] = own
    os.remove(package.PAD_RECORDS)
    f.bundle("hds2102_ls")
    return all(ok)


def says_which_image_never_ran(f):
    """The maintainer reads in the build that the restore image of a board was never started on a scope; a pinned image that ran gives no such line."""
    ok = []
    for words, want in ((" no scope run", True), ("", False)):
        f.pin(HDS2102, f.pinned[HDS2102], release_pack.sha(f.pinned[HDS2102]) + words)
        with contextlib.redirect_stdout(io.StringIO()) as said:
            f.release("noted" + str(want))
        ok.append([line for line in said.getvalue().splitlines() if line.startswith("NOTE")] == [f"NOTE the image {HDS2102} has not run on a scope ({HDS2102}.pin)"] * want)
    print("  %s the build names the restore image that never ran on a scope, and only that" % ("ok   " if all(ok) else "WRONG"))
    return all(ok)


def ships_only_what_was_checked(f):
    """The release takes the build of its own; a build that differs from the checked one would ship a firmware that nobody tested."""
    f.checked = os.path.join(f.tmp, "checked")
    ok = []
    paths = {"bootloader": "boot/hds307s-boot", "app": "release/hds307s-fw"}
    for directory, board in (("hds307s", "hds307s"), ("hds2102_ls", "hds2102_ls"), ("hds2202_ls", "hds2202_ls")):
        ok.append(f.refused("no checked bootloader", f"checked/{directory}/boot"))
        for name, path in paths.items():
            os.makedirs(os.path.dirname(f.path("checked", directory, path)))
            with open(f.path("checked", directory, path), "wb") as elf:
                elf.write(f.built(name)[board])
    ok.append(bool(f.release("same")))
    for name in paths:
        for board in BOARDS:
            image = f.built(name)[board]
            f.built(name)[board] = plant(image, 0x900 if name == "app" else 0x100, b"other")
            ok.append(f.refused(f"the {name} built here", "is not the checked one"))
            f.built(name)[board] = image
    f.checked = None
    return all(ok)


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory() as tmp:
        tempfile.tempdir = tmp             # the build directories of release() go there
        fixture = Fixture(tmp)
        ok = [case(fixture) for case in (writes_the_release, makes_a_scope_upp_for_the_boards_of_the_switch, asks_for_one_image_of_each_board, refuses_before_the_build, refuses_what_was_built, builds_the_app_for_its_board, asks_for_the_pad_record,
                                         finds_the_pad_record_in_the_tree, says_which_image_never_ran, ships_only_what_was_checked)]
    print("VERDICT release_pack " + ("PASS" if all(ok) else "FAIL"))
    return 0 if all(ok) else 1


if __name__ == "__main__":
    sys.exit(main())
