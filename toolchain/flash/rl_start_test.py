#!/usr/bin/env python3
"""The start of the RAM loader from the PC (rl_start.js, rl_start_node.mjs). rl_start_test.mjs holds the cases on fakes and is run here with
images and what ramloader_header.py says of them; then the command runs as a Node process with the real serial package on pseudo terminals,
behind which a small fake of the console rows and the model of the loader (ramloader_model.py) answer.
Reads: the files named and the serial package (`npm ci` in toolchain/; without it or without node the test FAILS, it never skips). Writes:
temporary directories. Opens no port of a scope. Exit 0 all passed, 1 not, 2 on an argument. Run: python3 -I toolchain/flash/rl_start_test.py"""
import json
import os
import pty
import select
import sys
import tempfile
import threading
import time
import traceback
import tty

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ramloader_header as H  # noqa: E402
import ramloader_header_test as HT  # noqa: E402
import ramloader_model as M  # noqa: E402
from reowon_test import NODE, PtyLoader, node, one_sentence  # noqa: E402

# Runs startCommand with the real serial package; only the list of the ports is made here: [path, vendor id, product id] of the paths that exist.
RUN_JS = """
import {existsSync} from "node:fs";
const [dir, ports, ...argv] = process.argv.slice(1);
const {startCommand} = await import(dir + "/rl_start_node.mjs"), {serialBinding} = await import(dir + "/rl_node.mjs");
const real = await serialBinding();
const list = async () => JSON.parse(ports).filter(([path]) => existsSync(path)).map(([path, vendorId, productId]) => ({path, vendorId, productId}));
process.exitCode = await startCommand(argv, {binding: {list, open: (options) => real.open(options)}});
"""


def image(length=300):
    return H.fill(HT.make_image(length=length))


def said_of(data):
    try:
        H.check_loadable(data)
    except H.HeaderError as err:
        return str(err)
    return None


def oracle():
    other_link = bytearray(image())
    other_link[8:12] = (0x2000_0000).to_bytes(4, "little")
    make = HT.make_image
    images = [image(), image(H.MAX_LEN), image(H.MAX_LEN + 4), H.fill(bytes(other_link)), make(), b"", bytes(31), make(magic=0x1234_5678), make(fmt=2),
              make(header_len=28), make(image_length=65), make(entry=0x20), make(entry=0x1F), make(entry=0x41), make(entry=0xFFFF_FFFF), make(entry=0)]
    return {"header": {"MAGIC": H.MAGIC, "FORMAT": H.FORMAT, "LINK_ADDR": H.LINK_ADDR, "CRC_AT": H.CRC_AT, "HEADER_LEN": H.LEN, "MAX_LEN": H.MAX_LEN},
            "images": [{"hex": data.hex(), "fault": said_of(data)} for data in images]}


class PtyStarter:
    """The console rows of a starter on a pseudo terminal. `rescue`: its answers name no row (mcu/boot/src/load.rs), else the app's
    (console_ram_loader of mcu/fw/src/console_cmd/ram_loader.rs). RAMLOADGO: `refusal` is answered, else `started()` is called; both
    times the terminal goes, as the port of a scope that restarts or runs the loader."""

    def __init__(self, started, rescue=False, refusal=None):
        self.started, self.rescue, self.refusal = started, rescue, refusal
        self.staged, self.length, self.commands, self.error = bytearray(), None, [], None
        self.master, self.slave = pty.openpty()
        tty.setraw(self.slave)
        self.path = os.ttyname(self.slave)
        self.stop = threading.Event()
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
        for fd in (self.slave, self.master):
            if fd is not None:
                os.close(fd)
        self.slave = self.master = None

    def serve(self):
        try:
            pending = b""
            while not self.stop.is_set() and self.master is not None:
                if not select.select([self.master], [], [], 0.05)[0]:
                    continue
                pending += os.read(self.master, 4096)
                while b"\n" in pending and self.master is not None:
                    line, _, pending = pending.partition(b"\n")
                    self.take(line.decode())
        except Exception:  # noqa: BLE001     told by __exit__ in the thread of the test
            self.error = traceback.format_exc()

    def say(self, text):
        os.write(self.master, text.encode() + b"\r\n")

    def take(self, line):
        word, _, rest = line.partition(" ")
        self.commands.append(word)
        if word == "RAMLOAD":
            self.staged, self.length = bytearray(), int(rest)
            self.say("RAMLOAD ok")
        elif word == "RAMLOADW":
            offset, _, data = rest.partition(" ")
            in_order = int(offset, 16) == len(self.staged)
            self.staged += bytes.fromhex(data) if in_order else b""
            self.say("RAMLOADW ok" if in_order else "ERR offset" if self.rescue else "ERR RAMLOADW offset")
        elif word == "RAMLOADGO" and self.refusal:
            self.say(self.refusal)
            time.sleep(0.05)          # REBOOT_DELAY_CYCLES of mcu/fw/src/console_cmd/device.rs: the answer goes out first
            self.unplug()
        elif word == "RAMLOADGO":
            assert len(self.staged) == self.length
            self.unplug()
            self.started()
        else:
            self.say("ERR syntax")


def start(directory, ports, *args):
    path = os.path.join(directory, "loader.bin")
    with open(path, "wb") as f:
        f.write(image(1000))
    return node("--input-type=module", "-e", RUN_JS, HERE, json.dumps(ports), "start", path, *args)


def test_the_cases_on_fakes():
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "oracle.json")
        with open(path, "w", encoding="utf-8") as f:
            json.dump(oracle(), f)
        run = node(os.path.join(HERE, "rl_start_test.mjs"), path)
        print(run.stdout, end="")
        assert run.returncode == 0, run.stderr


def started_over_a_terminal(rescue, *, by_name):
    """One whole run: the ports found by their USB id, or named on the command line."""
    unit = M.Unit.small()
    with tempfile.TemporaryDirectory() as tmp, PtyLoader(unit) as loader:
        port = os.path.join(tmp, "loader")          # the loader's port: there from the start of the loader on
        with PtyStarter(lambda: os.symlink(loader.path, port), rescue) as starter:
            ports = [] if by_name else [[starter.path, "5345", "1237" if rescue else "1235"], [port, "5345", "1236"]]
            run = start(tmp, ports, *(["--console", starter.path, "--port", port] if by_name else []))
            assert run.returncode == 0, run.stderr
            assert bytes(starter.staged) == image(1000)
            assert starter.commands == ["RAMLOAD"] + ["RAMLOADW"] * 8 + ["RAMLOADGO"], starter.commands
        assert "Taking 1000 bytes in 8 lines." in run.stdout and "the %s hands over" % ("rescue" if rescue else "app") in run.stdout, run.stdout
        assert "The loader runs on %s: version" % port in run.stdout, run.stdout
        assert "battery %d mV, chip id %08x." % (unit.battery_mv, unit.chip_id) in run.stdout, run.stdout
        assert loader.kinds == ["HELLO"], loader.kinds


def test_the_rescue_is_found_by_its_usb_id_and_starts_the_loader():
    started_over_a_terminal(rescue=True, by_name=False)


def test_the_app_and_the_loader_on_named_ports():
    started_over_a_terminal(rescue=False, by_name=True)


def test_a_busy_app_whose_port_goes_after_the_answer():
    with tempfile.TemporaryDirectory() as tmp, PtyStarter(None, refusal="ERR RAMLOADGO busy") as starter:
        t0 = time.monotonic()
        run = start(tmp, [[starter.path, "5345", "1235"]])
        assert (run.returncode, run.stderr) == (1, "ERR RAMLOADGO busy\n"), (run.returncode, run.stderr)
        assert time.monotonic() - t0 < 5, "a refusal is told at once"
        assert starter.commands[-1] == "RAMLOADGO"
        one_sentence(start(tmp, [[starter.path, "5345", "1235"]]), "No console port of the app was found")       # the port is gone: the next run says so


def main():
    if len(sys.argv) > 1:
        print(__doc__, file=sys.stderr)
        return 2
    if NODE is None:
        print("FAIL: node is not installed; rl_start_test.py runs rl_start_node.mjs and never skips")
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
    print("rl_start_test: %d of %d tests passed" % (len(tests) - failed, len(tests)))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
