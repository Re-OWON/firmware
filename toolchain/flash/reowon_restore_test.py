#!/usr/bin/env python3
"""`reowon.mjs restore` (rl_restore.js) as a user runs it, in the form of reowon_test.py: a Node process on a pseudo terminal, behind which
the model of the loader answers. The model does not know the way back, so the pieces with the original flag are answered here (WayBack)
and kept: the cases judge what the tool SENDS (flag, order, ranges, bytes) and what it refuses and tells, not what a loader writes; that is
the emulator's part. Each mutant of the last case must fail its own case.
Reads: the tool and its serial package. Writes: temporary directories. Opens no port of a scope. Exit 0 all passed, 1 not, 2 on an argument.
Run: python3 -I toolchain/flash/reowon_restore_test.py"""
import contextlib
import json
import os
import re
import shutil
import signal
import struct
import sys
import tempfile
import time
import traceback

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import flashmap  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_wire as W  # noqa: E402
from reowon_test import NODE, TOOL, PtyLoader, node, one_sentence  # noqa: E402
from reowon_test import options, reowon, saved_files, stopped  # noqa: E402

ORIGINAL_FLAG = 2                    # ramloader/src/protocol/request.rs:21 ORIGINAL
# ramloader/README.md "Way back": stream 2 and 3 in internal.bin
APP_AT, RECORD_AT = flashmap.ORIGINAL_APP_BASE - flashmap.FLASH_BASE, 0x7CFF0
# area, flags, start, offset, total, crc: ramloader/README.md CHECK / WRITE, rl_session.js `stream`
HEAD = struct.Struct("<BBIIII")
FLASH_FAULT = 12                     # ramloader/README.md "Error reply"


class WayBack(PtyLoader):
    """The model, but a CHECK or WRITE piece with the original flag is answered here and its stream kept in `streams`
    ([command, area, start, bytes]). The model gets a STATUS with the same sequence number in its place (its reply is dropped).
    `fault`: (command, area, piece number) answered with FlashFault."""

    def __init__(self, unit, fault=None):
        super().__init__(unit)
        self.streams, self.flags, self.fault, self.pieces = [], set(), fault, 0

    def answer(self, data):
        for kind, seq, payload in self.requests.feed(data):
            name = W.KIND_NAMES[kind]
            self.kinds.append(name)
            flagged = name in ("CHECK", "WRITE") and len(payload) >= HEAD.size and payload[1] & ORIGINAL_FLAG
            if name in ("CHECK", "WRITE"):
                self.flags.add(payload[1])
            frames = [frame for frame, _cost in self.model.feed(W.encode(W.KINDS["STATUS"], seq) if flagged else W.encode(kind, seq, payload))]
            if flagged:
                frames = [self.way_back(kind, name, seq, payload)]
            for frame in frames:
                frame = self.on_reply(name, frame, self.kinds.count(name))
                if frame == b"":
                    self.unplug()
                    return
                if frame is not None:
                    os.write(self.master, frame)

    def way_back(self, kind, name, seq, payload):
        """The reply to a piece: next offset u32 and stage u8, 1 at the end of the stream (ramloader/src/protocol/reply.rs Progress; the
        reader is rl_session.js:178). The error reply: reason u8, request kind u8, detail u32 under kind 0xFF (ramloader/README.md "Error reply")."""
        area, _flags, start, offset, total, _crc = HEAD.unpack_from(payload)
        piece, area = payload[HEAD.size:], W.AREA_NAMES[area]
        if offset == 0:
            self.streams.append([name, area, start, bytearray()])
            self.pieces = 0
        stream = self.streams[-1]
        assert stream[:3] == [name, area, start] and offset == len(stream[3]), (stream[:3], name, area, start, offset)
        self.pieces += 1
        if self.fault == (name, area, self.pieces):
            return W.encode(0xFF, seq, struct.pack("<BBI", FLASH_FAULT, kind, 0x08000000 + offset))
        stream[3] += piece
        end = offset + len(piece)
        return W.encode(kind | W.REPLY_FLAG, seq, struct.pack("<IB", end, end == total))


@contextlib.contextmanager
def installed_unit(fault=None):
    """A unit that had the original firmware, with the backup of then (`original`), our firmware installed, and the backup of now (`now`).
    Gives (loader, paths, unit)."""
    unit = M.Unit.small("original")
    with tempfile.TemporaryDirectory() as tmp:
        paths = saved_files(tmp) | {"original": os.path.join(tmp, "original"), "now": os.path.join(tmp, "now"), "tmp": tmp}
        with PtyLoader(unit) as loader:
            assert reowon(loader, "backup", paths["original"]).returncode == 0
            run = reowon(loader, "install", "--backup", paths["original"], *options(paths, "boot", "app", "pin"))
            assert run.returncode == 0 and unit.layout() == "ours", run.stderr
        with WayBack(unit, fault) as loader:
            assert reowon(loader, "backup", paths["now"]).returncode == 0
            loader.kinds.clear()
            yield loader, paths, unit


def restore(loader, paths, tool=TOOL, original="original", now="now"):
    return reowon(loader, "restore", paths[original], "--backup", paths[now], "--pin", paths["pin"], tool=tool)


def file_of(paths, backup, name):
    with open(os.path.join(paths[backup], name), "rb") as f:
        return f.read()


def nothing_sent(loader):
    assert not {"CHECK", "WRITE", "BOOT", "COMMIT", "RESET"} & set(loader.kinds), loader.kinds


def the_three_streams(tool=TOOL):
    with installed_unit() as (loader, paths, unit):
        run = restore(loader, paths, tool)
        assert run.returncode == 0 and run.stderr == "", (run.stdout, run.stderr)
        internal, fpga = file_of(paths, "original", "internal.bin"), file_of(paths, "original", "fpga.bin")
        slot = unit.areas["fpga_a"][4]
        want = [("fpga_a", 0, fpga[:slot]), ("app", APP_AT - 0x6000, internal[APP_AT:RECORD_AT]), ("boot", 0, internal[:APP_AT])]
        got = [(command, area, start, bytes(data)) for command, area, start, data in loader.streams]
        order = [row[:3] for row in got]
        assert order == [(command, area, start) for area, start, _ in want for command in ("CHECK", "WRITE")], "order %r" % order
        for i, (area, _start, data) in enumerate(want):
            for command, _, _, sent in got[2 * i:2 * i + 2]:
                assert len(sent) == len(data), "range of %s %s: %d bytes, wanted %d" % (command, area, len(sent), len(data))
                assert sent == data, "bytes of %s %s" % (command, area)
        assert loader.flags == {ORIGINAL_FLAG}, "flags %r" % loader.flags
        assert loader.kinds.count("PROOF") == 1 and "RESET" not in loader.kinds, loader.kinds
        assert run.stdout.count("Wrote ") == 3 and "0x0807CFF0 are not restored" in run.stdout, run.stdout
        assert run.stdout.endswith("Switch the scope off and on: it starts the original firmware.\n"), run.stdout


def test_restore_sends_fpga_slot_a_the_app_and_the_bootloader_with_the_original_flag():
    the_three_streams()


def both_backups_of_another_unit(tool=TOOL):
    with installed_unit() as (loader, paths, unit):
        unit.chip_id ^= 0x100
        one_sentence(restore(loader, paths, tool), "of another unit")
        nothing_sent(loader)


def test_a_backup_of_another_unit_is_refused():
    both_backups_of_another_unit()
    with installed_unit() as (loader, paths, unit):
        path = os.path.join(paths["original"], "manifest.json")
        with open(path, encoding="utf-8") as f:
            record = json.load(f)
        record["chip_id"] = "%08x" % (unit.chip_id ^ 0x100)
        with open(path, "w", encoding="utf-8") as f:
            json.dump(record, f)
        one_sentence(restore(loader, paths), "two different units")
        assert loader.kinds == [], loader.kinds


def test_a_first_backup_without_the_original_firmware_is_refused_before_the_port_is_opened():
    with installed_unit() as (loader, paths, _unit):
        one_sentence(restore(loader, paths, original="now"), "does not hold the original firmware", "bootloader is another one")
        assert loader.kinds == [], loader.kinds


def test_a_missing_or_changed_file_is_refused_before_the_port_is_opened():
    for backup in ("original", "now"):
        with installed_unit() as (loader, paths, _unit):
            path = os.path.join(paths[backup], "internal.bin")
            data = bytearray(file_of(paths, backup, "internal.bin"))
            data[APP_AT + 100] ^= 1
            with open(path, "wb") as f:
                f.write(data)
            one_sentence(restore(loader, paths), "is damaged: internal.bin", paths[backup])
            data[APP_AT + 100] ^= 1
            with open(path, "wb") as f:
                f.write(data)
            os.rename(os.path.join(paths[backup], "fpga.bin"), os.path.join(paths["tmp"], "away.bin"))
            one_sentence(restore(loader, paths), "No finished backup in " + paths[backup])
            assert loader.kinds == [], loader.kinds


def test_a_backup_that_is_not_the_present_flash_is_refused():
    with installed_unit() as (loader, paths, unit):
        unit.put("app", 20, bytes([unit.bytes_of("app", 20, 1)[0] ^ 1]))
        one_sentence(restore(loader, paths), "is not this scope's flash as it is now", paths["now"])
        nothing_sent(loader)


def test_a_low_battery_is_refused():
    with installed_unit() as (loader, paths, unit):
        unit.battery_mv = 3499
        one_sentence(restore(loader, paths), "battery is too low")
        nothing_sent(loader)
        assert "PROOF" not in loader.kinds, loader.kinds


def test_a_restore_without_both_folders_is_a_wrong_command_line():
    for args in (["restore"], ["restore", "a"], ["restore", "--backup", "b"], ["restore", "a", "b", "--backup", "c"],
                 ["restore", "a", "--backup", "b", "--boot", "c"]):
        run = node(TOOL, *args)
        assert run.returncode == 2 and run.stderr.startswith("usage: reowon.mjs"), (args, run.returncode, run.stderr)
    one_sentence(node(TOOL, "restore", "a", "--backup", "b"), "pin")


def pieces(length):
    return -(-length // 1004)        # rl_wire.js WIRE.PIECE_BYTES


def test_a_stop_says_what_is_written_and_whether_the_scope_may_be_switched_off():
    slot, app = pieces(M.Unit.small().areas["fpga_a"][4]), pieces(RECORD_AT - APP_AT)
    for at, number, words in (
            (("CHECK", 3), signal.SIGINT, ("Stopped. Nothing was written; the scope may be switched off",)),
            (("WRITE", 3), signal.SIGTERM, ("Stopped. With nothing whole written, FPGA slot A unfinished", "may be switched off", "our firmware")),
            (("WRITE", slot + 3), signal.SIGINT, ("FPGA slot A of the original firmware written, the app unfinished", "may be switched off", "rescue mode")),
            (("WRITE", slot + app + 3), signal.SIGINT, ("FPGA slot A and the app of the original firmware written, the bootloader unfinished",
                                                        "do not switch the scope off"))):
        with installed_unit() as (loader, paths, _unit):
            told = stopped(loader, at, number, "restore", paths["original"], "--backup", paths["now"], "--pin", paths["pin"])
            for word in (*words, "reowon.mjs restore %s --backup NEW_DIR --pin %s" % (paths["original"], paths["pin"])):
                assert word in told, (word, told)


def test_a_fault_of_the_flash_says_the_same_after_its_own_sentence():
    with installed_unit(fault=("WRITE", "boot", 4)) as (loader, paths, _unit):
        run = restore(loader, paths)
        one_sentence(run, "The flash did not take the data at address 0x", "the bootloader unfinished", "do not switch the scope off",
                     "reowon.mjs restore %s --backup NEW_DIR" % paths["original"])
        assert run.stdout.count("Wrote ") == 2, run.stdout


@contextlib.contextmanager
def changed_tool(name, good, bad):
    """A copy of the tool in which the text `good` of the file `name` is `bad`; gives the path of its reowon.mjs."""
    with tempfile.TemporaryDirectory() as tmp:
        core = os.path.join(tmp, "flash")
        os.mkdir(core)
        for beside in ("ramlaunch", "node_modules"):
            os.symlink(os.path.join(os.path.dirname(HERE), beside), os.path.join(tmp, beside))
        for other in os.listdir(HERE):
            if re.fullmatch(r"(rl_|reowon).*\.m?js", other):
                shutil.copy(os.path.join(HERE, other), core)
        path = os.path.join(core, name)
        with open(path, encoding="utf-8") as f:
            source = f.read()
        assert source.count(good) == 1, (name, good, source.count(good))
        with open(path, "w", encoding="utf-8") as f:
            f.write(source.replace(good, bad))
        yield os.path.join(core, "reowon.mjs")


MUTANTS = (
    ("flag bit 1 missing on WRITE", "rl_restore.js", 'return session.stream("WRITE", area, ORIGINAL_FLAG, start, data);',
     'return session.stream("WRITE", area, 0, start, data);', the_three_streams, r"The loader |^flags"),
    ("flag bit 1 missing on CHECK", "rl_restore.js", 'await session.stream("CHECK", area, ORIGINAL_FLAG, start, data);',
     'await session.stream("CHECK", area, 0, start, data);', the_three_streams, r"The loader |^flags"),
    ("order changed", "rl_restore.js", 'const ORDER = ["fpga_a", "app", "boot"];', 'const ORDER = ["fpga_a", "boot", "app"];', the_three_streams, r"^order "),
    ("range one byte short", "rl_restore.js", "internal.subarray(0, ORIGINAL.appAt)}", "internal.subarray(0, ORIGINAL.appAt - 1)}",
     the_three_streams, r"^range of CHECK boot"),
    ("app range one byte short", "rl_restore.js", "internal.subarray(ORIGINAL.appAt, ORIGINAL.recordAt)}",
     "internal.subarray(ORIGINAL.appAt, ORIGINAL.recordAt - 1)}",
     the_three_streams, r"^range of CHECK app"),
    ("other unit's backup accepted", "rl_session.js", "const isOfUnit = (manifest, hello) =>", "const isOfUnit = (manifest, hello) => true ||",
     both_backups_of_another_unit, r"^\(0, "),
)


def test_each_mutant_fails_its_own_case():
    for what, name, good, bad, case, want in MUTANTS:
        with changed_tool(name, good, bad) as tool:
            try:
                case(tool)
            except AssertionError as err:
                assert re.search(want, str(err)), (what, err)
                continue
            raise AssertionError("not seen: " + what)


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    if NODE is None:
        print("FAIL: node is not installed; reowon_restore_test.py runs reowon.mjs and never skips")
        return 1
    tests = [(name, fn) for name, fn in globals().items() if name.startswith("test_")]
    failed = 0
    for name, fn in tests:
        t0 = time.monotonic()
        try:
            fn()
            print("ok   %-85s %.2f s" % (name, time.monotonic() - t0))
        except Exception:  # noqa: BLE001     every case is run and told
            failed += 1
            print("FAIL %s\n%s" % (name, traceback.format_exc()))
    print("reowon_restore_test: %d of %d tests passed" % (len(tests) - failed, len(tests)))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
