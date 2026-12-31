"""The release app and the bootloader with its pin (build, build_bootloader), their checks (check_images), and the files the bootloader reads from
the user drive, built for its emulator test: app image, REOWON.UPP and the FAT12 drive that holds them. Host only."""
import hashlib
import json
import os
import re
import struct
import subprocess
import sys
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script dir from sys.path
from flashmap import APP_BASE, FLASH_BASE, PAGE_BYTES, STATUS_PAGE  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))      # hds307s/
MCU = os.path.join(ROOT, "mcu")
FW = os.path.join(MCU, "fw")                       # the app is built here: its .cargo/config.toml builds `core` for size
LINKER = "toolchain/flash/link_cold.py"            # the linker of every image (mcu/.cargo/config.toml names it)
TARGET = os.path.join(MCU, "target/thumbv7em-none-eabihf")
PIN = "own_bootloader.pin"
FILES = ("bootloader.bin", "app.bin")
# The app's version field = console::VERSION = the workspace version of mcu/Cargo.toml (CMD-25); `*IDN?` = `...,<APP_NAME>-<version>+<build>`.
APP_VERSION = re.search(r'^version = "([^"]+)"', open(os.path.join(ROOT, "mcu", "Cargo.toml")).read(), re.M)[1]
# mcu/fw/build.rs HDS_APP_BUILD = <commit>[.dirty][.nodebug][.tag]; `.up` is the one tag dumps of the unit carry, and a free tag cannot be told
# from the string behind it
BUILD_ID = re.compile(rb"\d+(?:\.\d+)+\+[0-9a-f]{9}(?:\.dirty)?(?:\.nodebug)?(?:\.up)?")

SECTOR = 4096
LOADER_LINK, LOADER_MAX = 0x20002000, 24 * 1024   # mcu/settings/src/loader_image.rs LINK_ADDR, MAX_LEN


class Refused(Exception):
    """Stopped with the flash of the unit untouched."""


def check_vectors(image, base, reset=None):
    sp, pc = struct.unpack_from("<II", image)
    assert 0x20000000 < sp <= 0x20010000 and pc & 1 and base < pc < base + len(image), "vector table not at 0x%08X" % base
    assert reset is None or pc == reset | 1, "reset vector 0x%08X" % pc


def need(ok, why):
    if not ok:
        raise Refused(why)


def padded(image):
    return image + b"\xff" * (-len(image) % PAGE_BYTES)


def sha(data):
    return hashlib.sha256(data).hexdigest()


def git(*args):
    return subprocess.run(["git", *args], cwd=ROOT, capture_output=True, text=True, check=True).stdout.strip()


def pin_text(variant, bootloader):
    """The pin of a bootloader image, as swd_session.parse_own_pin reads it."""
    return "variant=%s\nlength=%d\nsha256=%s\n" % (variant, len(bootloader), sha(bootloader))


def cargo_bin(name):
    """Path of a rustup proxy (cargo, rustc): run in mcu/ it is the pinned toolchain, a bare name may be another one. A rustup of the
    distribution, as in the tools container, has its proxies in the PATH only."""
    proxy = os.path.join(os.environ.get("CARGO_HOME") or os.path.expanduser("~/.cargo"), "bin", name)
    return proxy if os.path.exists(proxy) else name


def cargo(*args, board=None, cwd=MCU):
    """`cargo build` in `cwd`, whose .cargo/config.toml counts. `board`: the package of fpga/boards/ to build for; None = the one of the environment (HDS_BOARD)."""
    env = {**os.environ, "HDS_BOARD": board} if board else None
    subprocess.run([cargo_bin("cargo"), "build", *args], cwd=cwd, check=True, env=env)


def raw_binary(elf, out, name):
    """Copies the ELF into the directory OUT as NAME.elf and writes its raw image beside it (.bin); returns the bytes of the image."""
    path, binary = os.path.join(out, name + ".elf"), os.path.join(out, name + ".bin")
    with open(path, "wb") as copy, open(elf, "rb") as built:
        copy.write(built.read())
    subprocess.run(["arm-none-eabi-objcopy", "-O", "binary", path, binary], check=True)
    with open(binary, "rb") as raw:
        return raw.read()


def build_bootloader(out, board=None):
    """The one bootloader image (variant R in its pin) into OUT: bootloader.elf, bootloader.bin and its pin; returns the image."""
    cargo("--profile", "boot", "-p", "hds307s-boot", "--bin", "hds307s-boot", board=board)
    image = raw_binary(os.path.join(TARGET, "boot/hds307s-boot"), out, "bootloader")
    with open(os.path.join(out, PIN), "w") as pin:
        pin.write(pin_text("R", image))
    return image


def check_images(images, manifest):
    """The files are the ones of install.json and fit their ranges."""
    for name in FILES:
        entry = manifest["files"].get(name, {})
        need(len(images[name]) == entry.get("length") and sha(images[name]) == entry.get("sha256"), "%s is not the file of install.json" % name)
    need(manifest["variant"] == "R", "bootloader variant %r, only R has the USB rescue" % manifest["variant"])
    need(images[PIN].decode(errors="replace") == pin_text(manifest["variant"], images["bootloader.bin"]), "%s is not the pin of bootloader.bin" % PIN)
    need(0 < len(images["bootloader.bin"]) <= APP_BASE - FLASH_BASE, "bootloader of %d B does not fit" % len(images["bootloader.bin"]))
    try:
        check_vectors(images["bootloader.bin"], FLASH_BASE)
        app, build_id = images["app.bin"], manifest["app_build"]
        need(APP_BASE + len(padded(app)) <= STATUS_PAGE - PAGE_BYTES, "app.bin of %d B reaches the record page" % len(app))
        check_vectors(app, APP_BASE)
        ids = sorted({match.decode() for match in BUILD_ID.findall(app)})   # whole ids: `<id>.dirty` contains `<id>`
        need(ids == [build_id], "app.bin carries build id %s, install.json says %s" % (" ".join(ids) or "none", build_id))
    except AssertionError as e:
        raise Refused(str(e)) from None


def build(out, board=None):
    """The release app and the bootloader into the new directory `out`: bootloader.bin app.bin (+ the ELFs), install.json, the bootloader pin.
    `board` as in `cargo`.
    Returns (manifest, {file name: bytes})."""
    assert not git("status", "--porcelain", "--", "mcu", LINKER), (
        "uncommitted change under mcu/ or in %s (the linker of every image): the build id would name no commit" % LINKER)
    build_id = git("rev-parse", "--short=9", "HEAD")
    os.makedirs(out)                        # an existing directory is refused
    cargo("--release", board=board, cwd=FW)
    images = {"app.bin": raw_binary(os.path.join(TARGET, "release/hds307s-fw"), out, "app"),
              "bootloader.bin": build_bootloader(out, board)}
    manifest = {"commit": git("rev-parse", "HEAD"), "variant": "R", "app_build": APP_VERSION + "+" + build_id,
                "files": {name: {"length": len(images[name]), "sha256": sha(images[name])} for name in FILES}}
    images[PIN] = open(os.path.join(out, PIN), "rb").read()
    check_images(images, manifest)
    json.dump(manifest, open(os.path.join(out, "install.json"), "w"), indent=1)
    print("INSTALL_BUILD PASS app %s %s out=%s" % (manifest["app_build"], " ".join("%s=%dB" % (n, len(images[n])) for n in FILES), out))
    return manifest, images


def zlib_crc(b):
    return zlib.crc32(bytes(b)) & 0xFFFFFFFF


def app_image(n, seed, reset=APP_BASE + 0x201):
    a = bytearray(((i * 7 + i // 256) & 0xFF) ^ seed for i in range(n))
    a[0:4] = struct.pack("<I", 0x2000F000)
    a[4:8] = struct.pack("<I", reset)
    return bytes(a)


def fat_drive(files):
    """FAT12, 2048 sectors of 4096 B, 1 FAT, 512 root entries, contiguous files (the layout of boot tests.rs `drive`)."""
    d = bytearray(2048 * SECTOR)
    d[0] = 0xEB
    d[11:24] = bytes([0x00, 0x10, 1, 1, 0, 1, 0x00, 0x02, 0x00, 0x08, 0xF8, 1, 0])
    d[510:512] = b"\x55\xAA"
    fat = [0xFF8, 0xFFF]
    root, data = 2 * SECTOR, 6 * SECTOR
    where, cluster = {}, 2
    for i, (name, blob) in enumerate(files):
        n = max(1, -(-len(blob) // SECTOR))
        base, ext = name.upper().split(".")
        d[root + i * 32:root + i * 32 + 11] = base.ljust(8).encode() + ext.ljust(3).encode()
        d[root + i * 32 + 11] = 0x20
        struct.pack_into("<H", d, root + i * 32 + 26, cluster)
        struct.pack_into("<I", d, root + i * 32 + 28, len(blob))
        d[data + (cluster - 2) * SECTOR:data + (cluster - 2) * SECTOR + len(blob)] = blob
        fat += [cluster + k + 1 for k in range(n - 1)] + [0xFFF]
        where[name] = (data + (cluster - 2) * SECTOR, len(blob))
        cluster += n
    for k, v in enumerate(fat):
        o = k * 3 // 2
        if k % 2 == 0:
            d[SECTOR + o] = v & 0xFF
            d[SECTOR + o + 1] = (d[SECTOR + o + 1] & 0xF0) | (v >> 8)
        else:
            d[SECTOR + o] = (d[SECTOR + o] & 0x0F) | ((v & 0xF) << 4)
            d[SECTOR + o + 1] = v >> 4
    return bytes(d), where
