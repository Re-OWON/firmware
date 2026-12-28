#!/usr/bin/env python3
"""`reowon.mjs restore` (rl_restore.js) as a user runs it, in the form of reowon_test.py: a Node process on a pseudo terminal, behind which
the model of the loader answers. The model does not know the way back, so the pieces with the original flag are answered here (WayBack),
kept, and put into the flash of the model in a simple form: the cases judge what the tool SENDS (flag, order, ranges, bytes), what it refuses
and what it tells of the flash it finds; how a loader writes is the emulator's part.
Each mutant of the last case must fail its own case.
Reads: a copy of the tool (reowon_rig.py) and its serial package. Writes: temporary directories. Opens no port of a scope.
Exit 0 all passed, 1 not, 2 on an argument.
Run: python3 -I toolchain/flash/reowon_restore_test.py"""
import contextlib
import json
import os
import re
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
from loader_on_pty import NODE  # noqa: E402
from reowon_rig import ModelOnPty, changed_tool, pinned_tool, release  # noqa: E402
from reowon_test import new_backup, node  # noqa: E402
from reowon_test import one_sentence, reowon, stopped  # noqa: E402

ORIGINAL_FLAG = 2                    # ramloader/src/protocol/request.rs:21 ORIGINAL
# ramloader/README.md "Way back": stream 2 and 3 in internal.bin
APP_AT, RECORD_AT = flashmap.ORIGINAL_APP_BASE - flashmap.FLASH_BASE, 0x7CFF0
# area, flags, start, offset, total, crc: ramloader/README.md CHECK / WRITE, rl_session.js `stream`
HEAD = struct.Struct("<BBIIII")
FLASH_FAULT = 12                     # ramloader/README.md "Error reply"


class WayBack(ModelOnPty):
    """The model, but a CHECK or WRITE piece with the original flag is answered here and its stream kept in `streams`
    ([command, area, start, bytes]). The model gets a STATUS with the same sequence number in its place (its reply is dropped).
    A WRITE changes the flash of the unit (`land`). `fault`: (command, area, piece number) answered with FlashFault.
    `busy(kind name, how many of this kind)`: true for a request that the loader does not take."""

    def __init__(self, unit, fault=None):
        super().__init__(unit)
        self.streams, self.flags, self.fault, self.pieces = [], set(), fault, 0
        self.busy = lambda name, count: False

    def answer(self, data):
        for kind, seq, payload in self.requests.feed(data):
            name = W.KIND_NAMES[kind]
            self.kinds.append(name)
            if self.busy(name, self.kinds.count(name)):
                continue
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
        if name == "WRITE":
            self.land(area, start, stream[3], end == total)
        return W.encode(kind | W.REPLY_FLAG, seq, struct.pack("<IB", end, end == total))


    def land(self, area, start, data, whole):
        """Nothing before the first window is full (ramloader_model.py WINDOW). Then the area is unfinished and the bytes that are written
        last are erased (ramloader/README.md "Way back"), of the app our record too; the whole stream is in the flash at its end."""
        unit, unfinished = self.model.unit, self.model.unfinished
        if whole:
            unit.put(area, start, bytes(data))
            unfinished.discard(area)
        elif len(data) >= M.WINDOW and area not in unfinished:
            unfinished.add(area)
            unit.put(area, start, b"\xFF" * (M.FPGA_BLOCK if area == "fpga_a" else M.PAGE))
            if area == "app":
                unit.put("internal", RECORD_AT, b"\xFF" * 16)


def same_loader(earlier):
    """The run of the loader that `earlier` held, on a new port: its RAM and the unit are as the last command left them."""
    loader = WayBack(earlier.model.unit)
    loader.model = earlier.model
    return loader


@contextlib.contextmanager
def installed_unit(fault=None):
    """A unit that had the original firmware, with the backup of then (`original`), our firmware installed, and the backup of now (`now`).
    Gives (loader, paths, unit)."""
    unit = M.Unit.small("original")
    with tempfile.TemporaryDirectory() as tmp:
        with ModelOnPty(unit) as loader:
            paths = {"tmp": tmp, "original": new_backup(loader, tmp)}
            run = reowon(loader, "install", release(tmp)[0], "--backup", paths["original"])
            assert run.returncode == 0 and unit.layout() == "ours", run.stderr
        with WayBack(unit, fault) as loader:
            paths["now"] = new_backup(loader, tmp)
            loader.kinds.clear()
            yield loader, paths, unit


def restore(loader, paths, tool=None, original="original", now="now"):
    return reowon(loader, "restore", paths[original], "--backup", paths[now], tool=tool)


def file_of(paths, backup, name):
    with open(os.path.join(paths[backup], name), "rb") as f:
        return f.read()


def nothing_sent(loader):
    assert not {"CHECK", "WRITE", "BOOT", "COMMIT", "RESET"} & set(loader.kinds), loader.kinds


def the_three_streams(tool=None):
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
        assert run.stdout.count("Wrote ") == 3, run.stdout
        assert run.stdout.endswith("all three parts. Switch the scope off and on: it starts the original firmware. The last 16 bytes of the app area "
                                   "stay erased; the backup holds other bytes there, and they are not written.\n"), run.stdout


def test_restore_sends_fpga_slot_a_the_app_and_the_bootloader_with_the_original_flag():
    the_three_streams()


def both_backups_of_another_unit(tool=None):
    with installed_unit() as (loader, paths, unit):
        unit.chip_id ^= 0x100
        one_sentence(restore(loader, paths, tool), "of another scope")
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
        one_sentence(restore(loader, paths), "two different scopes")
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
        run = node(pinned_tool(), *args)
        assert run.returncode == 2 and run.stderr.startswith("usage: reowon.mjs"), (args, run.returncode, run.stderr)


def pieces(length):
    return -(-length // 1004)        # rl_wire.js WIRE.PIECE_BYTES


SLOT, APP = pieces(M.Unit.small().areas["fpga_a"][4]), pieces(RECORD_AT - APP_AT)
LANDED = pieces(M.WINDOW)            # the first piece of a WRITE that changes the flash
BOOT_OPEN = ("With FPGA slot A and the app of the original firmware in the flash, the bootloader unfinished: do not switch the scope off, it may "
             "not start again; leave it on USB power, take a new backup")
NOT_READ = ("The state of the scope was not read: do not switch it off. Check the cable, then take a new backup into another folder "
            "and run 'reowon.mjs restore %s --backup NEW_DIR' with it.\n"
            "If 'status' gets no answer twice, with the USB cable plugged in again: INSTALL.md, \"When something is cut\".\n")
LAST_WAY = NOT_READ.splitlines()[1]


def stopped_restore(loader, paths, at, number=signal.SIGINT, tool=None, lines=1):
    return stopped(loader, at, number, "restore", paths["original"], "--backup", paths["now"], tool=tool, lines=lines)


def asked_after_the_stop(loader):
    """The requests since the last HELLO, which begins the reading of the state."""
    return set(loader.kinds[len(loader.kinds) - loader.kinds[::-1].index("HELLO"):])


def test_a_stop_says_what_is_in_the_flash_and_whether_the_scope_may_be_switched_off():
    nothing = ("Stopped. Nothing of the original firmware is in the flash; the scope may be switched off (it then starts the Re:OWON firmware)",)
    for at, number, words in (
            (("CHECK", 3), signal.SIGINT, nothing),
            (("WRITE", LANDED - 1), signal.SIGINT, nothing),
            (("WRITE", LANDED), signal.SIGTERM, ("Stopped. With nothing of the original firmware in the flash, FPGA slot A unfinished",
                                                 "may be switched off", "the Re:OWON firmware, without an image in FPGA slot A")),
            (("WRITE", SLOT + LANDED), signal.SIGINT, ("Stopped. With FPGA slot A of the original firmware in the flash, the app unfinished",
                                                       "may be switched off", "rescue mode")),
            (("WRITE", SLOT + APP + LANDED), signal.SIGINT, ("Stopped. " + BOOT_OPEN,))):
        with installed_unit() as (loader, paths, _unit):
            told = stopped_restore(loader, paths, at, number)
            for word in (*words, "reowon.mjs restore %s --backup NEW_DIR" % paths["original"]):
                assert word in told, (word, told)
            assert "--pin" not in told, told
            assert asked_after_the_stop(loader) == {"STATUS", "CRC", "READ"}, loader.kinds[-12:]


def test_a_second_restore_that_writes_nothing_says_what_the_first_one_left():
    with installed_unit() as (first, paths, _unit):
        stopped_restore(first, paths, ("WRITE", SLOT + APP + LANDED))
        with same_loader(first) as second:
            one_sentence(restore(second, paths), "is not this scope's flash as it is now", BOOT_OPEN)
            nothing_sent(second)
            paths["now"] = new_backup(second, paths["tmp"])
        with same_loader(second) as third:
            told = stopped_restore(third, paths, ("CHECK", 3))
            assert told.startswith("Stopped. " + BOOT_OPEN) and "WRITE" not in third.kinds, told


def test_a_link_that_is_gone_gives_the_sentence_of_a_state_that_was_not_read():
    for at in (("STATUS", 1), ("WRITE", SLOT + LANDED)):
        with installed_unit() as (loader, paths, _unit):
            loader.on_reply = lambda kind, frame, count, at=at: b"" if (kind, count) == at else frame
            run = restore(loader, paths)
            assert run.returncode == 1 and run.stderr.count("\n") == 2, (run.returncode, run.stderr)
            assert run.stderr.endswith(" " + NOT_READ % paths["original"]), run.stderr


def silent_in_the_bootloader(back_after_s, tool):
    """A restore whose loader answers nothing from a WRITE piece of the bootloader on, until
    `back_after_s` later (None: never again)."""
    with installed_unit() as (loader, paths, _unit):
        since = []

        def busy(kind, count):
            if kind == "WRITE" and count == SLOT + APP + LANDED + 1:
                since.append(time.monotonic())
            return bool(since) and (back_after_s is None or time.monotonic() - since[0] < back_after_s)

        loader.busy = busy
        run = restore(loader, paths, tool)
        assert since and run.returncode == 1 and "The link to the loader was lost while writing the bootloader" in run.stderr, run.stderr
        return run.stderr, NOT_READ % paths["original"]


def test_a_loader_silent_in_the_bootloader_gets_its_longest_piece_then_the_last_way():
    # One try per page in place of five: 10.3 s for the piece, 2 s and 3 s for the reconnect, then
    # 13 s or more for the state.
    with changed_tool("rl_wire.js", "UNIT_TRIES: 5,", "UNIT_TRIES: 1,") as tool:
        told, not_read = silent_in_the_bootloader(None, tool)
        assert told.endswith(" " + not_read) and told.count(LAST_WAY) == 1, told
        told, _ = silent_in_the_bootloader(20.0, tool)
        assert BOOT_OPEN in told and LAST_WAY not in told, told


def test_no_write_request_can_leave_while_the_state_is_read():
    reading = "const hello = session.hello, appBase ="
    for kind in ("WRITE", "BOOT", "COMMIT"):                             # rl_wire.js WRITE_KINDS
        change = 'await session.ask("%s", new Uint8Array(%d)); %s' % (kind, HEAD.size, reading)
        with changed_tool("rl_restore.js", reading, change) as tool, installed_unit() as (loader, paths, _unit):
            assert stopped_restore(loader, paths, ("CHECK", 3), tool=tool, lines=2) == "Stopped. " + NOT_READ % paths["original"]
            assert asked_after_the_stop(loader) == set() and kind not in loader.kinds, loader.kinds[-3:]


def test_a_fault_of_the_flash_says_the_same_after_its_own_sentence():
    with installed_unit(fault=("WRITE", "boot", LANDED + 1)) as (loader, paths, _unit):
        run = restore(loader, paths)
        assert LAST_WAY not in run.stderr
        one_sentence(run, "The flash did not take the data at address 0x", BOOT_OPEN, "reowon.mjs restore %s --backup NEW_DIR" % paths["original"])
        assert run.stdout.count("Wrote ") == 2, run.stdout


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
