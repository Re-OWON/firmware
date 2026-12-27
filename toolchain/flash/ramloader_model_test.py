#!/usr/bin/env python3
"""ramloader_model.py keeps the write rules of the loader source (hds307s/ramloader/src/engine): an FPGA image loses block 0 first and gets
its header last, a WRITE uses up its CHECK, COMMIT on our layout needs a valid app, a bootloader has at most BOOTLOADER_MAX bytes.
Reads the model through the host tool. Writes: temporary directories only. No port is opened, no scope is touched. rc 0 = PASS.
Run: python3 -I toolchain/flash/ramloader_model_test.py (cwd hds307s/)."""
import os
import sys
import tempfile

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import ramloader as R  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_test import UNIT64K, blob, boot_blob, half_cut, proven_session, run_tests  # noqa: E402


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
        unit, model, image = port.model.unit, port.model, bytearray(blob(70000, 71))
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
        image = blob(150000, 72)
        session.write_area("fpga_a", image)
        assert port.reopened == 1 and port.model.erased.count(("fpga_a", 0)) == 2, port.model.erased
        assert port.model.unit.bytes_of("fpga_a", 0, len(image)) == image


def test_equal_last_fpga_block_keeps_what_lies_behind_its_last_window():
    """stream.rs block_dirty: windows behind the end of the image are not compared, so such an image is equal and nothing is written."""
    with tempfile.TemporaryDirectory() as tmp:
        port, session = proven_session(tmp)
        unit, model, image = port.model.unit, port.model, blob(70000, 73)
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
        refused("OutOfRange", lambda: session.boot_image(boot_blob(M.BOOTLOADER_MAX + 1, 76)))
        assert port.model.executed["COMMIT"] == 0
        assert "confirmed" in session.boot_image(boot_blob(M.BOOTLOADER_MAX, 77))


if __name__ == "__main__":
    if len(sys.argv) != 1:
        sys.exit("no arguments are taken")
    run_tests(globals(), "ramloader_model_test")
