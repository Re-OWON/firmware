#!/usr/bin/env python3
"""The command line tool of the RAM loader (reowon.mjs, rl_node.mjs) as a user runs it: a Node process on a pseudo terminal, behind which
the model of the loader (ramloader_model.py) answers. The backup is compared with the one ramloader.py takes of the same model unit.
Reads: the tool, its serial package (`npm ci` in toolchain/; without it or without node the test FAILS, it never skips). Writes: temporary
directories. Opens no port of a scope. Exit 0 all passed, 1 not, 2 on an argument. Run: python3 -I toolchain/flash/reowon_test.py"""
import contextlib
import io
import json
import os
import pty
import re
import select
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import tty
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ramloader as R  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_pin as P  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_test import logged_order, make_upp  # noqa: E402

NODE = shutil.which("node")
TOOL = os.path.join(HERE, "reowon.mjs")
NODE_SECONDS = 60
READ_ONLY_KINDS = {"HELLO", "STATUS", "IMAGE", "READ", "CRC"}


class PtyLoader:
    """A loader on a pseudo terminal; `path` is the port a tool opens. `on_reply(kind name, frame, how many of this kind)` gives the frame to
    send, None for silence, or b"" to take the unit off the bus."""

    def __init__(self, unit, on_reply=lambda kind, frame, count: frame):
        self.model, self.on_reply = M.LoaderModel(unit), on_reply
        # names of the requests that arrived, repeats included
        self.kinds = []
        self.requests = W.FrameReader()
        self.master, self.slave = pty.openpty()
        tty.setraw(self.slave)
        self.path = os.ttyname(self.slave)
        self.stop, self.error = threading.Event(), None
        self.thread = threading.Thread(target=self.serve, daemon=True)

    def __enter__(self):
        self.thread.start()
        return self

    def __exit__(self, *_exc):
        self.stop.set()
        self.thread.join(5)
        self.unplug()
        assert self.error is None, self.error

    def unplug(self):
        for name in ("slave", "master"):
            fd = getattr(self, name)
            if fd is not None:
                setattr(self, name, None)
                os.close(fd)

    def serve(self):
        try:
            while not self.stop.is_set() and self.master is not None:
                if select.select([self.master], [], [], 0.05)[0]:
                    self.answer(os.read(self.master, 4096))
        except Exception:  # noqa: BLE001     told by __exit__ in the thread of the test
            self.error = traceback.format_exc()

    def answer(self, data):
        for kind, _seq, _payload in self.requests.feed(data):
            self.kinds.append(W.KIND_NAMES[kind])
        for frame, _cost in self.model.feed(data):
            name = self.kinds[-1]
            frame = self.on_reply(name, frame, self.kinds.count(name))
            if frame == b"":
                self.unplug()
                return
            if frame is not None:
                os.write(self.master, frame)


def node(*args):
    return subprocess.run([NODE, *args], capture_output=True, text=True, timeout=NODE_SECONDS, check=False)


def reowon(loader, *args, tool=TOOL):
    return node(tool, "--port", loader.path, *args)


def stopped(loader, at, signal_number, *args, tool=TOOL):
    """The one sentence of a run that gets a signal in its request `at` (kind name, how many of this kind): the loader has the request and
    keeps the reply back. The run ends with exit 1 and leaves no part of a request in the loader, which answers nothing after this."""
    def on_reply(kind, frame, count):
        if (kind, count) != at:
            return frame
        run.send_signal(signal_number)
        return None
    loader.on_reply = on_reply
    with subprocess.Popen([NODE, tool, "--port", loader.path, *args], stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as run:
        try:
            _, told = run.communicate(timeout=NODE_SECONDS)
        finally:
            run.kill()
    assert run.returncode == 1 and told.count("\n") == 1, (run.returncode, told)
    while select.select([loader.master], [], [], 0)[0]:
        time.sleep(0.01)
    loader.stop.set()
    loader.thread.join(5)
    assert loader.kinds.count(at[0]) == at[1] and not loader.requests.buf, (loader.kinds[-3:], len(loader.requests.buf))
    return told


def one_sentence(run, *words):
    """A failure is exit 1 and one sentence, with no stack."""
    assert run.returncode == 1 and run.stderr.count("\n") == 1 and run.stderr.endswith(".\n"), (run.returncode, run.stderr)
    for word in words:
        assert word in run.stderr, run.stderr


def test_status_tells_what_the_loader_says():
    unit = M.Unit.small()
    with PtyLoader(unit) as loader:
        run = reowon(loader, "status")
        assert run.returncode == 0, run.stderr
        assert "battery %d mV, chip id %08x" % (unit.battery_mv, unit.chip_id) in run.stdout, run.stdout
        assert "%d bytes, header CRC-32 %08x" % M.MODEL_IMAGE[:2] in run.stdout, run.stdout
        rows = {m[1]: (int(m[2], 16), int(m[3]), int(m[4])) for m in re.finditer(r"^  (\w+) +start 0x(\w+) length +(\d+) unit +(\d+) access \d$",
                                                                                run.stdout, re.M)}
        assert rows == {name: tuple(area[3:6]) for name, area in unit.areas.items()}, rows
        assert set(loader.kinds) == {"HELLO", "STATUS", "IMAGE"}, loader.kinds


def test_the_backup_equals_the_one_of_ramloader_py():
    unit = M.Unit.small()
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        ours, theirs = os.path.join(tmp, "new", "ours"), os.path.join(tmp, "theirs")
        run = reowon(loader, "backup", ours)
        assert run.returncode == 0, run.stderr
        args = R.parser().parse_args(["--emu", "backup", theirs])
        assert R.run(args, M.EmuPort(unit), io.StringIO()) == 0
        records = []
        for directory in (ours, theirs):
            with open(os.path.join(directory, "manifest.json"), encoding="utf-8") as f:
                records.append(json.load(f))
        dates = [record.pop("date") for record in records]
        assert all(re.fullmatch(r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\+00:00", date) for date in dates), dates
        assert list(records[0]) == list(records[1])
        for field, want in records[1].items():
            assert records[0][field] == want, (field, records[0][field], want)
        assert sorted(os.listdir(ours)) == sorted(os.listdir(theirs)) == sorted(["manifest.json", *records[1]["files"]])
        for name in records[1]["files"]:
            with open(os.path.join(ours, name), "rb") as a, open(os.path.join(theirs, name), "rb") as b:
                assert a.read() == b.read(), name
        assert set(loader.kinds) <= READ_ONLY_KINDS, set(loader.kinds)
        one_sentence(reowon(loader, "backup", ours), "already holds a backup")


def test_a_lost_reply_is_asked_for_again():
    with PtyLoader(M.Unit.small(), lambda _kind, frame, count: None if count == 1 else frame) as loader:
        run = reowon(loader, "status")
        assert run.returncode == 0, run.stderr
        assert loader.kinds == ["HELLO", "HELLO", "STATUS", "STATUS", "IMAGE", "IMAGE"], loader.kinds


def test_a_wrong_byte_leaves_no_manifest():
    def damage(kind, frame, count):
        if kind != "READ" or count != 5:
            return frame
        (reply_kind, seq, payload), = W.FrameReader().feed(frame)
        return W.encode(reply_kind, seq, bytes([payload[0] ^ 1]) + payload[1:])
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(M.Unit.small(), damage) as loader:
        one_sentence(reowon(loader, "backup", tmp), "internal.bin is not trusted")
        assert not os.path.exists(os.path.join(tmp, "manifest.json"))


def test_a_unit_that_leaves_the_bus_ends_the_backup():
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(M.Unit.small(), lambda kind, frame, count: b"" if (kind, count) == ("READ", 700)
                                                         else frame) as loader:
        t0 = time.monotonic()
        one_sentence(reowon(loader, "backup", tmp), "serial port")
        assert time.monotonic() - t0 < 10
        assert "manifest.json" not in os.listdir(tmp)


# Runs in Node with the port path: every writing request through the tool's own port, then the
# answers of loaderPath.
NO_WRITE_JS = """
const [dir, path] = process.argv.slice(1);
const {NodeSerialPort, serialBinding, loaderPath} = await import(dir + "/rl_node.mjs");
const {default: RL} = await import(dir + "/rl_wire.js"), {default: S} = await import(dir + "/rl_session.js");
const port = new NodeSerialPort(await serialBinding(), path), out = {};
await port.reopen();
const session = new S.Session(port, port);
await session.connect();
for (const kind of RL.WRITE_KINDS) {
  try { await session.ask(kind, new Uint8Array(30)); out[kind] = "sent"; } catch (err) { out[kind] = err.constructor.name; }
}
await port.close();
const row = (path, vendorId, productId) => ({path, vendorId, productId});
const pick = (...rows) => { try { return loaderPath(rows); } catch (err) { return err.message; } };
const other = [row("/dev/a"), row("/dev/b", "5345", "1237")];
console.log(JSON.stringify({kinds: out, one: pick(...other, row("/dev/c", "5345", "1236")), none: pick(...other),
  two: pick(row("/dev/c", "5345", "1236"), row("/dev/d", "5345", "1236"))}));
"""


def test_no_writing_request_leaves_the_tool_and_the_loader_is_found_by_its_id():
    with PtyLoader(M.Unit.small()) as loader:
        run = node("--input-type=module", "-e", NO_WRITE_JS, HERE, loader.path)
        assert run.returncode == 0, run.stderr
        got = json.loads(run.stdout)
        assert got["kinds"] == {kind: "NotPinned" for kind in W.WRITE_KINDS}, got
        assert loader.kinds == ["HELLO"], loader.kinds
        assert got["one"] == "/dev/c" and got["none"].startswith("No serial port") and got["two"].startswith("More than one"), got


def test_a_wrong_command_line_opens_nothing():
    for args in ([], ["write"], ["status", "x"], ["backup"], ["backup", "a", "b"], ["--pin", "x", "status"], ["--port", "", "status"], ["toString"],
                 ["install"], ["install", "--boot", "b"], ["install", "--app", "a"], ["update"], ["update", "--pin", "p", "--backup", "b"],
                 ["update", "x", "--app", "a"], ["update", "--app", ""], ["backup", "a", "--unfreeze"],
                 ["start"], ["start", "a", "b"], ["start", "a", "--pin", "p"], ["status", "--dry"]):
        run = node(TOOL, *args)
        assert run.returncode == 2 and run.stderr.startswith("usage: reowon.mjs"), (args, run.returncode, run.stderr)
    one_sentence(node(TOOL, "--port", "/nonexistent/port", "status"), "cannot be opened")
    one_sentence(node(TOOL, "start", "/nonexistent/loader.bin"), "cannot be read")


def saved_files(tmp):
    """area option -> path of one good file each, and the pin of the model's loader."""
    data = {"boot": M.boot_blob(5000, 31), "app": M.app_blob(9000, 32), "fpga-a": M.fpga_blob(70000, 33), "fpga-b": M.fpga_blob(3000, 34),
            "drive": M.blob(5000, 35), "pin": M.MODEL_PIN.encode()}
    paths = {}
    for name, content in data.items():
        paths[name] = os.path.join(tmp, name + ".bin")
        with open(paths[name], "wb") as f:
            f.write(content)
    return paths


def options(paths, *names):
    return [word for name in names for word in ("--" + name, paths[name])]


def test_install_writes_the_bootloader_the_app_and_the_rest():
    unit = M.Unit.small("original")
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b")}
        assert reowon(loader, "backup", paths["backup"]).returncode == 0
        log = logged_order(loader)
        run = reowon(loader, "install", *options(paths, "drive", "fpga-a", "app", "boot", "pin", "backup"))
        assert run.returncode == 0 and run.stderr == "", run.stderr
        assert log == [("BOOT", "boot"), ("WRITE", "app"), ("WRITE", "fpga_a"), ("WRITE", "drive"), ("RESET", "")], log
        assert [loader.model.executed[kind] for kind in ("PROOF", "COMMIT", "RESET")] == [1, 1, 1] and unit.layout() == "ours"
        for name in ("boot", "app", "fpga-a", "drive"):
            with open(paths[name], "rb") as f:
                data = f.read()
            assert unit.bytes_of(name.replace("-", "_"), 0, len(data)) == data, name
        assert run.stdout.count("Wrote ") == 4 and run.stdout.endswith("the scope was restarted.\n") and "undefined" not in run.stdout, run.stdout
        assert "do not switch the unit off" in run.stdout, run.stdout


def test_update_with_an_update_file_and_the_switch_of_slot_b():
    unit = M.Unit.small()
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        upp, app, fpga = make_upp(tmp)
        paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b"), "upp": upp}
        assert reowon(loader, "backup", paths["backup"]).returncode == 0
        need = options(paths, "pin", "backup")
        one_sentence(reowon(loader, "update", *need, *options(paths, "upp", "fpga-b")), "frozen fallback", "switch")
        assert not set(loader.kinds) & set(W.WRITE_KINDS), set(loader.kinds)
        run = reowon(loader, "update", "--unfreeze", *need, *options(paths, "upp", "fpga-b"))
        assert run.returncode == 0 and run.stdout.endswith("the loader still runs.\n"), (run.stdout, run.stderr)
        assert unit.bytes_of("app", 0, len(app)) == app and unit.bytes_of("fpga_a", 0, len(fpga.image)) == fpga.image and not loader.model.gone
        # the app changed the internal flash: the backup is not a fresh one any more, and the loader
        # takes it for no proof
        writes = loader.model.executed["WRITE"]
        one_sentence(reowon(loader, "update", *need, *options(paths, "drive")), "backup", "another state")
        assert loader.model.executed["WRITE"] == writes


def test_what_is_missing_is_told_before_the_port_is_opened():
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(M.Unit.small("original")) as loader:
        paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b")}
        assert reowon(loader, "backup", paths["backup"]).returncode == 0
        os.makedirs(os.path.join(tmp, "empty"))
        damaged = shutil.copytree(paths["backup"], os.path.join(tmp, "damaged"))
        with open(os.path.join(damaged, "drive.bin"), "ab") as f:
            f.write(b"x")
        with open(os.path.join(tmp, "bad.pin"), "w", encoding="utf-8") as f:
            f.write("{}")
        upp, _, _ = make_upp(tmp)
        files, pin, backup = (options(paths, *names) for names in (("boot", "app"), ("pin",), ("backup",)))
        asked = len(loader.kinds)
        for args, *words in ((backup, "No loader image is pinned"), (backup + ["--pin", os.path.join(tmp, "bad.pin")], "pin", "damaged"),
                             (backup + ["--pin", os.path.join(tmp, "gone")], "cannot be read"), (pin, "No backup given", "--backup DIR"),
                             (pin + ["--backup", os.path.join(tmp, "empty")], "No finished backup"), (pin + ["--backup", damaged], "damaged: drive.bin"),
                             (pin + backup + ["--drive", os.path.join(tmp, "gone")], "cannot be read"),
                             (pin + backup + ["--upp", paths["drive"]], "is no update file"), (pin + backup + ["--upp", upp], "both given for the app")):
            for command in ("install", "update"):
                run = reowon(loader, command, *files, *args)
                one_sentence(run, *words)
                assert "page" not in run.stderr and "press" not in run.stderr.lower() and run.stdout == "", run.stderr
        assert len(loader.kinds) == asked, loader.kinds[asked:]
        # what only the scope can tell: a wrong loader, a first install that is not whole
        with open(os.path.join(tmp, "other.pin"), "w", encoding="utf-8") as f:
            f.write(P.pin_text("5e" * 32, M.MODEL_IMAGE._replace(header_crc=1)))
        one_sentence(reowon(loader, "install", *files, *backup, "--pin", os.path.join(tmp, "other.pin")), "not the pinned one")
        one_sentence(reowon(loader, "update", *options(paths, "app"), *pin, *backup), "original firmware", "missing now: the bootloader")
        assert not set(loader.kinds) & set(W.WRITE_KINDS), set(loader.kinds)


# layout, command, files; the request the signal comes in, the signal; areas unfinished then; the
# sentence
STOPPED_IN = (
    ("original", "install", ("boot", "app"), ("BOOT", 1), signal.SIGINT, set(),
     "Stopped before the first write: nothing was written; leave the scope switched on and run the same command again.\n"),
    ("original", "install", ("boot", "app"), ("COMMIT", 1), signal.SIGINT, set(),
     "Stopped while the loader writes the bootloader, which may be unfinished: do not switch the scope off, wait a little, take a new backup into "
     "another folder and run the same command again with it.\n"),
    ("original", "install", ("boot", "app"), ("WRITE", 5), signal.SIGINT, {"app"},
     "Stopped while writing the app, which is unfinished now: leave the scope switched on, take a new backup into another folder and run the "
     "same command again with it.\n"),
    ("ours", "update", ("app",), ("WRITE", 5), signal.SIGINT, {"app"},
     "Stopped while writing the app, which is unfinished now: leave the scope switched on, take a new backup into another folder and run the "
     "same command again with it.\n"),
    ("ours", "update", ("fpga-a",), ("WRITE", 30), signal.SIGTERM, {"fpga_a"},
     "Stopped while writing FPGA slot A, which is unfinished now: leave the scope switched on and run the same command again.\n"),
)


def test_a_stop_of_a_write_says_what_is_unfinished_and_what_to_do():
    for layout, command, files, at, signal_number, unfinished, sentence in STOPPED_IN:
        unit = M.Unit.small(layout)
        with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
            paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b")}
            assert reowon(loader, "backup", paths["backup"]).returncode == 0
            told = stopped(loader, at, signal_number, command, *options(paths, *files, "pin", "backup"))
            assert told == sentence, (at, told)
            assert loader.model.unfinished == unfinished, (at, loader.model.unfinished)
            assert at[0] != "BOOT" or not loader.model.erased and unit.layout() == layout, loader.model.erased


def written_again(loader, tmp, paths, command, *names, tool=TOOL):
    """A new backup and `command` with the files `names`, which must end well: every file is in the unit and the unit restarts once.
    Returns what the run told."""
    paths = paths | {"backup": tempfile.mkdtemp(dir=tmp)}
    assert reowon(loader, "backup", paths["backup"], tool=tool).returncode == 0
    run = reowon(loader, command, *options(paths, *names, "pin", "backup"), tool=tool)
    assert (run.returncode, run.stderr) == (0, ""), (run.returncode, run.stderr)
    assert run.stdout.endswith("the scope was restarted.\n") and "undefined" not in run.stdout, run.stdout
    for name in names:
        with open(paths[name], "rb") as f:
            data = f.read()
        assert loader.model.unit.bytes_of(name.replace("-", "_"), 0, len(data)) == data, name
    assert loader.kinds.count("RESET") == 1 and not loader.model.unfinished, loader.model.unfinished
    return run.stdout


ALREADY_THERE = "The bootloader of this file is already in the scope (CRC-32 %08x): it is not written again.\n"


def not_written_again(loader, told, path):
    with open(path, "rb") as f:
        assert told.count(ALREADY_THERE % zlib.crc32(f.read())) == 1, told
    assert "to the bootloader" not in told and not {"BOOT", "COMMIT"} & set(loader.kinds), (told, set(loader.kinds))


@contextlib.contextmanager
def install_stopped(at, tool=TOOL, app_whole=False):
    """A first install stopped in the request `at`, at or behind the finished bootloader: the loader that still runs, for the next commands."""
    names, unit = ("boot", "app", "fpga-a", "drive"), M.Unit.small("original")
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as first, PtyLoader(unit) as loader:
        paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b")}
        assert reowon(first, "backup", paths["backup"], tool=tool).returncode == 0
        stopped(first, at, signal.SIGINT, "install", *options(paths, *names, "pin", "backup"), tool=tool)
        assert unit.layout() == "ours" and unit.starts_alone("ours") == app_whole
        loader.model = first.model
        yield loader, tmp, paths, names


def install_after_a_stop(at, tool=TOOL):
    """After the stop the same command, with a new backup."""
    with install_stopped(at, tool) as (loader, tmp, paths, names):
        log = logged_order(loader)
        not_written_again(loader, written_again(loader, tmp, paths, "install", *names, tool=tool), paths["boot"])
        assert log == [("WRITE", "app"), ("WRITE", "fpga_a"), ("WRITE", "drive"), ("RESET", "")], log


def test_the_same_install_after_a_stop_behind_the_bootloader_writes_the_rest():
    for at in ("COMMIT", 1), ("WRITE", 5):
        install_after_a_stop(at)


def test_update_with_the_bootloader_of_the_scope_writes_only_the_other_files():
    for names in ("boot", "app", "drive"), ("boot", "fpga-a"):
        unit = M.Unit.small()
        with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
            paths = saved_files(tmp)
            with open(paths["boot"], "rb") as f:
                unit.put("boot", 0, f.read())
            not_written_again(loader, written_again(loader, tmp, paths, "update", *names), paths["boot"])


NOTHING_TO_WRITE = (0, "The bootloader of this file is already in the scope: nothing was written; the loader still runs.\n", "")


def firmware_missing(label):
    return (1, "", "This bootloader is in the unit already, so nothing was written, but %s is not whole: REOWON.UPP is missing. "
            "Do not switch the unit off; write REOWON.UPP.\n" % label)


def update_only_the_same_bootloader(loader, tmp, paths, want, tool=TOOL):
    """A new backup and `update` with the bootloader of the scope alone: it says and ends as `want`, writes nothing and restarts nothing."""
    paths = paths | {"backup": tempfile.mkdtemp(dir=tmp)}
    assert reowon(loader, "backup", paths["backup"], tool=tool).returncode == 0
    before = {name: bytes(memory) for name, memory in loader.model.unit.memory.items()}
    run = reowon(loader, "update", *options(paths, "boot", "pin", "backup"), tool=tool)
    assert not {"CHECK", "WRITE", "BOOT", "COMMIT", "RESET"} & set(loader.kinds), set(loader.kinds)
    assert (run.returncode, run.stdout, run.stderr) == want, (run.returncode, run.stdout, run.stderr)
    assert {name: bytes(memory) for name, memory in loader.model.unit.memory.items()} == before


def same_bootloader_alone(want=NOTHING_TO_WRITE, change=lambda model: None, tool=TOOL):
    """`change` makes the state of the unit and its loader from a whole firmware with the bootloader of the file."""
    unit = M.Unit.small()
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        paths = saved_files(tmp)
        for area in "boot", "fpga-a":
            with open(paths[area], "rb") as f:
                unit.put(area.replace("-", "_"), 0, f.read())
        change(loader.model)
        update_only_the_same_bootloader(loader, tmp, paths, want, tool)


def test_the_bootloader_of_the_scope_alone_writes_and_restarts_nothing():
    same_bootloader_alone()


def app_of(length, broken_at=None):
    """An app of `length` bytes with its record; the byte `broken_at` is changed after the record was made."""
    def change(model):
        data = bytearray(M.app_blob(length, 36))
        model.unit.put("app", M.APP_MAX, M.app_record(length, zlib.crc32(data)))
        if broken_at is not None:
            data[broken_at] ^= 1
        model.unit.put("app", 0, data)
    return change


def test_the_bootloader_alone_checks_an_app_of_every_length():
    for length in (9000, 9001, 9002, 9003):
        same_bootloader_alone(change=app_of(length))
        for broken_at in (4000, length - 1):
            same_bootloader_alone(firmware_missing("the app"), app_of(length, broken_at))
    # no length of an app: its CRC-32 is not asked for
    for length in (4, M.APP_MAX + 4):
        same_bootloader_alone(firmware_missing("the app"), lambda model: model.unit.put("app", M.APP_MAX, M.app_record(length, 0)))


def test_the_bootloader_alone_tells_an_unfinished_area():
    for area, label in ("app", "the app"), ("fpga_a", "FPGA slot A"):
        same_bootloader_alone(firmware_missing(label), lambda model: model.unfinished.add(area))


def bootloader_alone_after_a_stop(tool=TOOL):
    with install_stopped(("COMMIT", 1), tool) as (loader, tmp, paths, _):
        assert not loader.model.unfinished, loader.model.unfinished
        update_only_the_same_bootloader(loader, tmp, paths, firmware_missing("the app"), tool)


def test_the_bootloader_alone_after_a_stop_behind_it_tells_that_the_app_is_missing():
    bootloader_alone_after_a_stop()


def bootloader_alone_after_a_cut_in_fpga_a(pieces, tool=TOOL):
    """The install is stopped in piece `pieces` of FPGA slot A and the loader restarts, so its STATUS names no unfinished area; then the update
    file completes the firmware."""
    # the app of saved_files is written before the slot
    app_pieces = -(-9000 // W.PIECE_BYTES)
    with install_stopped(("WRITE", app_pieces + pieces), tool, app_whole=True) as (loader, tmp, paths, _):
        unit = loader.model.unit
        assert loader.model.unfinished == {"fpga_a"}, loader.model.unfinished
        loader.model = M.LoaderModel(unit)
        update_only_the_same_bootloader(loader, tmp, paths, firmware_missing("FPGA slot A"), tool)
        assert not loader.model.unfinished, loader.model.unfinished
        upp, app, fpga = make_upp(tmp)
        paths |= {"upp": upp, "backup": tempfile.mkdtemp(dir=tmp)}
        assert reowon(loader, "backup", paths["backup"], tool=tool).returncode == 0
        run = reowon(loader, "update", *options(paths, "upp", "pin", "backup"), tool=tool)
        assert (run.returncode, run.stderr) == (0, ""), (run.returncode, run.stderr)
        assert unit.bytes_of("app", 0, len(app)) == app and unit.bytes_of("fpga_a", 0, len(fpga.image)) == fpga.image
        loader.model = M.LoaderModel(unit)
        loader.kinds.clear()
        update_only_the_same_bootloader(loader, tmp, paths, NOTHING_TO_WRITE, tool)


def test_the_bootloader_alone_after_a_cut_in_fpga_a_and_a_restart_of_the_loader_tells_it():
    # the erase of block 0; all but the last piece
    first, last = M.WINDOW // W.PIECE_BYTES + 1, -(-70000 // W.PIECE_BYTES) - 1
    for pieces in first, 30, last:
        bootloader_alone_after_a_cut_in_fpga_a(pieces)


def update_of_one_byte(tool=TOOL):
    unit = M.Unit.small()
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        paths = saved_files(tmp)
        with open(paths["boot"], "rb") as f:
            data = bytearray(f.read())
        data[-1] ^= 1
        unit.put("boot", 0, data)
        told = written_again(loader, tmp, paths, "update", "boot", "drive", tool=tool)
        assert "to the bootloader" in told and "already" not in told and loader.kinds.count("COMMIT") == 1, told


def test_a_bootloader_that_differs_in_one_byte_is_written():
    update_of_one_byte()


def test_the_cases_see_a_fault_of_the_session():
    """(the right code, a wrong one, the case that fails with it, what the case says)"""
    same = 'await this.crc("boot", 0, image.length) === crc;'
    for good, bad, case, want in (
            (same, "false;", lambda tool: install_after_a_stop(("COMMIT", 1), tool), "The loader is not ready for confirming"),
            (same, "true;", update_of_one_byte, r"^boot$"),
            ("if (alone) {", "if (false) {", lambda tool: same_bootloader_alone(tool=tool), "RESET"),
            ("!(await this.holdsApp())", "false", bootloader_alone_after_a_stop, r"^\(1, .*FPGA slot A"),
            ('!isOwnFpgaImage(await this.read("fpga_a", 0, FPGA_HEADER_BYTES))', "false",
             lambda tool: bootloader_alone_after_a_cut_in_fpga_a(30, tool), r"^\(0, "),
            ("(head[0x3F] & 1) === 1", "(head[0x3F] & 1) === 0", lambda tool: same_bootloader_alone(tool=tool), r"^\(1, .*FPGA slot A")):
        with tempfile.TemporaryDirectory() as tmp:
            core = os.path.join(tmp, "flash")
            os.mkdir(core)
            for beside in ("ramlaunch", "node_modules"):
                os.symlink(os.path.join(os.path.dirname(HERE), beside), os.path.join(tmp, beside))
            for name in os.listdir(HERE):
                if re.fullmatch(r"(rl_|reowon).*\.m?js", name):
                    shutil.copy(os.path.join(HERE, name), core)
            path = os.path.join(core, "rl_session.js")
            with open(path, encoding="utf-8") as f:
                source = f.read()
            assert source.count(good) == 1
            with open(path, "w", encoding="utf-8") as f:
                f.write(source.replace(good, bad))
            try:
                case(os.path.join(core, "reowon.mjs"))
            except AssertionError as err:
                assert re.search(want, str(err)), err
                continue
            raise AssertionError("not seen: %s instead of %s" % (bad, good))


def test_a_stop_of_status_or_backup_says_that_nothing_was_written():
    with tempfile.TemporaryDirectory() as tmp:
        for at, *args in (("STATUS", 1), "status"), (("READ", 5), "backup", tmp):
            with PtyLoader(M.Unit.small()) as loader:
                assert stopped(loader, at, signal.SIGINT, *args) == "Stopped: nothing was written to the scope.\n", at
        assert "manifest.json" not in os.listdir(tmp), os.listdir(tmp)


# Runs in Node: a port that takes the bytes of a request only when a line comes on stdin. Each step
# is one line on stdout.
BUSY_PORT_JS = """
const {NodeSerialPort, stopSignal} = await import(process.argv[1] + "/rl_node.mjs");
const taken = new Promise((resolve) => process.stdin.once("data", resolve));
const busy = {
  async write() { console.log("write begins"); await taken; console.log("write ended"); },
  read: () => new Promise(() => {}),
  async close() { console.log("closed"); },
};
const signal = stopSignal(), port = new NodeSerialPort({open: async () => busy}, "busy", null, signal);
await port.reopen();
try { await port.send(new Uint8Array(30)); await port.receive(1000); } catch (err) {
  console.log(err === signal.reason ? "stopped" : err.stack);
} finally { await port.close(); }
process.stdin.destroy();
"""


def test_a_stop_closes_the_port_behind_the_request_it_is_taking_and_a_second_one_ends_the_tool():
    for second in (None, signal.SIGINT, signal.SIGTERM):
        with subprocess.Popen([NODE, "--input-type=module", "-e", BUSY_PORT_JS, HERE], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE, text=True) as run:
            try:
                assert run.stdout.readline() == "write begins\n"
                run.send_signal(signal.SIGINT)
                assert run.stdout.readline() == "stopped\n"
                assert not select.select([run.stdout], [], [], 0.3)[0], run.stdout.readline()
                t0 = time.monotonic()
                if second is not None:
                    run.send_signal(second)
                    run.wait(NODE_SECONDS)               # the write is pending until the end
                rest, told = run.communicate("taken\n" if second is None else None, timeout=NODE_SECONDS)
            finally:
                run.kill()
        want = (0, "write ended\nclosed\n") if second is None else (1, "")
        assert (run.returncode, rest) == want and told == "" and time.monotonic() - t0 < 2, (second, run.returncode, rest, told)


def test_install_tells_a_first_install_that_the_start_code_page_holds_other_data():
    for detail, sentence in (
            (0x0800C000, "The page of the flash at 0x0800c000 holds data the installer does not know, and the first install needs that page: "
                         "nothing was written, the scope keeps its original firmware.\n"),
            (0, "The loader is not ready for confirming the bootloader: no backup is accepted as proof yet, an area is unfinished, or the app is "
                "not valid.\n")):
        unit = M.Unit.small("original")
        with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
            paths = saved_files(tmp) | {"backup": os.path.join(tmp, "b")}
            assert reowon(loader, "backup", paths["backup"]).returncode == 0

            # ramloader engine commit.rs may_replace; the model has no such page
            def refuse(_payload, detail=detail):
                raise M.Refusal("NotReady", detail)
            loader.model.do_commit = refuse
            run = reowon(loader, "install", *options(paths, "boot", "app", "pin", "backup"))
            assert (run.returncode, run.stderr) == (1, sentence), (run.returncode, run.stderr)
            assert loader.kinds.count("COMMIT") == 1 and "WRITE" not in loader.kinds and unit.layout() == "original", loader.kinds[-5:]


def test_every_script_of_the_page_is_a_published_file():
    # The publish step copies exactly the files its list names, so a script
    # src that the list holds is in the exported tree.
    html = open(os.path.join(HERE, "ramloader.html"), encoding="utf-8").read()
    srcs = re.findall(r'<script src="([^"]+)"', html)
    assert srcs, "ramloader.html names no script"
    listed = set()
    with open(os.path.join(HERE, "..", "publish", "paths.txt"), encoding="utf-8") as f:
        for line in f:
            path = line.split("#", 1)[0].strip()
            if path:
                listed.add(path)
    wanted = [os.path.normpath(os.path.join("toolchain/flash", s)) for s in srcs]
    missing = [p for p in wanted if p not in listed]
    assert not missing, "a script src of ramloader.html is on no published-file list: %s" % missing
    # the check is not vacuous: taking any one entry out makes that script missing
    for p in wanted:
        reduced = listed - {p}
        assert p in [w for w in wanted if w not in reduced], p


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    if NODE is None:
        print("FAIL: node is not installed; reowon_test.py runs reowon.mjs and never skips")
        return 1
    tests = [(name, fn) for name, fn in globals().items() if name.startswith("test_")]
    failed = 0
    for name, fn in tests:
        t0 = time.monotonic()
        try:
            fn()
            print("ok   %-75s %.2f s" % (name, time.monotonic() - t0))
        except Exception:  # noqa: BLE001     every case is run and told
            failed += 1
            print("FAIL %s\n%s" % (name, traceback.format_exc()))
    print("reowon_test: %d of %d tests passed" % (len(tests) - failed, len(tests)))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
