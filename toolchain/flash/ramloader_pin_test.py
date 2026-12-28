#!/usr/bin/env python3
"""The pin of the RAM loader: ramloader_pin.py (pin line, pin file, the page's line, the write command on a small ELF made here) and the
rule of ramloader.py that WRITE, BOOT and COMMIT leave the host only toward the pinned loader image. The rule runs over the model's port and
over SerialPort with a fake serial module in front of the model, where the pin is the file as on a unit. The page's half of the rule:
ramloader_page_test.mjs. No port is opened, no scope is touched. Needs arm-none-eabi-as, -ld, -objcopy, -nm.
Run: python3 -I toolchain/flash/ramloader_pin_test.py (cwd hds307s/)."""
import contextlib
import hashlib
import io
import json
import os
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ramloader as R  # noqa: E402
import ramloader_header as H  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_pin as P  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_port_test import FakeSerialModule  # noqa: E402
from ramloader_model import blob, boot_blob  # noqa: E402
from ramloader_test import raises, run_tests  # noqa: E402

GOOD = json.loads(M.MODEL_PIN)


def changed(**fields):
    return json.dumps({**GOOD, **fields})


def pin_of(**fields):
    return P.pin_text(GOOD["sha256"], M.MODEL_IMAGE._replace(**fields))


DAMAGED = {
    "empty": "", "cut": M.MODEL_PIN[:-9], "not JSON": "sha256", "a list": "[]", "null": "null",
    "a field missing": json.dumps({k: v for k, v in GOOD.items() if k != "header_crc"}),
    "a field more": changed(note=1), "short sha256": changed(sha256="5e" * 31), "sha256 a number": changed(sha256=5), "CRC a number": changed(header_crc=5),
    "CRC with a sign": changed(read_only_crc="+1234567"), "CRC null": changed(read_only_crc=None), "length text": changed(image_length="22504"),
    "length true": changed(read_only_length=True), "length above the limit": changed(image_length=H.MAX_LEN + 4),
    "read-only part longer than the image": changed(read_only_length=GOOD["image_length"] + 4), "read-only part without a header": changed(read_only_length=0),
}
# what stands in ramloader.pin (None: no file) and a word of the refusal
REFUSED = {
    "no pin": (None, "No loader image is pinned"), "wrong header CRC": (pin_of(header_crc=1), "not the pinned one"),
    "wrong read-only CRC": (pin_of(read_only_crc=1), "not the pinned one"), "wrong size": (pin_of(image_length=22500), "not the pinned one"),
    "wrong read-only size": (pin_of(read_only_length=22396), "not the pinned one"), "damaged pin": (DAMAGED["cut"], "damaged"),
}


# ---- the pin line and the page ----
def test_pin_line_round_trip_and_damage():
    assert P.parse(M.MODEL_PIN) == M.MODEL_IMAGE and P.parse(M.MODEL_PIN + "\n") == M.MODEL_IMAGE
    for name, text in DAMAGED.items():
        assert "damaged" in str(raises(W.NotPinned, lambda text=text: P.parse(text), "nothing is written")), name
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "ramloader.pin")
        raises(W.NotPinned, lambda: P.read(path), "No loader image is pinned")
        open(path, "wb").write(b"\xff\x00")
        raises(W.NotPinned, lambda: P.read(path), "damaged")
        raises(W.NotPinned, lambda: P.read(tmp), "cannot be read")


def test_page_line():
    page = "a\nconst LOADER_PIN = null;\nb\n"
    pinned = P.page_with_pin(page, M.MODEL_PIN)
    assert P.page_pin(page) is None and P.page_pin(pinned) == M.MODEL_PIN and P.page_with_pin(pinned, None) == page
    raises(R.Failure, lambda: P.page_pin("nothing here"), "0 lines")
    raises(R.Failure, lambda: P.page_with_pin(page + page, M.MODEL_PIN), "2 lines")


def test_the_page_and_the_file_in_the_tree_hold_the_same_pin():
    with open(P.PAGE_FILE) as f:
        in_page = P.page_pin(f.read())
    in_file = open(P.PIN_FILE).read().rstrip("\n") if os.path.exists(P.PIN_FILE) else None
    assert in_page == in_file, "ramloader.pin and LOADER_PIN of ramloader.html differ: write both with ramloader_pin.py"
    if in_file is not None:
        P.parse(in_file)


# ---- the command on a small build ----
SOURCE = """
.section .head,"a"
.word 0x%08x
.hword %d, %d
.word 0x%08x, 41, _image_end - 0x%08x, 0, 0, 0
.word 0x12345678, 0xCAFED00D
.section .data,"aw"
.word %d
"""
SCRIPT = "SECTIONS { . = 0x%08x; .head : { *(.head) } .data : { %s *(.data) } _image_end = .; }"


def build(directory, name, value=7, end="_sdata = .;"):
    """A small ELF with a loader header and its finished .bin; returns both paths and the image."""
    path = os.path.join(directory, name)
    with open(path + ".s", "w") as f:
        f.write(SOURCE % (H.MAGIC, H.FORMAT, H.LEN, H.LINK_ADDR, H.LINK_ADDR, value))
    with open(path + ".x", "w") as f:
        f.write(SCRIPT % (H.LINK_ADDR, end))
    for tool in (["as", "-o", path + ".o", path + ".s"], ["ld", "-T", path + ".x", "-o", path + ".elf", path + ".o"],
                 ["objcopy", "-O", "binary", path + ".elf", path + ".raw"]):
        subprocess.run(["arm-none-eabi-" + tool[0], *tool[1:]], check=True, capture_output=True)
    image = H.fill(open(path + ".raw", "rb").read())
    open(path + ".bin", "wb").write(image)
    return path + ".elf", path + ".bin", image


def test_write_command_pins_a_build_and_refuses_a_foreign_bin():
    with tempfile.TemporaryDirectory() as tmp:
        elf, binary, image = build(tmp, "one")
        pin, page = os.path.join(tmp, "ramloader.pin"), os.path.join(tmp, "page.html")
        blank = "<script>\nconst LOADER_PIN = null;\n</script>\n"
        open(page, "w").write(blank)
        other_elf, other_bin, _ = build(tmp, "two", value=8)
        unfinished = os.path.join(tmp, "one.raw")
        no_symbol = build(tmp, "three", end="")
        flipped, bad_crc = os.path.join(tmp, "flipped.bin"), os.path.join(tmp, "bad_crc.bin")
        open(flipped, "wb").write(H.fill(M.flip_bit(image, 36)))
        open(bad_crc, "wb").write(M.flip_bit(image, 36))
        for files, word in (((elf, other_bin), "is not the image of"), ((other_elf, binary), "is not the image of"), ((elf, flipped), "is not the image of"),
                            ((elf, bad_crc), "CRC is"), ((elf, unfinished), "CRC is"), ((binary, binary), "cannot be read as an ELF"),
                            ((elf, os.path.join(tmp, "none")), "cannot be used"), (no_symbol[:2], "no symbol _sdata")):
            raises(R.Failure, lambda files=files: P.write(*files, pin, page), word, "nothing was written")
            assert not os.path.exists(pin) and open(page).read() == blank, files
        text = P.write(elf, binary, pin, page)
        assert json.loads(text)["sha256"] == hashlib.sha256(image).hexdigest()
        want = W.LoaderImage(len(image), struct.unpack_from("<I", image, 28)[0], 40, zlib.crc32(image[:40]))
        assert len(image) == 44 and P.read(pin) == want and P.page_pin(open(page).read()) == text
        P.write(other_elf, other_bin, pin, page)                 # a new pin replaces the old one in both places
        assert P.read(pin) != want and P.parse(P.page_pin(open(page).read())) == P.read(pin)


def test_write_command_line_refuses_what_it_does_not_know():
    for argv in ([], ["write"], ["write", "a"], ["check", "a", "b"], ["write", "a", "b", "--force"]):
        with contextlib.redirect_stderr(io.StringIO()) as err:
            assert P.main(argv) == 2 and "ramloader_pin.py write" in err.getvalue(), argv


# ---- the rule of the host tool ----
class UnitSerial(FakeSerialModule):
    """The fake serial module with the model of the loader behind the port: SerialPort as on a unit."""

    def __init__(self, unit):
        super().__init__()
        self.model, module, plain = M.LoaderModel(unit), self, self.Serial
        self.kinds = []          # the kind of every frame that left the host

        class Serial(plain):
            def write(self, data):
                super().write(data)
                module.kinds.append(W.KIND_NAMES[data[4]])
                for frame, _ in module.model.feed(data):
                    self.incoming += frame
        self.Serial = Serial


@contextlib.contextmanager
def pin_file(text):
    """ramloader.pin of the tool is a file with `text` (None: it is missing) for the time of the block."""
    with tempfile.TemporaryDirectory() as tmp:
        saved, P.PIN_FILE = P.PIN_FILE, os.path.join(tmp, "ramloader.pin")
        try:
            if text is not None:
                open(P.PIN_FILE, "w").write(text + "\n")
            yield
        finally:
            P.PIN_FILE = saved


def unit_session():
    serial = UnitSerial(M.Unit.small())
    session = R.Session(R.SerialPort("/dev/ttyACM9", serial))
    session.connect()
    return serial, session


BOOT_DATA = boot_blob(512)
ONE_PIECE = {
    "WRITE": struct.pack("<BBIIII", W.AREAS["drive"], 0, 0, 0, len(BOOT_DATA), zlib.crc32(BOOT_DATA)) + BOOT_DATA,
    "BOOT": struct.pack("<BBIIII", W.AREAS["boot"], 0, 0, 0, len(BOOT_DATA), zlib.crc32(BOOT_DATA)) + BOOT_DATA,
    "COMMIT": struct.pack("<II", len(BOOT_DATA), zlib.crc32(BOOT_DATA)),
}


def refused_requests(serial, session, text, word, kinds=W.WRITE_KINDS):
    """Send each of `kinds`: every one must be NotPinned with none of its bytes on the port."""
    for kind in kinds:
        with pin_file(text):
            raises(W.NotPinned, lambda kind=kind: session.ask(kind, ONE_PIECE[kind]), word, "nothing is written")
        assert not set(serial.kinds) & set(W.WRITE_KINDS), (kind, serial.kinds)
        assert not set(serial.model.executed) & set(W.WRITE_KINDS), kind


def test_a_unit_gets_no_write_boot_or_commit_without_the_right_pin():
    for name, (text, word) in REFUSED.items():
        serial, session = unit_session()
        refused_requests(serial, session, text, word)
        assert (name in ("no pin", "damaged pin")) == ("IMAGE" not in serial.kinds), name


def test_a_loader_that_does_not_name_its_image_gets_no_write():
    serial, session = unit_session()
    serial.model.no_image_kind = True
    refused_requests(serial, session, M.MODEL_PIN, "does not name its image")
    assert session.read("app", 0, 16) and session.crc("app", 0, 16) and session.status()["phase"] == 0


def test_the_right_pin_lets_each_kind_through_to_a_unit():
    for kind, payload in ONE_PIECE.items():
        serial, session = unit_session()
        with pin_file(M.MODEL_PIN):
            try:
                session.ask(kind, payload)
            except R.Refused as err:                 # the loader answers: no CHECK, no bootloader before
                assert W.REASONS[err.reason] in ("NotChecked", "WrongPhase"), kind
        assert serial.kinds == ["HELLO", "IMAGE", kind] and serial.model.executed[kind] == 1, serial.kinds


def test_the_matrix_sees_a_removed_check():
    """With the check taken out of the link the same requests reach the loader: the refusals above come from the check alone."""
    for kind in W.WRITE_KINDS:
        serial, session = unit_session()
        session.link.require_pinned_image = lambda: None
        try:
            refused_requests(serial, session, None, "No loader image is pinned", [kind])
        except (AssertionError, R.Refused):
            assert serial.model.executed[kind] == 1, kind
        else:
            raise AssertionError("the removed check was not seen")


def test_a_unit_needs_no_pin_for_what_only_reads():
    serial, session = unit_session()
    with pin_file(None), tempfile.TemporaryDirectory() as tmp:
        assert len(session.read("app", 0, 16)) == 16 and session.crc("app", 0, 16) == zlib.crc32(session.read("app", 0, 16))
        assert session.backup(os.path.join(tmp, "b"))["files"]
        out = io.StringIO()
        assert R.run(R.parser().parse_args(["--port", "x", "status"]), session.port, out) == 0
        assert "Loader image: 22504 bytes, header CRC-32 5a17c3e8, read-only part 22400 bytes with CRC-32 90d2461b." in out.getvalue()
        serial.model.no_image_kind, out = True, io.StringIO()
        assert R.run(R.parser().parse_args(["--port", "x", "status"]), session.port, out) == 0
        assert "Loader image: the loader does not name it" in out.getvalue() and "Unfinished areas: none" in out.getvalue()


def test_commands_on_a_unit_stop_before_proof_and_check():
    with tempfile.TemporaryDirectory() as tmp:
        serial, session = unit_session()
        backup, data = os.path.join(tmp, "b"), os.path.join(tmp, "data.bin")
        session.backup(backup)
        open(data, "wb").write(blob(5000))
        memory = {name: bytes(content) for name, content in serial.model.unit.memory.items()}
        commands = (["write", "app", data], ["boot", data], ["update", "--drive", data, "--boot", data])
        for command in commands:
            serial.kinds.clear()
            with pin_file(None):
                raises(W.NotPinned, lambda command=command: R.run(R.parser().parse_args([*command, "--backup", backup]), session.port, io.StringIO()),
                       "No loader image is pinned")
            assert serial.kinds == ["HELLO"], serial.kinds
            assert memory == {name: bytes(content) for name, content in serial.model.unit.memory.items()}, command
        with pin_file(M.MODEL_PIN):
            serial.kinds.clear()
            assert R.run(R.parser().parse_args(["write", "drive", data, "--backup", backup]), session.port, io.StringIO()) == 0
        assert serial.kinds[:3] == ["HELLO", "IMAGE", "PROOF"] and serial.kinds.count("IMAGE") == 1
        assert serial.model.unit.bytes_of("drive", 0, 5000) == blob(5000)


def test_every_session_asks_again():
    """A HELLO can be answered by another loader, so what the last session said of the image is forgotten; one session asks once."""
    port = M.EmuPort(M.Unit.small())
    session = R.Session(port)
    session.connect()
    session.link.require_pinned_image()
    session.link.require_pinned_image()
    assert port.model.executed["IMAGE"] == 1
    port.model.image = M.MODEL_IMAGE._replace(read_only_crc=1)
    session.reconnect()
    for kind, payload in ONE_PIECE.items():
        raises(W.NotPinned, lambda kind=kind, payload=payload: session.ask(kind, payload), "not the pinned one")
        assert port.model.executed[kind] == 0


def test_a_loader_whose_code_changed_refuses_the_commit():
    port = M.EmuPort(M.Unit.small())
    session = R.Session(port)
    session.connect()
    session.prove(zlib.crc32(port.model.unit.bytes_of("internal", 0, M.INTERNAL_BYTES)))
    before = port.model.unit.bytes_of("boot", 0, 0x6000)
    port.model.image_changed = True
    err = raises(R.Refused, lambda: session.boot_image(boot_blob(5000)), "has changed since its start", "90d2461a")
    assert W.REASONS[err.reason] == "ImageChanged" and port.model.unit.bytes_of("boot", 0, 0x6000) == before


def test_the_command_line_takes_no_option_about_the_pin():
    for option in ("--pin", "--no-pin", "--force"):
        with contextlib.redirect_stderr(io.StringIO()):
            try:
                R.parser().parse_args([option, "status"])
            except SystemExit as exit_:
                assert exit_.code == 2
            else:
                raise AssertionError(option)


if __name__ == "__main__":
    run_tests(globals(), "ramloader_pin_test")
