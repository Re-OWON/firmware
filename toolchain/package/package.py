#!/usr/bin/env python3
"""What the packaging tools read and check before an image goes into a container. A library; no vendor file is read.

`check_vectors`, `check_fpga` and `check_bitstream` judge an app and an FPGA image; `regmap_ids`, `elf_regs` and `stamp_word` read what the register
map, the app and the stamp of an image build say; `fpga_of` reads the FPGA image of a release. The release file is update_file.py."""
import glob
import os
import re
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, '..', 'flash'))
from flashmap import APP_BASE  # noqa: E402
from update_file import Fpga  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))      # hds307s/
PAGE, SLOT_A_END, SLOT_B_LENGTH = 0x100, 0xC0000, 0x100000      # configuration flash (mcu/fpgamap/src/image.rs)


class BuildError(Exception):
    pass


def check_vectors(app):
    sp, reset = struct.unpack("<II", app[:8])
    assert 0x20000000 < sp <= 0x20010000 and APP_BASE < reset < APP_BASE + len(app) and reset & 1, "vector table not at APP_BASE (memory.x FLASH ORIGIN)"
    return reset


def check_fpga(fpga, app_ids):
    """What the app checks before it writes slot A (mcu/fpgamap/src/image.rs); `app_ids` = (image id, map revision)
    the app is compiled for."""
    assert tuple(fpga[1:]) == tuple(app_ids), (
        "the app is compiled for FPGA image id %04x map_rev %d, the image is id %04x map_rev %d" % (*app_ids, *fpga[1:]))
    check_bitstream(fpga.image, SLOT_A_END, "slot A")


def check_bitstream(image, room, slot):
    """What the RAM loader asks of an image for `slot` with `room` bytes (installer/ramloader/src/fpga_image.rs is_own_image)."""
    head = image[:0x40]
    assert PAGE < len(image) <= room, f"FPGA image of {len(image)} B does not fit {slot}"
    assert head[0x20:0x24] == b"\xCC\x55\xAA\x33" and head[0x38:0x3C] == b"\xC3\0\0\x06" and head[0x3F] & 1, "no bitstream with a multiboot trigger"


def regmap_ids(kind, root=ROOT, source=None):
    """(IMAGE_ID_V3, MAP_REV, kind value) of regmap_v3.py of `root` (package scope, in older commits hds307s); the kind value is IMAGE_KINDS[kind]
    (kind = a name, see image_kind_name). Read in ONE clean interpreter (as mcu/regs/gen_regs.py does). A regmap without
    IMAGE_KINDS or without that name is refused; `source` names the commit of the image for the message."""
    code = ('import importlib, os, sys; sys.path.insert(0, "fpga")\n'
            'V = importlib.import_module(("scope" if os.path.isdir("fpga/scope") else "hds307s") + ".regmap_v3")\n'
            'K = getattr(V, "IMAGE_KINDS", None)\n'
            'if K is None: sys.exit(3)\n'
            'if %r not in K: sys.exit(4)\n'
            'print(V.IMAGE_ID_V3, V.MAP_REV, K[%r])' % (kind, kind))
    r = subprocess.run([sys.executable, '-I', '-B', '-c', code], cwd=root, capture_output=True, text=True)
    src = source or 'the regmap of %s' % root
    if r.returncode == 3:
        raise BuildError('image source %s has no IMAGE_KINDS table in fpga/scope/regmap_v3.py (built before the image kind row): '
                         'refused, no kind is guessed' % src)
    if r.returncode == 4:
        raise BuildError('image kind %r is not in IMAGE_KINDS of %s' % (kind, src))
    if r.returncode != 0:
        raise BuildError('regmap_v3.py of %s not readable: %s' % (src, r.stderr.strip()[-200:]))
    i, m, c = r.stdout.split()
    return int(i), int(m), int(c)


def rust_const(path, name):
    """Value of `[pub] const NAME: <type> = <value>;` in the Rust source `path`: int (decimal / 0x, `_` allowed) or the
    text of a "string" literal. The one reader of a Rust constant for the host tools (T3-03)."""
    m = re.search(r'^(?:pub )?const %s: [^=;]+ = (?:"([^"]*)"|(0x[0-9A-Fa-f_]+|\d+));' % re.escape(name), open(path).read(), re.M)
    if not m:
        raise BuildError('const %s not found in %s' % (name, path))
    return m.group(1) if m.group(1) is not None else int(m.group(2), 0)


def package_text(fpga_path, name):
    """Text of `name` (stamp.txt / build.txt) beside the .fpga.bin; a missing file is refused: an image file copied alone has no record of
    the checks its bits passed (copy the whole package)."""
    p = os.path.join(os.path.dirname(os.path.abspath(fpga_path)), name)
    if not os.path.exists(p):
        raise BuildError('%s is missing next to %s: a lone image file has no record of its checks, copy the whole package again, %s included '
                         '(refused)' % (name, fpga_path, name))
    return open(p).read()


def stamp_word(fpga_path, word, pattern):
    """The value of `word=` on the DEVIATIONS line of the stamp.txt next to the .fpga.bin; a stamp.txt without that line or word is refused
    (pnr.sh writes both: a stamp without one has no record to compare the --build / --image of the call with)."""
    m = re.search(r'^DEVIATIONS:.*\b%s=(%s)\b' % (word, pattern), package_text(fpga_path, 'stamp.txt'), re.M)
    if not m:
        raise BuildError('stamp.txt next to %s has no `%s=` word on its DEVIATIONS line: the stamp does not name the %s of the bits, so they '
                         'cannot be compared with the call; build the package again (refused)' % (fpga_path, word, word))
    return m.group(1)


def stamp_image(fpga_path):
    """image= (product / debug / unit) of the DEVIATIONS line of the stamp.txt next to the .fpga.bin; no stamp.txt, and a stamp without
    that word, is refused."""
    return stamp_word(fpga_path, 'image', r'\w+')


def elf_regs(elf, root=ROOT, regs_rs=None):
    """(IMAGE_ID_V3, MAP_REV_V3) compiled into the ELF: the generated regs-crate regs.rs (mcu/regs/build.rs) of its cargo build (newest one not
    newer than the ELF itself). regs_rs = explicit path (tests)."""
    if regs_rs is None:
        pats = [os.path.join(os.path.dirname(os.path.abspath(elf)), 'build', 'regs', '*', 'out', 'regs.rs'),
                os.path.join(os.path.dirname(os.path.abspath(elf)), 'build', 'regs', 'out', 'regs.rs')]
        mt = os.path.getmtime(elf)
        cand = sorted((p for pat in pats for p in glob.glob(pat) if os.path.getmtime(p) <= mt), key=os.path.getmtime)
        if not cand:
            raise BuildError('no generated regs.rs of the ELF build found next to %s (build the fw first)' % elf)
        regs_rs = cand[-1]
    return rust_const(regs_rs, 'IMAGE_ID_V3'), rust_const(regs_rs, 'MAP_REV_V3')


def fpga_of(bundle, elf):
    """The FPGA image of the directory `bundle` (fpga.bin and the stamp.txt of its build), refused when it is no product image or the app `elf` is
    compiled for another register map than the one of this tree."""
    path = os.path.join(bundle, "fpga.bin")
    kind = stamp_image(path)
    if kind != "product":
        raise BuildError("%s is a %s image, a release holds the product image" % (path, kind))
    with open(path, "rb") as f:
        fpga = Fpga(f.read(), *regmap_ids(kind)[:2])
    check_fpga(fpga, elf_regs(elf))
    return fpga
