#!/usr/bin/env python3
"""The first install and the update of the JavaScript core (rl_session.js), which the loader page and reowon.mjs share: the cases of
ramloader_install_test.py, and those of ramloader_test.py about update, proof, source files and lost links, on Session.planUpdate and
Session.update. The Session runs in a Node process; its port is the one of the loader's model (ramloader_model.EmuPort, a virtual clock)
in this process, so every case looks into the model. Node is needed: without it the test FAILS, it never skips. Writes: temporary
directories. Opens no port of a scope. Run: python3 -I toolchain/flash/rl_session_test.py (cwd hds307s/); exit 97 = refused on a machine
that is not the build host (heavy_guard.py)."""
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import zlib
from collections import Counter

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "bitstream"))
import flashmap  # noqa: E402
from heavy_guard import heavy_guard  # noqa: E402
import ramloader as R  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_model import app_blob, blob, boot_blob, fpga_blob  # noqa: E402
from ramloader_model_test import Source  # noqa: E402
from ramloader_test import UNIT64K, commit_cut, half_cut, logged_order, make_upp, raises, run_tests  # noqa: E402

NODE = shutil.which("node")
NODE_SECONDS = 60
CORE_FILES = ("rl_wire.js", "rl_session.js", "rl_node.mjs")
INSTALL_LOG = [("BOOT", "boot"), ("WRITE", "app"), ("WRITE", "fpga_a"), ("WRITE", "drive"), ("OFF", "")]

# One JSON line per message. Python sends {op, args}; until the answer {done} or {error} comes, each {call, args} of the Session's port is
# answered with {value, clock}, or {lost, clock} for a port that does not open.
SESSION_JS = """
const [dir, pin] = process.argv.slice(1);
const {createInterface} = await import("node:readline"), {readFileSync} = await import("node:fs");
const {DiskFolder, NodeSerialPort} = await import(dir + "/rl_node.mjs");
const {default: W} = await import(dir + "/rl_wire.js"), {default: S} = await import(dir + "/rl_session.js");
const lines = createInterface({input: process.stdin})[Symbol.asyncIterator]();
const tell = (message) => process.stdout.write(JSON.stringify(message) + "\\n");
let clock = 0;
const call = async (name, ...args) => {
  tell({call: name, args});
  const reply = JSON.parse((await lines.next()).value);
  clock = reply.clock;
  if (reply.lost) throw new W.LinkLost(reply.lost);
  return reply.value;
};
const port = {
  send: (bytes) => call("send", Buffer.from(bytes).toString("hex")),
  receive: async (ms) => new Uint8Array(Buffer.from(await call("receive", ms / 1000), "hex")),
  now: () => clock, sleep: (s) => call("sleep", s), reopen: () => call("reopen"), loaderPin: () => W.parsePin(pin),
};
const s = new S.Session(port, port), read = (path) => new Uint8Array(readFileSync(path));
const list = (files) => Object.entries(files).map(([area, path]) => ({area, name: path.split("/").at(-1), blob: read(path)}));
const nodePort = async (serial) => { const p = new NodeSerialPort({open: async () => serial}, "port"); await p.reopen(); return p; };
const gone = {write: async () => { throw new Error("gone"); }, read: async () => { throw new Error("gone"); }, close: async () => {}};
const ops = {
  // the message of each lost link of the tool's port, and what the sentence after a silent confirmation makes of it
  lostLinks: () => Promise.all([async () => (await nodePort(gone)).send(new Uint8Array(1)), async () => (await nodePort(gone)).receive(100),
    async () => new NodeSerialPort({}).receive(100)].map((step) => step().catch((err) => [err.message, W.UNKNOWN_AFTER_COMMIT(err.fact)]))),
  constants: () => ({order: S.INSTALL_ORDER, access: S.INSTALLED_ACCESS, bootloaderMax: S.BOOTLOADER_MAX, record: S.APP_RECORD, ram: S.RAM,
    names: S.BACKUP_NAMES, fpgaHeader: S.FPGA_HEADER_BYTES}),
  ownFpgaImages: (heads) => heads.map((head) => S.isOwnFpgaImage(new Uint8Array(Buffer.from(head, "hex")))),
  connect: async () => { await s.connect(); },
  backup: (folder) => s.backup(new DiskFolder(folder)),
  prove: async (folder) => s.prove(await S.verifyBackup(await new DiskFolder(folder).readAll(), s.hello, folder)),
  plan: (files, unfreeze) => s.planUpdate(list(files), unfreeze).map((item) => item.area),
  update: (files, unfreeze) => s.update(s.planUpdate(list(files), unfreeze), unfreeze),
  updateUnplanned: (files) => s.update(list(files).map(({area, blob}) => ({area, data: blob}))),
  uppAreas: (path) => S.updateFileAreas(path.split("/").at(-1), read(path)),
  boot: (path) => s.bootImage(read(path)),
  write: (area, path) => s.writeArea(area, read(path)),
  stream: (command, area, path) => s.stream(command, area, 0, 0, read(path)),
  setInstalled: (value) => { s.installed = value; },
  state: () => ({layout: s.layout(), helloLayout: s.hello.layout(), installed: s.installed, proof: s.proofCrc,
    unfinished: s.hello.unfinishedNames(), access: Object.fromEntries(Object.values(s.hello.areas).map((r) => [W.AREA_NAMES[r.code], r.access]))}),
};
for (;;) {
  const line = await lines.next();
  if (line.done) break;
  const {op, args} = JSON.parse(line.value);
  try { tell({done: (await ops[op](...args)) ?? null}); } catch (err) {
    const kinds = [];
    for (let k = err.constructor; k && k.name; k = Object.getPrototypeOf(k)) kinds.push(k.name);
    tell({error: {kinds, message: err.message}});
  }
}
"""


class CoreError(Exception):
    """What the core threw; `kinds`: its class and the classes above it."""

    def __init__(self, kinds, message):
        super().__init__(message)
        self.kinds = kinds


class Core:
    """A Session of the core in directory `core` on a model unit, connected; `core.update(...)` runs that op of SESSION_JS."""

    def __init__(self, unit=None, faults=None, core=HERE):
        self.port = M.EmuPort(unit or M.Unit.small(), faults)
        self.model, self.unit = self.port.model, self.port.model.unit
        self.core = core

    def __enter__(self):
        self.node = subprocess.Popen([NODE, "--input-type=module", "-e", SESSION_JS, self.core, M.MODEL_PIN], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, text=True)
        self.watchdog = threading.Timer(NODE_SECONDS, self.node.kill)
        self.watchdog.start()
        self.connect()
        return self

    def __exit__(self, *_exc):
        self.node.stdin.close()
        self.node.wait(NODE_SECONDS)
        self.watchdog.cancel()
        self.node.stdout.close()

    def __getattr__(self, op):
        return lambda *args: self.run(op, args)

    def tell(self, message):
        self.node.stdin.write(json.dumps(message) + "\n")
        self.node.stdin.flush()

    def run(self, op, args):
        self.tell({"op": op, "args": args})
        while True:
            line = self.node.stdout.readline()
            assert line, "the Node process ended in %s" % op
            message = json.loads(line)
            if "call" not in message:
                break
            self.tell(self.serve(message["call"], *message["args"]) | {"clock": self.port.t})
        if "error" in message:
            raise CoreError(message["error"]["kinds"], message["error"]["message"])
        return message["done"]

    def serve(self, name, *args):
        if name == "send":
            self.port.send(bytes.fromhex(args[0]))
        elif name == "receive":
            return {"value": self.port.receive(args[0]).hex()}
        elif name == "sleep":
            self.port.sleep(args[0])
        else:
            try:
                self.port.reopen()
            except OSError as err:
                return {"lost": "The serial port cannot be opened (%s)." % err}
        return {"value": None}

    def proven(self, folder):
        self.backup(folder)
        self.prove(folder)
        return self

    def ran(self, *kinds):
        return [self.model.executed[kind] for kind in kinds]


def refused(fn, *words, kind="Failure"):
    err = raises(CoreError, fn, *words)
    assert kind in err.kinds, (err.kinds, str(err))
    return err


def save(tmp, **files):
    """Writes each `area=bytes` as tmp/area.bin; answers area -> path in the order given."""
    paths = {}
    for area, data in files.items():
        paths[area] = os.path.join(tmp, area + ".bin")
        with open(paths[area], "wb") as f:
            f.write(data)
    return paths


def content(path):
    with open(path, "rb") as f:
        return f.read()


def small_install(tmp, seed):
    return save(tmp, boot=boot_blob(5000, seed), app=app_blob(3000, seed + 1))


# ---- the constants of the core and their Python owners
def test_constants_equal_their_owners():
    with Core() as core:
        got = core.constants()
        assert tuple(got["order"]) == R.INSTALL_ORDER and got["access"] == R.INSTALLED_ACCESS, got
        assert got["bootloaderMax"] == flashmap.BOOTLOADER_MAX and got["ram"] == {"start": M.RAM_START, "end": M.RAM_END}, got
        assert (got["record"]["MAGIC"].encode(), got["record"]["BYTES"]) == (M.RECORD_MAGIC, flashmap.RECORD_BYTES), got
        assert got["names"] == ["manifest.json"] + [name for name, _ in R.BACKUP_FILES], got
        assert got["fpgaHeader"] == Source("fpga_image.rs").HEADER_BYTES, got


def loader_own_image():
    """fpga_image.rs is_own_image, made from its text."""
    body = re.search(r"pub fn is_own_image\(head: [^)]+\) -> bool \{\n(.+?)\n\}", Source("fpga_image.rs").text, re.S)[1]
    rule = re.sub(r"\[(\w+)\.\.(\w+)\] == (\[[^]]+\])", r"[\1:\2] == bytes(\3)", body).replace("&&", "and")
    return lambda head: eval("(%s)" % rule, {"__builtins__": {}, "bytes": bytes}, {"head": head})


def test_an_own_fpga_image_is_the_one_of_the_loader_source():
    """A whole header, and the same with each of its bits changed: only the bits of the three groups count."""
    size, own = M.FPGA_HEADER_BYTES, loader_own_image()
    whole = fpga_blob(size, 7)
    heads = [whole] + [bytes(byte ^ (1 << bit if i == at else 0) for i, byte in enumerate(whole)) for at in range(size) for bit in range(8)]
    want = [own(head) for head in heads]
    assert want[0] and want.count(False) == 32 + 32 + 1, want.count(False)
    with Core() as core:
        assert core.ownFpgaImages([head.hex() for head in heads]) == want == [M.own_fpga_image(head) for head in heads]


# ---- ramloader_install_test.py
def test_three_states_in_hello():
    for layout in ("ours", "original", "unknown"):
        unit = M.Unit.small(layout)
        with Core(unit) as core:
            session = R.Session(M.EmuPort(unit))
            table = session.connect()
            state = core.state()
            assert state["layout"] == state["helloLayout"] == table.layout() == layout, state
            assert state["access"] == {W.AREA_NAMES[code]: row.access for code, row in table.areas.items()}, layout


def first_install(core_dir=HERE):
    """Files in the wrong order: written bootloader first, one HELLO, one PROOF, one COMMIT, OFF last; the flash is ours after it."""
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("original"), core=core_dir) as core:
        core.proven(os.path.join(tmp, "b"))
        files = save(tmp, drive=blob(5000, 34), fpga_a=fpga_blob(70000, 33), app=app_blob(3000, 32), boot=boot_blob(5000, 31))
        log = logged_order(core.port)
        done = core.update(files, False)
        assert log == INSTALL_LOG, log
        assert core.ran("HELLO", "PROOF", "COMMIT", "OFF", "RESET") == [1, 1, 1, 1, 0] and core.model.gone, core.model.executed
        for area, path in files.items():
            assert core.unit.bytes_of(area, 0, os.path.getsize(path)) == content(path), area
        state = core.state()
        assert core.unit.layout() == state["layout"] == "ours" and state["helloLayout"] == "original"      # the table was never asked again
        assert [(d["area"], d["length"], d["crc32"]) for d in done["written"]] == [
            (area, os.path.getsize(files[area]), zlib.crc32(content(files[area]))) for area in ("boot", "app", "fpga_a", "drive")], done
        assert (done["end"], done["missing"]) == ("switched off", None), done


def test_first_install_on_the_original_firmware():
    first_install()


def test_the_table_of_hello_alone_would_refuse_the_app_after_the_bootloader():
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("original")) as core:
        core.proven(os.path.join(tmp, "b"))
        files = save(tmp, boot=boot_blob(5000, 35), app=app_blob(3000, 36), drive=blob(3000, 37))
        core.boot(files["boot"])
        state = core.state()
        assert state["access"]["app"] == W.ACCESS_READ_ONLY and state["installed"], state
        core.write("app", files["app"])
        assert core.ran("HELLO") == [1] and core.unit.bytes_of("app", 0, 3000) == content(files["app"])
        core.setInstalled(False)
        for area in ("app", "drive"):
            refused(lambda area=area: core.write(area, files[area]), "original firmware", "in one step")


def test_original_unit_refuses_everything_but_the_first_install():
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("original")) as core:
        core.proven(os.path.join(tmp, "b"))
        before = bytes(core.unit.memory["internal"])
        files = save(tmp, boot=boot_blob(5000, 41), app=app_blob(3000, 42), drive=blob(5000, 43))
        for areas, missing in ((("boot",), "missing now: the app)"), (("app", "drive"), "missing now: the bootloader)"),
                               (("drive",), "missing now: the bootloader, the app)")):
            some = {area: files[area] for area in areas}
            for op in (core.plan, core.updateUnplanned):
                refused(lambda op=op, some=some: op(some), "original firmware", missing)
        for area in ("app", "drive"):
            refused(lambda area=area: core.write(area, files[area]), "original firmware")
        assert core.ran("BOOT", "WRITE", "CHECK", "COMMIT", "RESET", "PROOF") == [0, 0, 0, 0, 0, 1]
        assert bytes(core.unit.memory["internal"]) == before


def test_unknown_flash_is_read_only_and_says_so():
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("unknown")) as core:
        core.backup(os.path.join(tmp, "b"))                                # the backup works on any flash
        files = small_install(tmp, 44)
        for fn in (lambda: core.plan(files), lambda: core.updateUnplanned(files), lambda: core.boot(files["boot"]),
                   lambda: core.write("app", files["app"])):
            refused(fn, "neither the Re:OWON bootloader nor the original", "backup", "ask for help")
        assert core.ran("BOOT", "COMMIT", "PROOF", "CHECK") == [0] * 4
        refused(lambda: core.stream("BOOT", "boot", files["boot"]), "read only", kind="Refused")      # the loader's own rule


def test_second_boot_after_a_commit_fault_keeps_the_layout_of_the_start():
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("original")) as core:
        core.proven(os.path.join(tmp, "b"))
        files = small_install(tmp, 61)
        core.model.commit_fault = True
        refused(lambda: core.update(files, False), "unfinished", "do not restart the scope or switch it off")
        assert core.unit.layout() == "unknown" and core.model.unfinished == {"boot"} and core.ran("WRITE", "RESET", "OFF") == [0, 0, 0]
        core.model.commit_fault = False
        core.update(files, False)
        assert not core.model.unfinished and core.unit.layout() == "ours" and core.ran("RESET") == [1]


def test_an_equal_but_unfinished_bootloader_is_written_again():
    with tempfile.TemporaryDirectory() as tmp, Core() as core:
        files = small_install(tmp, 62)
        core.unit.put("boot", 0, content(files["boot"]))
        core.proven(os.path.join(tmp, "b"))
        core.model.unfinished.add("boot")                                  # pages behind the image are not erased yet
        core.update(files, False)
        assert core.ran("COMMIT", "RESET") == [1, 1] and not core.model.unfinished


def test_failure_after_the_bootloader_says_what_is_left():
    after_boot = ("The bootloader is written and confirmed", "the scope may be switched off", "new backup")
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 51)
        with Core(M.Unit.small("original")) as core:
            core.proven(os.path.join(tmp, "one"))
            commit = core.model.do_commit

            def commit_then_low_battery(payload):
                reply = commit(payload)
                core.unit.battery_mv = 3000
                return reply
            core.model.do_commit = commit_then_low_battery
            refused(lambda: core.update(files, False), *after_boot, "battery")
            assert core.ran("RESET", "OFF") == [0, 0] and core.unit.bytes_of("boot", 0, 5000) == content(files["boot"])
        faults = M.Faults()                                                # the reply of COMMIT is lost: HELLO without proof, no app
        faults.reply = lambda i, frame: None if frame[4] == W.KINDS["COMMIT"] | W.REPLY_FLAG else frame
        with Core(M.Unit.small("original"), faults) as core:
            core.proven(os.path.join(tmp, "two"))
            refused(lambda: core.update(files, False), *after_boot, "forgot the backup proof")
            assert core.ran("COMMIT", "WRITE", "RESET", "OFF", "PROOF", "HELLO") == [1, 0, 0, 0, 1, 2]
            assert core.unit.layout() == core.state()["helloLayout"] == "ours"


# ---- ramloader_test.py: update and source files
def test_update_order_on_a_unit_of_ours():
    with tempfile.TemporaryDirectory() as tmp:
        files = save(tmp, fpga_b=fpga_blob(20000, 1), fpga_a=fpga_blob(70000, 2), drive=blob(5000, 3), app=app_blob(3000, 4), boot=boot_blob(4000, 5))
        with Core() as core:
            core.proven(os.path.join(tmp, "b"))
            log = logged_order(core.port)
            refused(lambda: core.update(files, False), "FPGA slot B is the frozen fallback", "switch")
            assert core.model.erased == [] and log == [], log               # nothing written, the bootloader included
            core.update(files, True)
            assert log == INSTALL_LOG[:2] + [("WRITE", "fpga_b")] + INSTALL_LOG[2:], log
            assert core.ran("PROOF", "HELLO", "COMMIT", "OFF", "RESET") == [1, 1, 1, 1, 0]
            for area, path in files.items():
                assert core.unit.bytes_of(area, 0, os.path.getsize(path)) == content(path), area
        upp, app, fpga = make_upp(tmp)
        with Core() as core:                                               # no bootloader: a restart all the same
            core.proven(os.path.join(tmp, "b2"))
            log = logged_order(core.port)
            assert core.uppAreas(upp) == ["app", "fpga_a"]
            assert len(core.update({"fpga_a": upp, "app": upp}, False)["written"]) == 2
            assert log == INSTALL_LOG[1:3] + INSTALL_LOG[-1:] and core.model.gone, log
            assert core.unit.bytes_of("app", 0, len(app)) == app and core.unit.bytes_of("fpga_a", 0, len(fpga.image)) == fpga.image


def test_every_file_is_judged_before_the_first_write():
    """The bad file is the last one in the order of the writes, or behind a good bootloader: nothing is asked of the loader."""
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small("original")) as core:
        upp, _, _ = make_upp(tmp)
        wrong, _, _ = make_upp(tmp, "wrong.upp", load_address=flashmap.ORIGINAL_APP_BASE)
        broken = os.path.join(tmp, "broken.upp")
        with open(broken, "wb") as f:
            f.write(content(upp)[:-1] + bytes([content(upp)[-1] ^ 1]))
        good = small_install(tmp, 71)
        bad = save(tmp, empty=b"", large=blob(0x20000), cal=blob(100))
        before = Counter(core.model.executed)
        for change, words in (({"boot": upp}, "nothing for the bootloader"), ({"drive": upp}, "nothing for the drive"),
                              ({"app": wrong}, "is linked for the address"), ({"app": broken}, "no good update file"), ({"drive": bad["empty"]}, "is empty"),
                              ({"drive": bad["large"]}, "do not fit"), ({"boot": bad["empty"]}, "does not fit"), ({"boot": bad["large"]}, "does not fit"),
                              ({"cal": bad["cal"]}, "read only")):
            refused(lambda change=change: core.plan(good | change, False), words)
        refused(lambda: core.uppAreas(broken), "no good update file")
        assert core.model.executed == before, core.model.executed


def test_a_file_without_the_header_of_an_update_file_is_refused():
    """An old REOWON.UPP begins with other bytes; its own sentence names the cause, before anything is sent."""
    with tempfile.TemporaryDirectory() as tmp, Core() as core:
        old = os.path.join(tmp, "REOWON.UPP")
        with open(old, "wb") as f:
            f.write(b"OLDFORM1" + app_blob(3000, 72))
        files = {"boot": save(tmp, boot=boot_blob(5000, 73))["boot"], "app": old}
        before = Counter(core.model.executed)
        refused(lambda: core.uppAreas(old), "REOWON.UPP is no update file", "does not begin with " + R.PACKAGE_MAGIC.decode(), "old version")
        refused(lambda: core.plan(files, False), "REOWON.UPP is no app for this scope", R.PACKAGE_MAGIC.decode(), "old version")
        assert core.model.executed == before, core.model.executed


# ---- ramloader_test.py: backup and proof
def test_a_folder_with_an_earlier_backup_is_refused_and_kept():
    """An earlier backup of another flash state, of another unit, of this state, unreadable. The files that are there stay as they are."""
    other, changed = M.Unit.small(), M.Unit.small()
    other.chip_id, changed.memory["internal"][100] = 0x11111111, changed.memory["internal"][100] ^ 1
    with tempfile.TemporaryDirectory() as tmp:
        folder = os.path.join(tmp, "b")
        with Core() as core:
            core.backup(folder)
            kept = {name: content(os.path.join(folder, name)) for name in os.listdir(folder)}
            refused(lambda: core.backup(folder), "a backup of this scope as it is now", "choose another folder")
        for unit, words in ((changed, "another state of this scope's flash, which may be the only good one"), (other, "a backup of another scope")):
            with Core(unit) as core:
                refused(lambda core=core: core.backup(folder), words, "nothing was written into it", "choose another folder")
                assert core.ran("READ") == [0]
        assert kept == {name: content(os.path.join(folder, name)) for name in os.listdir(folder)}
        with Core() as core:
            save(tmp, x=b"")
            os.rename(os.path.join(tmp, "x.bin"), os.path.join(tmp, "manifest.json"))
            refused(lambda: core.backup(tmp), "manifest.json is not readable")


def test_a_backup_that_is_no_proof_of_this_unit():
    other, changed = M.Unit.small(), M.Unit.small()
    other.chip_id, changed.memory["internal"][100] = 0x11111111, changed.memory["internal"][100] ^ 1
    with tempfile.TemporaryDirectory() as tmp:
        folder, files = os.path.join(tmp, "b"), small_install(tmp, 74)
        with Core() as core:
            refused(lambda: core.prove(folder), "No finished backup")
            core.backup(folder)
            for name in ("internal.bin", "drive.bin", "fpga.bin", "option.bin"):
                damaged = shutil.copytree(folder, os.path.join(tmp, "d_" + name))
                data = bytearray(content(os.path.join(damaged, name)))
                data[7] ^= 1
                with open(os.path.join(damaged, name), "wb") as f:
                    f.write(data)
                refused(lambda damaged=damaged: core.prove(damaged), "damaged", name)
            assert core.ran("PROOF") == [0]
            refused(lambda: core.update(files, False), "not ready", kind="Refused")        # no proof: the loader refuses the COMMIT itself
            assert core.model.erased == core.model.programmed == [] and core.ran("RESET", "OFF") == [0, 0]
        with Core(other) as core:
            refused(lambda: core.prove(folder), "of another scope")
            assert core.ran("PROOF") == [0]
        with Core(changed) as core:
            refused(lambda: core.prove(folder), "another state", kind="Refused")


# ---- ramloader_test.py: faults of the link and of the loader inside an update
def test_damaged_pieces_and_low_battery():
    with tempfile.TemporaryDirectory() as tmp, Core() as core:
        core.proven(os.path.join(tmp, "b"))
        files, model = save(tmp, fpga_a=fpga_blob(150000, 9)), core.model
        model.stream_glitch[("CHECK", 0)] = 1
        refused(lambda: core.update(files, False), "CRC-32", kind="Refused")
        core.unit.battery_mv = 3000
        refused(lambda: core.update(files, False), "battery", kind="Refused")
        assert core.ran("WRITE")[0] <= 1 and model.erased == []
        core.unit.battery_mv = 4000
        model.stream_glitch[("WRITE", 70 * W.PIECE_BYTES)] = 1
        refused(lambda: core.update(files, False), "CRC-32", kind="Refused")
        assert model.unfinished == {"fpga_a"}
        core.update(files, False)
        assert not model.unfinished and core.unit.bytes_of("fpga_a", 0, 150000) == content(files["fpga_a"])


def test_lost_and_damaged_frames_run_each_command_once():
    counts = []
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 81)
        for number, hook in enumerate((None, "reply", "request")):
            faults, hits = M.Faults(), []
            with Core(M.Unit.small("original"), faults) as core:
                core.proven(os.path.join(tmp, "b%d" % number))
                first = core.port.sent if hook == "request" else core.port.replies

                def fault(i, frame, first=first, hits=hits):
                    if i - first not in (3, 14, 22):                       # one is lost, two are damaged: pieces of BOOT, CHECK and WRITE
                        return frame
                    hits.append(i)
                    return None if len(hits) == 1 else M.flip_bit(frame, 9)
                if hook:
                    setattr(faults, hook, fault)
                core.model.slow = {"CHECK": 0.9}                           # longer than the first resend
                core.update(files, False)
                assert len(hits) == (3 if hook else 0) and core.unit.layout() == "ours" and core.port.reopened == 0, hits
                counts.append(core.model.executed)
    assert counts[0] == counts[1] == counts[2], counts


def test_link_cut_in_an_update_is_picked_up_or_told():
    with tempfile.TemporaryDirectory() as tmp:
        files = save(tmp, fpga_a=fpga_blob(150000, 11), drive=blob(5000, 12))
        for comes_back in (True, False):
            faults, unit = M.Faults(), M.Unit.small()
            folder = os.path.join(tmp, "b%d" % comes_back)
            with Core(unit, faults) as core:
                core.proven(folder)
                core.model.on_piece, faults.reopen_fails = half_cut(faults, lambda core=core: core.port), not comes_back
                if comes_back:
                    core.update(files, False)
                    assert core.port.reopened == 1 and core.ran("HELLO", "PROOF", "OFF") == [2, 2, 1]
                else:
                    refused(lambda core=core: core.update(files, False), "link to the loader was lost while writing FPGA slot A", "of 150000 bytes",
                            "Start the same step again", kind="Interrupted")
                    assert core.port.reopened == 0 and core.model.programmed == [] and core.model.unfinished == {"fpga_a"}
                model = core.model
            if not comes_back:                                             # the same command again: a new port on the loader that still runs
                model.on_piece, second = None, Core(unit)
                second.port.model = second.model = model
                with second as core:
                    assert core.state()["unfinished"] == ["fpga_a"]
                    core.prove(folder)
                    core.update(files, False)
            assert model.erased[:5] == [("fpga_a", at) for at in (0, UNIT64K, 0, UNIT64K, 2 * UNIT64K)] and not model.unfinished
            assert all(unit.bytes_of(area, 0, os.path.getsize(path)) == content(path) for area, path in files.items())


def test_link_cut_after_the_internal_flash_changed_asks_for_a_new_backup():
    """In the app of an update with no bootloader, and in the FPGA image behind a written bootloader: the old backup is no proof any more."""
    with tempfile.TemporaryDirectory() as tmp:
        files = save(tmp, boot=boot_blob(5000, 40), app=app_blob(9000, 41), fpga_a=fpga_blob(150000, 42))
        for given, at in ((("app",), 3), (("boot", "app", "fpga_a"), 70)):
            faults = M.Faults()
            with Core(faults=faults) as core:
                core.proven(os.path.join(tmp, "b%d" % at))
                core.model.on_piece = half_cut(faults, lambda core=core: core.port, at * W.PIECE_BYTES)
                some = {area: files[area] for area in given}
                err = refused(lambda core=core, some=some: core.update(some, False), "internal flash has changed", "new backup")
                assert ("bootloader is written and confirmed" in str(err)) == ("boot" in given) and core.ran("RESET", "OFF") == [0, 0]


def test_a_low_battery_behind_a_written_bootloader_reads_as_one_sequence():
    """Charge the scope, then the new backup; a refusal before anything is written keeps the sentence of the loader's reason."""
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 53)
        with Core(M.Unit.small("original")) as core:
            core.proven(os.path.join(tmp, "b"))
            commit = core.model.do_commit

            def commit_then_low_battery(payload):
                reply = commit(payload)
                core.unit.battery_mv = 3000
                return reply
            core.model.do_commit = commit_then_low_battery
            told = str(refused(lambda: core.update(files, False), "the next step failed: the battery is too low to write flash. Not every file"))
            assert told.endswith("Charge the scope, then take a new backup into another folder and write the files that are left."), told
            assert "again" not in told and told.lower().count("charge") == 1, told
        with Core() as core:
            core.proven(os.path.join(tmp, "whole"))
            core.unit.battery_mv = 3000
            told = str(refused(lambda: core.update(files, False), kind="Refused"))
            assert told == "The battery is too low to write flash: leave the scope on the charger, then start the step again.", told


def test_no_battery_reading_behind_a_written_bootloader_asks_for_the_new_backup_alone():
    """The loader takes the old backup no more, so "try again" is not the way on; the text is the one the page shows (install cases)."""
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 55)
        with Core(M.Unit.small("original")) as core:
            core.proven(os.path.join(tmp, "b"))
            commit = core.model.do_commit

            def commit_then_no_reading(payload):
                reply = commit(payload)
                core.unit.battery_mv = 0
                return reply
            core.model.do_commit = commit_then_no_reading
            told = str(refused(lambda: core.update(files, False), "the next step failed: the loader got no usable reading of the battery. Not every"))
            assert told.endswith("Take a new backup into another folder and write the files that are left."), told
            assert not any(word in told for word in ("again", "Charge", "start the loader")), told


def test_no_answer_before_the_restart_says_switch_off_and_on():
    """Every file is written, then the loader refuses the check of the app, or its link goes and does not come back: the old backup is no
    proof any more, so the same step cannot be the way on."""
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 54)
        for cause, why in (("refused", "the loader refused to tell its state"), ("link", "the link to the loader was lost")):
            faults = M.Faults()
            with Core(faults=faults) as core:
                core.proven(os.path.join(tmp, cause))
                status = core.model.do_status

                def no_answer(payload, core=core, faults=faults, cause=cause, status=status):
                    if core.unit.bytes_of("app", 0, os.path.getsize(files["app"])) != content(files["app"]):
                        return status(payload)
                    if cause == "refused":
                        raise M.Refusal("WrongPhase")
                    faults.reopen_fails = True
                    core.port.down = True
                    return status(payload)
                core.model.do_status = no_answer
                told = str(refused(lambda core=core: core.update(files, False), kind="NotRestarted"))
                assert told == f"Every file is written, but the scope did not restart: {why}. Switch the scope off and on again.", told
                assert core.ran("RESET", "OFF") == [0, 0]


def test_a_lost_link_behind_a_written_bootloader_gives_one_instruction():
    """The loader takes the old backup no more, so a new one is the instruction; whether the link comes back or not, no other one stands beside it."""
    with tempfile.TemporaryDirectory() as tmp:
        files = save(tmp, boot=boot_blob(5000, 40), app=app_blob(9000, 41), fpga_a=fpga_blob(150000, 42))
        for comes_back in (True, False):
            faults = M.Faults()
            with Core(faults=faults) as core:
                core.proven(os.path.join(tmp, "b%d" % comes_back))
                core.model.on_piece, faults.reopen_fails = half_cut(faults, lambda core=core: core.port, 70 * W.PIECE_BYTES), not comes_back
                told = str(refused(lambda core=core: core.update(files, False), "The bootloader is written and confirmed", "FPGA slot A"))
                assert told.endswith("Take a new backup into another folder and write the files that are left."), told
                assert told.lower().count("new backup") == 1 and "again" not in told.lower(), told


def test_faults_at_the_confirmation_stop_the_update():
    """The link goes before the loader took COMMIT, the loader restarts in its write, it never answers again: COMMIT is sent once, no other
    file is written, no restart."""
    keep_on = "Do not restart the scope or switch it off"
    with tempfile.TemporaryDirectory() as tmp:
        files = small_install(tmp, 22)
        for name, words, commits in (("cut", (keep_on[8:], "CRC-32 of the bootloader"), 0), ("restart_in_commit", (keep_on[8:], "half written"), 1),
                                     ("hang_after_commit", (keep_on, "not known", "did not answer"), 1)):
            faults = M.Faults()
            if name == "cut":
                commit_cut(faults)
            with Core(faults=faults) as core:
                core.proven(os.path.join(tmp, name))
                if name != "cut":
                    setattr(core.model, name, True)
                err = refused(lambda core=core: core.update(files, False), *words)
                assert core.ran("COMMIT", "WRITE", "RESET", "OFF", "PROOF") == [commits, 0, 0, 0, 1], (name, core.model.executed)
                assert "page" not in str(err) and "press" not in str(err).lower(), err
                if name == "hang_after_commit":
                    assert "start again" not in str(err) and "battery" not in str(err) and not str(err).endswith(".."), err
                    lost = core.lostLinks()
                    assert [message for message, _ in lost] == ["The serial port refused the data (gone): check the cable.",
                                                                "The serial port was closed by the scope (gone): check the cable.",
                                                                "The serial port is not open: check the cable."], lost
                    assert all("check the cable" not in told.split("Cause:")[1] for _, told in lost), lost
        with Core() as core:
            core.proven(os.path.join(tmp, "refused"))

            def no_flash(_payload):
                raise M.Refusal("FlashFault", 0x08000000)
            commit = core.model.do_commit

            def commit_then_refuse(payload):
                core.model.do_crc = no_flash
                return commit(payload)
            core.model.do_commit = commit_then_refuse
            told = str(refused(lambda: core.update(files, False), "Cause: The loader refused the request for checking a range (code 12)."))
            assert "write it again" not in told and "restart the loader" not in told, told


def ended(area, data, cut=False):
    """The end of an update of one area: what the core answers and how often OFF and RESET ran. `cut`: the link is lost once in the write."""
    faults = M.Faults()
    with tempfile.TemporaryDirectory() as tmp, Core(M.Unit.small(), faults) as core:
        core.proven(os.path.join(tmp, "b"))
        if cut:
            core.model.on_piece = half_cut(faults, lambda: core.port)
        done = core.update(save(tmp, **{area: data}), False)
        assert core.port.reopened == int(cut), core.port.reopened
        return core.ran("OFF", "RESET"), done.get("end"), done["missing"]


def test_an_update_that_wrote_slot_a_ends_with_off():
    """The FPGA loads its image only at power-on; a write that was cut and picked up again counts, too."""
    for cut in (False, True):
        got = ended("fpga_a", fpga_blob(150000, 41), cut)
        assert got == ([1, 0], "switched off", None), (cut, got)


def test_an_update_without_slot_a_ends_with_a_restart():
    got = ended("drive", blob(5000, 42))
    assert got == ([0, 1], "restarted", None), got


def test_a_refused_restart_says_the_files_are_written():
    for reason, words in (("WrongPhase", "is confirmed, but the loader did not restart the scope"),
                          ("NeedHello", "the loader lost the session at the end")):
        with tempfile.TemporaryDirectory() as tmp, Core() as core:
            core.proven(os.path.join(tmp, "b"))
            files = small_install(tmp, 25)

            def refuse(_payload, reason=reason):
                raise M.Refusal(reason)
            core.model.do_reset = refuse
            refused(lambda core=core, files=files: core.update(files, False), words, "switch", "off and on", kind="BootWritten")
            assert core.port.reopened == 0 and core.ran("COMMIT", "HELLO") == [1, 1]
            assert all(core.unit.bytes_of(area, 0, os.path.getsize(path)) == content(path) for area, path in files.items())


def test_a_slow_proof_and_a_slow_erase_are_waited_for():
    with tempfile.TemporaryDirectory() as tmp, Core() as core:
        core.backup(os.path.join(tmp, "b"))
        core.model.slow, core.model.first_erase_s, t0 = {"PROOF": 6.0}, 20.0, core.port.now()      # any WRITE piece may carry an erase
        core.prove(os.path.join(tmp, "b"))
        files = save(tmp, fpga_a=fpga_blob(70000, 24))
        core.update(files, False)
        assert core.port.now() - t0 >= 26.0 and core.port.reopened == 0 and core.ran("HELLO", "PROOF") == [1, 1]
        assert core.unit.bytes_of("fpga_a", 0, 70000) == content(files["fpga_a"])


# ---- the case of the first install sees a broken core
MUTANTS = (
    ("the app before the bootloader", 'INSTALL_ORDER = ["boot", "app",', 'INSTALL_ORDER = ["app", "boot",'),
    ("the drive before the FPGA image", '"fpga_a", "drive"];', '"drive", "fpga_a"];'),
    ("the restart behind slot A", 'if (area === "fpga_a") this.slotAWritten = true;', ""),
    ("the restart before the app", "await this.bootImage(item.data);", 'await this.bootImage(item.data); await this.ask("RESET");'),
    ("the proof sent twice", "    let bootWritten = false;\n", "    let bootWritten = false;\n    await this.prove(this.proofCrc);\n"),
)


def test_the_first_install_sees_a_broken_core():
    for name, good, bad in MUTANTS:
        with tempfile.TemporaryDirectory() as core_dir:
            for file in CORE_FILES:
                shutil.copy(os.path.join(HERE, file), core_dir)
            path = os.path.join(core_dir, "rl_session.js")
            source = content(path).decode()
            assert source.count(good) == 1, name
            with open(path, "w", encoding="utf-8") as f:
                f.write(source.replace(good, bad))
            try:
                first_install(core_dir)
            except (AssertionError, CoreError):
                continue
            raise AssertionError("not seen: " + name)


if __name__ == "__main__":
    heavy_guard("rl_session_test.py", "gf.sh wt -- python3 -I toolchain/flash/rl_session_test.py")
    if NODE is None:
        sys.exit("FAIL: node is not installed; rl_session_test.py runs rl_session.js and never skips")
    run_tests(globals(), "rl_session_test")
