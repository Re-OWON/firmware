#!/usr/bin/env python3
"""What the packaging tools read and check before an image goes into a container. A library; no vendor file is read.

`check_vectors`, `check_fpga` and `check_bitstream` judge an app and an FPGA image; `regmap_ids`, `elf_regs` and `stamp_word` read what the register
map, the app and the stamp of an image build say; `check_board`, `check_app_board`, `check_pad_record` and
`fpga_of` judge and read the FPGA image of a release. The release file is update_file.py."""
import functools
import glob
import hashlib
import os
import re
import struct
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, '..', 'flash'))
import board_tags  # noqa: E402
from flashmap import APP_BASE  # noqa: E402
from update_file import Fpga  # noqa: E402

ROOT = os.path.dirname(os.path.dirname(HERE))      # hds307s/
PAD_RECORDS = os.path.join(ROOT, 'toolchain', 'flash', 'fpga-images.pads')    # the records of product images, one after the other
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


def stamp_board(fpga_path):
    """board= of the DEVIATIONS line of the stamp.txt next to the image, or None: a stamp from before that word."""
    word = re.search(r'^DEVIATIONS:.*\bboard=(\S+)', package_text(fpga_path, 'stamp.txt'), re.M)
    return word.group(1) if word else None


def check_board(fpga_path, board=None):
    """Refuses an FPGA image that was built for another board than `board` (default: the one of this tree). The image id and the map revision are the
    same on every board, so the `board=` word of the DEVIATIONS line of its stamp.txt decides. pnr.sh writes that word since there is a second
    board: a stamp without it is of an image for the HDS307S."""
    board = board or board_tags.FPGA_BOARD
    word = stamp_board(fpga_path)
    stamped = word or 'hds307s'
    if stamped != board:
        raise BuildError("%s is an FPGA image for the board %s%s, and this tree is built for the board %s: on that board it would drive the wrong pins "
                         "(refused)" % (fpga_path, stamped, '' if word else ' (its stamp.txt names no board, so it is an older one)', board))


@functools.lru_cache(None)
def board_facts(board, root=ROOT):
    """(code, has_link) of the package `board` of fpga/boards/, read in a clean interpreter: importing it here would choose one board for the process."""
    code = 'import sys; sys.path.insert(0, "fpga"); from boards import BOARD; print(BOARD.code, int(BOARD.has_link))'
    r = subprocess.run([sys.executable, '-I', '-B', '-c', code], cwd=root, capture_output=True, text=True, env={**os.environ, 'HDS_BOARD': board})
    if r.returncode != 0:
        raise BuildError('the board %s is not readable: %s' % (board, r.stderr.strip()[-200:]))
    number, has_link = r.stdout.split()
    return int(number), has_link == '1'


def link_texts(path=os.path.join(ROOT, 'mcu', 'ui', 'src', 'note.rs')):
    """The messages about a failed ADC link. An app for a board without that link (`has_link` of fpga/boards/<board>/) cannot show them and does not hold
    them: the only thing in the bytes of an app that tells its board."""
    with open(path, encoding='utf-8') as f:
        texts = re.findall(r'AdcDown::Failed\(LinkFault::\w+\) => note_text!\("([^"]+)"\)', f.read())
    if not texts:
        raise BuildError('%s has no message about a failed ADC link: the board of an app cannot be told' % path)
    return [text.encode() for text in texts]


def check_app_board(app, board):
    """Refuses the app image `app` in the file for `board` (a package of fpga/boards/) when it was built for another board of a release."""
    has_link = board_facts(board)[1]
    others = [board_tags.fpga_board(name) for name in board_tags.boards() if board_tags.fpga_board(name) != board]
    alike = [other for other in others if board_facts(other)[1] == has_link]
    if alike:
        raise BuildError('the apps of the boards %s cannot be told apart by their ADC link' % ', '.join([board, *alike]))
    held = [text in app for text in link_texts()]
    if held != [has_link] * len(held):
        raise BuildError('the app is not the one for the board %s: it holds %d of the %d messages about the ADC link, and that board has %s link'
                         % (board, sum(held), len(held), 'this' if has_link else 'no such'))


def pad_records(path):
    """The records in the file `path` as {word: value}: one in the .pads file of an image, any number in PAD_RECORDS. The line `board=` starts one,
    a line with # is a comment. A missing or an empty file has none."""
    records = []
    if os.path.exists(path):
        with open(path, encoding='utf-8', errors='replace') as f:
            for word, sign, value in (line.rstrip('\n').partition('=') for line in f if not line.startswith('#')):
                if word == 'board' or sign and not records:
                    records.append({})
                if sign:
                    records[-1][word] = value
    return records


def check_pad_record(path, image, kind, board=None):
    """Refuses the FPGA image `image` (the bytes of the file `path`; kind = product or restore) without a record that its pads were compared with
    the original image of `board` (default: the one of this tree). fpga/scope/verify/chip_lvds/image_pads.sh writes it on PASS: <path without .bin>.pads. That file counts
    where it exists, also emptied by a run that failed; without it the record in PAD_RECORDS for the sha256 of the image. The HDS307S needs none. Returns the file of the record."""
    board = board or board_tags.FPGA_BOARD
    if board == 'hds307s':
        return
    sha256, beside = hashlib.sha256(image).hexdigest(), os.path.splitext(path)[0] + '.pads'
    again = 'run fpga/scope/verify/chip_lvds/image_pads.sh%s on %s (refused)' % (' restore' if kind == 'restore' else '', path)
    if os.path.exists(beside):
        source, records = beside, pad_records(beside)
    else:
        source, records = PAD_RECORDS, [r for r in pad_records(PAD_RECORDS) if r.get('image_sha256') == sha256]
    if not records:
        raise BuildError('%s: no record that the pads of this image (sha256 %s) were compared with the original image%s; %s'
                         % (beside, sha256, '' if source == beside else ', and none in ' + PAD_RECORDS, again))
    said = records[-1]
    if said.get('image_sha256') != sha256:
        raise BuildError('%s is the record of another image; %s' % (source, again))
    if said.get('board') != board:
        raise BuildError('%s is a record for the board %s, and this image is for the board %s; %s' % (source, said.get('board'), board, again))
    if said.get('image') != kind:
        raise BuildError('%s is the record of a %s image, and this is the %s image; %s' % (source, said.get('image'), kind, again))
    return source


def elf_table(elf):
    """Path of the generated register table regs.rs (mcu/regs/build.rs) of the cargo build of the ELF: the newest one not newer than the ELF itself."""
    pats = [os.path.join(os.path.dirname(os.path.abspath(elf)), 'build', 'regs', '*', 'out', 'regs.rs'),
            os.path.join(os.path.dirname(os.path.abspath(elf)), 'build', 'regs', 'out', 'regs.rs')]
    mt = os.path.getmtime(elf)
    cand = sorted((p for pat in pats for p in glob.glob(pat) if os.path.getmtime(p) <= mt), key=os.path.getmtime)
    if not cand:
        raise BuildError('no generated regs.rs of the ELF build found next to %s (build the fw first)' % elf)
    return cand[-1]


def elf_board_code(elf):
    """The board code compiled into the ELF: image_kind::BOARD_CODE of its register table."""
    path = elf_table(elf)
    with open(path) as f:
        found = re.search(r'^ *pub const BOARD_CODE: u16 = (\d+);', f.read(), re.M)
    if not found:
        raise BuildError('no BOARD_CODE in ' + path)
    return int(found.group(1))


def elf_regs(elf, root=ROOT, regs_rs=None):
    """(IMAGE_ID_V3, MAP_REV_V3) compiled into the ELF: its register table. regs_rs = explicit path (tests)."""
    regs_rs = regs_rs or elf_table(elf)
    return rust_const(regs_rs, 'IMAGE_ID_V3'), rust_const(regs_rs, 'MAP_REV_V3')


def fpga_of(bundle, elf, board=None):
    """The FPGA image of the directory `bundle` (fpga.bin, the stamp.txt of its build, and fpga.pads unless PAD_RECORDS has the record), refused when it is
    for another board than `board` (default: the one of this tree), when it is no product image, when its pads were not compared, or when the app `elf` is compiled for
    another board or another register map."""
    path = os.path.join(bundle, "fpga.bin")
    check_board(path, board)
    kind = stamp_image(path)
    if kind != "product":
        raise BuildError("%s is a %s image, a release holds the product image" % (path, kind))
    with open(path, "rb") as f:
        fpga = Fpga(f.read(), *regmap_ids(kind)[:2])
    check_pad_record(path, fpga.image, kind, board)
    board = board or board_tags.FPGA_BOARD
    compiled, wanted = elf_board_code(elf), board_facts(board)[0]
    if compiled != wanted:
        raise BuildError('the app is compiled for the board code %d, and the board %s has the code %d (refused)' % (compiled, board, wanted))
    check_fpga(fpga, elf_regs(elf))
    return fpga
