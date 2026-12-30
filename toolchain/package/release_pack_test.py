#!/usr/bin/env python3
"""Host test of release_pack.py: a release is written from what the build gives, and each refusal comes with its own message, before OUT_DIR exists.

Only git, cargo, rustc, objcopy and the two readers of the register map are stubbed (no firmware build); the bundle is an fpga.bin with its stamp.txt.
The test of the comparison with the original files takes its helpers (noise, plant, fails, good, pack_of) from here.
Run: python3 -I toolchain/package/release_pack_test.py (no argument). Last line: VERDICT release_pack PASS|FAIL; exit 0 = PASS, 1 = FAIL."""
import json
import os
import random
import struct
import sys
import tempfile
import tomllib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import release_pack  # noqa: E402
import boot_own_images  # noqa: E402  (release_pack.py puts ../flash on the path)
import loader_start  # noqa: E402
import package  # noqa: E402
import update_file  # noqa: E402
import upp  # noqa: E402

HEAD = "c" * 64                                    # the id of a commit in a SHA-256 repository
rng = random.Random(1224)
noise = lambda n: bytes(rng.randrange(256) for _ in range(n))


def plant(content, offset, run):
    return content[:offset] + run + content[offset + len(run):]


def good():
    return {"loader": noise(9000), "bootloader": noise(4000), "app": noise(9000), "fpga": noise(5000), "restore": noise(5000)}


def pack_of(parts):
    return update_file.Package("c" * 40, release_pack.APP_BASE, parts["loader"], parts["bootloader"], parts["app"],
                               update_file.Fpga(parts["fpga"], 0x1234, 7), parts["restore"], "parallel")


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


def fake_app():
    """An app image boot_own_images.check_images takes: vectors at the app base, the build id of HEAD."""
    build_id = (boot_own_images.APP_VERSION + "+" + HEAD[:9]).encode()
    return plant(boot_own_images.app_image(5000, 1), 0x400, b"\0" + build_id + b"\0")


def fake_fpga():
    """A bitstream head with the multiboot trigger package.check_bitstream asks for."""
    return plant(plant(noise(2000), 0x20, b"\xCC\x55\xAA\x33"), 0x38, b"\xC3\0\0\x06\0\0\0\1")


class Fixture:
    """What release() reads, in the directory `tmp`: a tree at HEAD, the pinned images, a bundle, and what the compiler gives."""

    def __init__(self, tmp):
        self.checked = None
        self.tmp, self.status, self.heads, self.builds, self.elf_ids = tmp, "", [], 0, (0x1234, 7)     # heads: HEAD at the next questions
        self.images = {"app": fake_app(), "bootloader": plant(noise(2000), 0, struct.pack("<II", 0x2000F000, 0x08000201))}
        self.pinned = {"loader": noise(3000), "restore": fake_fpga()}
        self.fpga = fake_fpga()
        for name, image in self.pinned.items():
            self.pin(name, image)
        self.bundle()
        boot_own_images.git, boot_own_images.cargo, boot_own_images.raw_binary = self.git, lambda *_args: None, self.raw_binary
        boot_own_images.cargo_bin = lambda _name: "echo"             # rustc is asked for its version only
        package.regmap_ids, package.elf_regs = lambda _kind: (0x1234, 7, 1), lambda _elf: self.elf_ids

    def pin(self, name, image, pinned=None):
        with open(os.path.join(self.tmp, release_pack.PINNED_FILES[name] + ".bin"), "wb") as f:
            f.write(image)
        with open(os.path.join(self.tmp, release_pack.PINNED_FILES[name] + ".pin"), "w") as f:
            f.write((pinned or release_pack.sha(image)) + "\n")

    def bundle(self, kind="product"):
        with open(os.path.join(self.tmp, "fpga.bin"), "wb") as f:
            f.write(self.fpga)
        with open(os.path.join(self.tmp, "stamp.txt"), "w") as f:
            f.write(f"DEVIATIONS: fork=8520994n3 image={kind}\n")

    def git(self, *args):
        if args[0] == "status":
            return self.status
        assert args[0] == "rev-parse", args
        return HEAD[:9] if "--short=9" in args else self.heads.pop(0) if self.heads else HEAD

    def raw_binary(self, elf, out, name):
        if elf.startswith(self.tmp):       # an ELF of CHECKED; its stand-in is the raw image
            with open(elf, "rb") as f:
                return f.read()
        self.builds += 1
        with open(os.path.join(out, name + ".bin"), "wb") as f:
            f.write(self.images[name])
        return self.images[name]

    def release(self, out="out"):
        return release_pack.release(os.path.join(self.tmp, out), self.tmp, self.checked, self.tmp)

    def refused(self, *want):
        """release() fails with this message and leaves no OUT_DIR."""
        return fails(want, self.release) and not os.path.lexists(os.path.join(self.tmp, "out"))


def is_loader_package(scope, loader):
    """The original bootloader takes `scope` on an HDS307S with V8.8.2 or older V8 and leaves the FPGA flash alone; the app section starts `loader`."""
    plain = upp.decode(scope)
    head, code = upp.parse(plain), struct.pack("<%dI" % len(loader_start.START_CODE), *loader_start.START_CODE)
    (section,), app = head["sections"], plain[0xC8:]
    stack, reset = struct.unpack_from("<II", app)
    same = [head["crc32_ok"], section["crc32_ok"], (section["type"], section["offset"], section["size"]) == (1, 0xC8, 0x10000),
            struct.unpack_from("<I4xII", plain, 0x20) == (0, 0, 0), (head["model"], head["version"]) == ("HDS272SE_1", "V8.8.2"),
            app == code + loader + b"\xFF" * (0x10000 - len(code) - len(loader)), len(code) <= 128, stack == 0x20002000,
            reset % 2 == 1 and 8 <= reset - loader_start.ORIGINAL_APP_BASE < len(code)]
    print("  %s    Scope.upp is an update of the original bootloader with the start code and the loader %s" % (("ok  ", "") if all(same) else ("WRONG", same)))
    return all(same)


def writes_the_release(f):
    """REOWON.UPP, Scope.upp and manifest.json, nothing else; the manifest has what the workflow reads and the measures of every part."""
    manifest = f.release("good")
    out = os.path.join(f.tmp, "good")
    with open(os.path.join(out, "manifest.json")) as text, open(os.path.join(out, "REOWON.UPP"), "rb") as file, \
            open(os.path.join(out, "Scope.upp"), "rb") as update:
        written, blob, scope = json.load(text), file.read(), update.read()
    parts = {"loader": f.pinned["loader"], "bootloader": f.images["bootloader"], "app": f.images["app"], "fpga": f.fpga, "restore": f.pinned["restore"]}
    with open(os.path.join(boot_own_images.MCU, "Cargo.toml"), "rb") as cargo_toml:
        version = tomllib.load(cargo_toml)["workspace"]["package"]["version"]
    measure = lambda data: {"length": len(data), "sha256": release_pack.sha(data)}
    same = [sorted(os.listdir(out)) == ["REOWON.UPP", "Scope.upp", "manifest.json"], written == manifest, update_file.parse(blob) == pack_of(parts),
            written["version"] == version, written["commit"] == HEAD, written["app_build"].endswith("+" + HEAD[:9]),
            written["fpga"] == {"id": "1234", "map_rev": 7}, written["tools"]["nextpnr"] == "8520994n3",
            written["file"] == {"name": "REOWON.UPP", **measure(blob)}, written["loader_package"] == {"name": "Scope.upp", **measure(scope)},
            written["parts"] == {name: measure(data) for name, data in parts.items()}]
    print("  %s    the release holds the five parts and the manifest measures them %s" % (("ok  ", "") if all(same) else ("WRONG", same)))
    return all(same) and is_loader_package(scope, f.pinned["loader"]) and fails(["exists already"], f.release, "good")


def refuses_before_the_build(f):
    built, ok = f.builds, []
    f.status = " M mcu/boot/src/main.rs"
    ok.append(f.refused("uncommitted tree"))
    f.status = ""
    for name, image in f.pinned.items():
        other = image[:-1] + bytes([image[-1] ^ 1])
        f.pin(name, other, release_pack.sha(image))
        ok.append(f.refused(f"the {name} image has sha256 " + release_pack.sha(other)[:12], "its pin names " + release_pack.sha(image)[:12]))
        f.pin(name, image, release_pack.sha(image)[:63])
        ok.append(f.refused(f"{release_pack.PINNED_FILES[name]}.pin is damaged"))
        f.pin(name, image)
        os.rename(os.path.join(f.tmp, release_pack.PINNED_FILES[name] + ".pin"), os.path.join(f.tmp, "away"))
        ok.append(f.refused(f"no pinned {name} image"))
        os.rename(os.path.join(f.tmp, "away"), os.path.join(f.tmp, release_pack.PINNED_FILES[name] + ".pin"))
    f.pin("restore", noise(2000))
    ok.append(f.refused("no bitstream with a multiboot trigger"))
    f.pin("restore", f.pinned["restore"])
    return all(ok) and f.builds == built


def refuses_what_was_built(f):
    ok = []
    f.elf_ids = (0x1234, 6)
    ok.append(f.refused("compiled for FPGA image id 1234 map_rev 6, the image is id 1234 map_rev 7"))
    f.elf_ids = (0x1234, 7)
    f.bundle("debug")
    ok.append(f.refused("is a debug image"))
    f.bundle()
    f.heads = [HEAD, "d" * 64]             # build_parts asks first, then the build
    ok.append(f.refused("HEAD moved"))
    f.heads = []
    app = f.images["app"]
    f.images["app"] = plant(app, 0x800, b"/home/")
    ok.append(f.refused("part app holds the path /home/"))
    f.images["app"] = app
    return all(ok)


def ships_only_what_was_checked(f):
    """The release takes the build of its own; a build that differs from the checked one would ship a firmware that nobody tested."""
    f.checked = os.path.join(f.tmp, "checked")
    ok = [f.refused("no checked bootloader")]
    paths = {"bootloader": "boot/hds307s-boot", "app": "release/hds307s-fw"}
    for name, path in paths.items():
        os.makedirs(os.path.dirname(os.path.join(f.checked, path)))
        with open(os.path.join(f.checked, path), "wb") as elf:
            elf.write(f.images[name])
    ok.append(bool(f.release("same")))
    for name, image in f.images.copy().items():
        f.images[name] = plant(image, 0x900 if name == "app" else 0x100, b"other")
        ok.append(f.refused(f"the {name} built here", "is not the checked one"))
        f.images[name] = image
    f.checked = None
    return all(ok)


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    with tempfile.TemporaryDirectory() as tmp:
        tempfile.tempdir = tmp             # the build directories of release() go there
        fixture = Fixture(tmp)
        ok = [case(fixture) for case in (writes_the_release, refuses_before_the_build, refuses_what_was_built, ships_only_what_was_checked)]
    print("VERDICT release_pack " + ("PASS" if all(ok) else "FAIL"))
    return 0 if all(ok) else 1


if __name__ == "__main__":
    sys.exit(main())
