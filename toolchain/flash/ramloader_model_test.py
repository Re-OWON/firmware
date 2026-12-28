#!/usr/bin/env python3
"""ramloader_model.py equals the loader source (hds307s/ramloader/src): its constants and area table are those the source evaluates to, and
it keeps the write rules of src/engine, each with the error the loader names.
Reads the loader source, and the model through the host tool. Writes: temporary directories only. No port is opened, no scope is touched. rc 0 = PASS.
Run: python3 -I toolchain/flash/ramloader_model_test.py (cwd hds307s/)."""
import os
import re
import struct
import sys
import tempfile
import zlib

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import battery  # noqa: E402
import flashmap  # noqa: E402
import ramloader as R  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_model import app_blob, blob, boot_blob, fpga_blob  # noqa: E402
from ramloader_test import UNIT64K, half_cut, proven_session, run_tests  # noqa: E402


class Source:
    """The constants of one file of the loader, evaluated from its text when they are asked for. `modules`: the names of its `use`s."""

    def __init__(self, path, **modules):
        with open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "ramloader", "src", path)) as file:
            self.text = file.read()
        self.modules = modules

    def __getitem__(self, name):
        if name in self.modules:
            return self.modules[name]
        found = re.search(r"\bconst %s: [^=]+ = ([^;]+(?:; \d+\])?);" % name, self.text)
        if not found:
            raise KeyError(name)
        return self.value(found[1])

    __getattr__ = __getitem__

    def value(self, text):
        for old, new in ((r'u32::from_le_bytes\(\*(b"\w+")\)', r"int.from_bytes(\1, 'little')"), (r" as \w+", ""), (r"\bimage::", "image."),
                         (r"\.end\b", ".stop"), (r"^(\w+)\.\.(\w+)$", r"range(\1, \2)")):
            text = re.sub(old, new, text)
        return eval(text, {}, self)


def loader_areas(layout, areas):
    """The rows of layout.rs `spec` and the row of areas.rs `geometry` for the whole internal flash: (start, length, unit, rule)."""
    rows = {}
    for name, kind, args in re.findall(r"Area::(\w+) => (internal|spi1)\(([^)]+)\),", layout.text):
        start, end, *unit, rule = args.split(", ")
        unit = layout.value(unit[0]) if kind == "internal" else layout.image.BLOCK
        rows[name] = (layout.value(start), layout.value(end) - layout.value(start), unit, rule)
    for source, begin, name in ((layout, "Area::Drive => Spec {", "Drive"), (areas, "None => Geo {", "Internal")):
        fields = dict(re.findall(r"(\w+): ([^,]+),", source.text.split(begin)[1].split("}")[0]))
        rows[name] = (*(source.value(fields[key]) for key in ("start", "size", "unit")), fields["rule"])
    rules = {"Rule::ReadOnly": W.ACCESS_READ_ONLY, "Rule::Whole": W.ACCESS_WHOLE, "Rule::Range": W.ACCESS_UNITS,
             "Rule::RangeUnfrozen": W.ACCESS_UNITS_FLAG}
    return {re.sub(r"(?<!^)([A-Z])", r"_\1", name).lower(): (*row[:3], rules[row[3]]) for name, row in rows.items()}


def loader_values():
    image, boot = Source("fpga_image.rs"), Source("bootwrite.rs")
    layout = Source("layout.rs", image=image)
    areas = Source("areas.rs", CALIBRATION=layout.CALIBRATION, FLASH_BASE=layout.FLASH_BASE)
    formats, engine = Source("formats.rs", FLASH_BASE=layout.FLASH_BASE), Source("engine/mod.rs")
    base = layout.FLASH_BASE
    values = {
        "FLOOR_MV": Source("battery.rs").FLASH_MIN_READING_MV, "FLASH_BASE": base, "PAGE": layout.PAGE,
        "APP_AT": layout.APP_BASE - base, "APP_BASE": layout.APP_BASE, "BOOT_BYTES": layout.APP_BASE - base,
        "RECORD_AT": layout.RECORD - base, "APP_MAX": layout.APP_MAX, "RECORD_PAGE": layout.RECORD_PAGE - layout.APP_BASE,
        "RAM_START": layout.RAM_START, "RAM_END": layout.RAM_END, "ORIGINAL_BOOTLOADER_END": layout.ORIGINAL_BOOTLOADER_END,
        "INTERNAL_BYTES": layout.CALIBRATION.stop - base, "OPT_ADDRESS": layout.OPT.start, "OPT_BYTES": len(layout.OPT),
        "FPGA_BLOCK": image.BLOCK, "FPGA_HEADER_BYTES": image.HEADER_BYTES, "SPI1_SIZE": image.SPI1_SIZE, "WINDOW": engine.WINDOW,
        "BOOTLOADER_MAX": boot.BOOTLOADER_MAX, "RECORD_MAGIC": struct.pack("<I", formats.APP_MAGIC),
        "MARKER_AT": formats.BOOT_MARKER_AT - base, "MARKER": struct.pack("<2I", *formats.BOOT_MARKER),
        "ORIGINAL_CODE_BYTES": formats.ORIGINAL_CODE_BYTES, "ORIGINAL_CODE_CRC": formats.ORIGINAL_CODE_CRC,
        "ORIGINAL_APP_BASE": Source("app_start.rs").ORIGINAL_APP_BASE,
    }
    return values | {"area " + name: row for name, row in loader_areas(layout, areas).items()}


def model_values():
    unit = M.Unit.real()
    owners = {"FLOOR_MV": battery.FLASH_FLOOR, "SPI1_SIZE": len(unit.memory["spi1"])}
    owners |= {name: getattr(flashmap, name) for name in ("FLASH_BASE", "APP_BASE", "BOOTLOADER_MAX", "ORIGINAL_APP_BASE")}
    owners |= {name: getattr(M, name) for name in loader_values() if hasattr(M, name)}
    return owners | {"area " + name: (*row[3:], row[2]) for name, row in unit.areas.items()}


def differing(mine, loader):
    return sorted(name for name in mine.keys() | loader.keys() if name not in mine or name not in loader or mine[name] != loader[name])


def planted(value):
    """A value of the same form, one step beside `value`."""
    if isinstance(value, tuple):
        return (*value[:-1], value[-1] + 1)
    return value[::-1] if isinstance(value, bytes) else value + 1


def test_constants_and_areas_are_those_of_the_loader_source():
    mine, loader = model_values(), loader_values()
    assert differing(mine, loader) == [], [(name, mine.get(name), loader.get(name)) for name in differing(mine, loader)]
    for name, value in mine.items():
        assert differing(mine | {name: planted(value)}, loader) == [name], name


def refused(name, fn):
    """`fn` ends with the loader's refusal `name`."""
    try:
        fn()
    except R.Refused as err:
        assert W.REASONS[err.reason] == name, W.REASONS[err.reason]
        return
    raise AssertionError("not refused: %s" % name)


def test_fpga_image_loses_block_0_first_and_gets_its_header_last():
    """stream.rs pre_erase_mark, write_mark: block 0 is equal, one byte of block 1 is not."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        unit, model, image = port.model.unit, port.model, bytearray(fpga_blob(70000, 71))
        session.write_area("fpga_a", bytes(image))
        image[-1] ^= 1
        model.erased, model.programmed, seen = [], [], []

        def look(command, offset):
            if command == "WRITE" and offset >= UNIT64K:
                seen.append((unit.bytes_of("fpga_a", 0, 64), unit.bytes_of("fpga_a", 64, 4032)))
        model.on_piece = look
        session.write_area("fpga_a", bytes(image))
        assert model.erased == [("fpga_a", 0), ("fpga_a", UNIT64K)], model.erased
        assert seen and set(seen) == {(b"\xFF" * 64, bytes(image[64:4096]))}
        assert unit.bytes_of("fpga_a", 0, len(image)) == image and not model.unfinished


def test_cut_fpga_write_loses_block_0_again_when_it_is_resumed():
    with tempfile.TemporaryDirectory() as tmp:
        faults = M.Faults()
        port, session = proven_session(tmp, faults=faults)
        port.model.on_piece = half_cut(faults, lambda: port)
        image = fpga_blob(150000, 72)
        session.write_area("fpga_a", image)
        assert port.reopened == 1 and port.model.erased.count(("fpga_a", 0)) == 2, port.model.erased
        assert port.model.unit.bytes_of("fpga_a", 0, len(image)) == image


def test_equal_last_fpga_block_keeps_what_lies_behind_its_last_window():
    """stream.rs block_dirty: windows behind the end of the image are not compared, so such an image is equal and nothing is written."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        unit, model, image = port.model.unit, port.model, fpga_blob(70000, 73)
        session.write_area("fpga_a", image)
        unit.put("fpga_a", 2 * UNIT64K - 4, b"user")
        model.erased = []
        session.write_area("fpga_a", image)
        assert model.erased == [] and unit.bytes_of("fpga_a", 2 * UNIT64K - 4, 4) == b"user"


def test_write_uses_up_its_check():
    """stream.rs open: the second WRITE of the same stream needs a CHECK of its own; a CHECK that begins forgets the one before."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        data = blob(5000, 74)
        session.write_area("drive", data)
        refused("NotChecked", lambda: session.stream("WRITE", "drive", 0, 0, data))
        session.stream("CHECK", "drive", 0, 0, data)
        port.model.stream_glitch[("CHECK", 0)] = 1
        refused("CrcMismatch", lambda: session.stream("CHECK", "drive", 0, 0, data))
        refused("NotChecked", lambda: session.stream("WRITE", "drive", 0, 0, data))


def test_commit_needs_an_app_that_starts():
    """commit.rs may_replace: ours = an app that is valid by its record, original = the vectors of an app."""
    for layout, at in (("ours", M.APP_AT + 100), ("ours", M.RECORD_AT + 4), ("original", M.ORIGINAL_APP_AT + 3)):
        with tempfile.TemporaryDirectory() as tmp:
            unit = M.Unit.small(layout)
            unit.memory["internal"][at] ^= 1
            port, session = proven_session(tmp, unit)
            before = bytes(unit.memory["internal"])
            refused("NotReady", lambda: session.boot_image(boot_blob(5000, 75)))
            assert bytes(unit.memory["internal"]) == before


def test_bootloader_ends_below_its_area():
    """bootwrite.rs BOOTLOADER_MAX."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        refused("OutOfRange", lambda: session.stream("BOOT", "boot", 0, 0, boot_blob(flashmap.BOOTLOADER_MAX + 1, 76)))
        assert port.model.executed["COMMIT"] == 0
        assert "confirmed" in session.boot_image(boot_blob(flashmap.BOOTLOADER_MAX, 77))


def piece(session, command, area, offset, data, total=None):
    """One data piece of the stream `total` (default: `data` is the whole stream), sent alone."""
    total = data if total is None else total
    head = struct.pack("<BBIIII", W.AREAS[area], 0, 0, offset, len(total), zlib.crc32(total))
    return session.ask(command, head + data)


def test_piece_without_an_open_stream_is_refused():
    """stream.rs feed, commit.rs boot_piece."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        data = boot_blob(3000, 80)
        for command, area in (("CHECK", "drive"), ("WRITE", "drive"), ("BOOT", "boot")):
            refused("WrongPhase", lambda: piece(session, command, area, 1000, data[1000:2000], data))


def test_image_without_the_form_of_ours_is_refused():
    """stream.rs form_check, commit.rs is_our_bootloader: NotReady when the whole image is in, nothing is written."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        for command, area, whole, at in (("CHECK", "app", app_blob(3000, 81), 4), ("CHECK", "fpga_a", fpga_blob(70000, 81), 0x3F),
                                         ("BOOT", "boot", boot_blob(3000, 81), 4), ("BOOT", "boot", boot_blob(3000, 81), M.MARKER_AT)):
            wrong = bytearray(whole)
            wrong[at] ^= 1
            session.stream(command, area, 0, 0, whole)
            refused("NotReady", lambda: session.stream(command, area, 0, 0, bytes(wrong)))
        assert not port.model.erased and port.model.boot_ready is None


def test_short_images_are_out_of_range():
    """stream.rs bounds."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        refused("OutOfRange", lambda: session.stream("CHECK", "app", 0, 0, app_blob(8)[:7]))
        refused("OutOfRange", lambda: session.stream("CHECK", "fpga_a", 0, 0, fpga_blob(64)[:63]))
        session.stream("CHECK", "fpga_a", 0, 0, fpga_blob(64))


def test_layout_and_flag_are_asked_for_a_write_after_its_check():
    """stream.rs open, write_gate: on the original layout a CHECK passes and a WRITE without one is NotChecked, with one ReadOnly."""
    for layout, area, data in (("original", "drive", blob(5000, 82)), ("ours", "fpga_b", fpga_blob(5000, 82))):
        with tempfile.TemporaryDirectory() as tmp:
            port, session = proven_session(tmp, M.Unit.small(layout))
            refused("NotChecked", lambda: session.stream("WRITE", area, 0, 0, data))
            session.stream("CHECK", area, 0, 0, data)
            refused("ReadOnly", lambda: session.stream("WRITE", area, 0, 0, data))


def test_app_that_starts_alone_is_not_overwritten():
    """stream.rs write_gate: page 0 holds the vectors of a valid app, as after a fault of COMMIT."""
    with tempfile.TemporaryDirectory() as tmp:
        unit, app = M.Unit.small(), app_blob(3000, 83)
        unit.put("boot", 0, unit.bytes_of("app", 0, 8))
        port, session = proven_session(tmp, unit)
        session.stream("CHECK", "app", 0, 0, app)
        refused("NotReady", lambda: session.stream("WRITE", "app", 0, 0, app))
        assert not port.model.erased


def test_window_that_differs_from_the_check_is_refused_before_its_erase():
    """stream.rs process_unit: the detail is the offset of the window."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        data = blob(3 * 4096, 84)
        session.stream("CHECK", "drive", 0, 0, data)
        port.model.stream_glitch[("WRITE", 5 * W.PIECE_BYTES)] = 1
        before = port.model.unit.bytes_of("drive", 4096, 8192)
        try:
            session.stream("WRITE", "drive", 0, 0, data)
        except R.Refused as err:
            assert (W.REASONS[err.reason], err.detail) == ("CrcMismatch", 4096), err
        else:
            raise AssertionError("not refused")
        assert port.model.erased == [("drive", 0)] and port.model.unit.bytes_of("drive", 4096, 8192) == before


def test_flash_that_does_not_read_back_is_a_crc_mismatch():
    """stream.rs finalize: a unit loses a bit after it was written."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        data = blob(8192, 85)
        session.stream("CHECK", "drive", 0, 0, data)

        def damage(command, offset):
            if offset == 5 * W.PIECE_BYTES:
                port.model.unit.memory["drive"][100] ^= 1
        port.model.on_piece = damage
        refused("CrcMismatch", lambda: session.stream("WRITE", "drive", 0, 0, data))


def test_open_stream_keeps_the_crc_unit():
    """engine/mod.rs crc, proof, commit.rs commit: refused while a CHECK is open; PROOF also behind a passed one."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        boot, data = boot_blob(5000, 86), blob(5000, 86)
        session.stream("BOOT", "boot", 0, 0, boot)
        piece(session, "CHECK", "drive", 0, data[:1000], data)
        proof = struct.pack("<I", zlib.crc32(port.model.unit.memory["internal"]))
        for kind, payload in (("COMMIT", struct.pack("<II", len(boot), zlib.crc32(boot))), ("PROOF", proof),
                              ("CRC", struct.pack("<BII", W.AREAS["drive"], 0, 4))):
            refused("WrongPhase", lambda: session.ask(kind, payload))
        session.stream("CHECK", "drive", 0, 0, data)
        refused("WrongPhase", lambda: session.ask("PROOF", proof))


def test_reads_of_the_internal_flash_are_whole_words():
    """layout.rs read_ok; engine/mod.rs read_reason: a length above the area is malformed."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        refused("OutOfRange", lambda: session.ask("CRC", struct.pack("<BII", W.AREAS["app"], 2, 4)))
        refused("BadPayload", lambda: session.ask("CRC", struct.pack("<BII", W.AREAS["opt"], 0, M.OPT_BYTES + 4)))


def test_host_tool_refuses_a_long_bootloader_before_it_is_sent():
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        try:
            session.boot_image(boot_blob(flashmap.BOOTLOADER_MAX + 1, 87))
        except R.Failure as err:
            assert "at most %d bytes" % flashmap.BOOTLOADER_MAX in str(err), err
        else:
            raise AssertionError("not refused")
        assert port.model.executed["BOOT"] == 0


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("no arguments are taken")
    run_tests(globals(), "ramloader_model_test")
