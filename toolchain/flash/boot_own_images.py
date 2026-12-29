"""The bootloader image and its pin (build_bootloader), the RAM loader image (build_loader), and the files the bootloader reads from the
user drive, built for its emulator test (boot_own_emu.py): app image, REOWON.UPP and the FAT12 drive that holds them.
Host only, no emulator here."""
import os
import struct
import subprocess
import sys
import tomllib
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)   # -I drops the script dir from sys.path
sys.path.insert(0, os.path.join(HERE, "..", "..", "installer", "common"))
sys.path.insert(0, os.path.join(HERE, "..", "package"))
import package as packer  # noqa: E402
import ramloader_header  # noqa: E402
from boot_own_unit import sha  # noqa: E402
from flashmap import APP_BASE  # noqa: E402

MCU = os.path.join(HERE, "..", "..", "mcu")
RAMLOADER = os.path.join(HERE, "..", "..", "installer", "ramloader")
TARGET = os.path.join(MCU, "target/thumbv7em-none-eabihf")
PIN = "own_bootloader.pin"
SECTOR = 4096
LOADER_LINK, LOADER_MAX = 0x20002000, 24 * 1024   # mcu/settings/src/loader_image.rs LINK_ADDR, MAX_LEN


def pin_text(variant, bootloader):
    """The pin of a bootloader image, as swd_session.parse_own_pin reads it."""
    return "variant=%s\nlength=%d\nsha256=%s\n" % (variant, len(bootloader), sha(bootloader))


def cargo(*args, cwd=MCU):
    subprocess.run([os.path.expanduser("~/.cargo/bin/cargo"), "build", *args], cwd=cwd, check=True)


def raw_binary(elf, out, name):
    """Copies the ELF to OUT/NAME.elf, writes OUT/NAME.bin; returns the bytes of the .bin."""
    path, binary = os.path.join(out, name + ".elf"), os.path.join(out, name + ".bin")
    with open(path, "wb") as copy, open(elf, "rb") as built:
        copy.write(built.read())
    subprocess.run(["arm-none-eabi-objcopy", "-O", "binary", path, binary], check=True)
    with open(binary, "rb") as raw:
        return raw.read()


def build_bootloader(out):
    """The one bootloader image (variant R in its pin) into OUT: bootloader.elf, bootloader.bin and its pin; returns the image."""
    cargo("--profile", "boot", "-p", "hds307s-boot", "--bin", "hds307s-boot")
    image = raw_binary(os.path.join(TARGET, "boot/hds307s-boot"), out, "bootloader")
    with open(os.path.join(out, PIN), "w") as pin:
        pin.write(pin_text("R", image))
    return image


def loader_elf():
    """The file `cargo build --release` writes in RAMLOADER: its target is the one of the config there, not the one of MCU."""
    with open(os.path.join(RAMLOADER, ".cargo", "config.toml"), "rb") as config:
        target = tomllib.load(config)["build"]["target"]
    return os.path.join(RAMLOADER, "target", target, "release", "hds307s-ramloader")


def build_loader(out):
    """The RAM loader into OUT: ramloader.elf and ramloader.bin with its header filled; returns the image."""
    cargo("--release", cwd=RAMLOADER)          # its own workspace: cargo takes target and link script from the directory
    raw = raw_binary(loader_elf(), out, "ramloader")
    image = ramloader_header.fill(raw)
    ramloader_header.check_loadable(image)
    with open(os.path.join(out, "ramloader.bin"), "wb") as binary:
        binary.write(image)
    return image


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
