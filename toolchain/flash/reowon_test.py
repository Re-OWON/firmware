#!/usr/bin/env python3
"""The command line tool of the RAM loader (reowon.mjs, rl_node.mjs) as a user runs it: a Node process on a pseudo terminal, behind which
the model of the loader (ramloader_model.py) answers. The backup is compared with the one ramloader.py takes of the same model unit.
Reads: the tool, its serial package (`npm ci` in toolchain/; without it or without node the test FAILS, it never skips). Writes: temporary
directories. Opens no port of a scope. Exit 0 all passed, 1 not, 2 on an argument. Run: python3 -I toolchain/flash/reowon_test.py"""
import io
import json
import os
import pty
import re
import select
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import traceback
import tty

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ramloader as R  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_wire as W  # noqa: E402

NODE = shutil.which("node")
TOOL = os.path.join(HERE, "reowon.mjs")
NODE_SECONDS = 60
READ_ONLY_KINDS = {"HELLO", "STATUS", "IMAGE", "READ", "CRC"}


class PtyLoader:
    """A loader on a pseudo terminal; `path` is the port a tool opens. `on_reply(kind name, frame, how many of this kind)` gives the frame to
    send, None for silence, or b"" to take the unit off the bus."""

    def __init__(self, unit, on_reply=lambda kind, frame, count: frame):
        self.model, self.on_reply = M.LoaderModel(unit), on_reply
        self.kinds = []                                  # names of the requests that arrived, repeats included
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


def reowon(loader, *args):
    return node(TOOL, "--port", loader.path, *args)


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


# Runs in Node with the port path: every writing request through the tool's own port, then the answers of loaderPath.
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
    for args in ([], ["write"], ["status", "x"], ["backup"], ["backup", "a", "b"], ["--pin", "x", "status"], ["--port", "", "status"], ["toString"]):
        run = node(TOOL, *args)
        assert run.returncode == 2 and run.stderr.startswith("usage: reowon.mjs"), (args, run.returncode, run.stderr)
    one_sentence(node(TOOL, "--port", "/nonexistent/port", "status"), "cannot be opened")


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
