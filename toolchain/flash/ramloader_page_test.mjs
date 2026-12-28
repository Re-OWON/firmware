// The test of ramloader.html under node: the page's own core (the files its script tags name) against the engine of the loader
// (ramloader-host, a unit of ramloader/host/engine_unit.mjs) through a fake navigator.serial with real web streams, a virtual clock and a fake backup folder.
// Run by ramloader_page_test.py, which gives the arguments: HTML path, oracle JSON path, path of ramloader-host, a directory for its
// chip files. Opens no port.
import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {makeHarness, unhex, hex, blob, appBlob, bootBlob, fpgaBlob} from "./ramloader_page_rig.mjs";

const [htmlPath, oraclePath, program, chipDir] = process.argv.slice(2);
const ORACLE = JSON.parse(readFileSync(oraclePath, "utf8"));
const html = readFileSync(htmlPath, "utf8");
// The page loads the core from these files, in this order, and holds the drawing and its pin line itself; the test runs the same files.
const CORE_FILES = ["rl_wire.js", "rl_session.js", "rl_page_state.js"];
assert.deepEqual([...html.matchAll(/<script(?: src="(.*?)")?>/g)].map((m) => m[1]), [...CORE_FILES, undefined]);
const PAGE_PIN = /^const LOADER_PIN = '(.*)';$/m.exec(html)[1];       // the pin of the image of ramloader-host (page_for_the_program)
assert.match(html, /new RL\.Controller\(\{[^}]*\bpin: LOADER_PIN\b/, "the page gives its pin to the Controller");

// the unit with the engine of the loader, the virtual clock, the fake navigator.serial and the fake folder: ramloader_page_rig.mjs (shared with the shots)
const {originalUnit, unit, DirectPort, VirtualClock, FakePort, FakeSerial, MemDir, Rig, settle, newUnit} = makeHarness({RL, ORACLE, program, dir: chipDir});

// The sizes of the unit as its HELLO gives them: the asserts below take them from here.
await newUnit();
const {DRIVE, SLOT_A, GAP, SLOT_B} = await (async () => {
  const port = new DirectPort(), session = new RL.Session(port.transport, port, () => {}, () => "");
  await session.connect();
  const length = (name) => session.hello.row(name).length;
  return {DRIVE: length("drive"), SLOT_A: length("fpga_a"), GAP: length("gap"), SLOT_B: length("fpga_b")};
})();

// ---------------------------------------------------------------- helpers
const COMMAND_WORDS = /\b(HELLO|READ|CHECK|WRITE|BOOT|COMMIT|STATUS|RESET|OFF|PROOF)\b|\bCRC\b(?!-)|--|\bunfreeze\b|run the command/;
// A sentence for the user: one line, ends with a full stop, no frame name, no command line word.
function plain(text) {
  assert.ok(typeof text === "string" && text.length > 0, "an empty sentence");
  assert.ok(!text.includes("\n") && text.endsWith("."), `not one plain sentence: ${text}`);
  assert.ok(!COMMAND_WORDS.test(text) && !text.includes("%"), `a frame name or command line word in: ${text}`);
  return text;
}

async function raises(Kind, fn, ...words) {
  try { await fn(); } catch (err) {
    assert.ok(err instanceof Kind, `expected ${Kind.name}, got ${err && err.constructor.name}: ${err && err.message}`);
    plain(err.message);
    for (const word of words) assert.ok(err.message.includes(word), `${JSON.stringify(word)} is not in: ${err.message}`);
    return err;
  }
  assert.fail(`no ${Kind.name}`);
}

const DATE = () => "2026-12-26T00:00:00+00:00";
const sessionOn = async (port = new DirectPort(), progress = () => {}) => { const s = new RL.Session(port.transport, port, progress, DATE); await s.connect(); return s; };

// A session that has taken a backup of its unit into `dir` and shown it to the loader as proof (what the page does before a write).
async function provenSession(port = new DirectPort(), dir = new MemDir(), progress = () => {}) {
  const session = await sessionOn(port, progress);
  const store = new RL.FolderStore(dir);
  const record = await session.backup(store);
  await session.prove(await RL.verifyBackup(await store.readAll(), session.hello, "the folder", record.files));
  return {session, port, dir, record};
}
const fresh = async () => { await unit.call({op: "new"}); return new DirectPort(); };
const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
const crcHex = (bytes) => RL.hex8(RL.crc32(bytes));

// ---------------------------------------------------------------- the cases
const CASES = [];
const test = (name, fn) => CASES.push([name, fn]);
const same = assert.deepEqual;

// ---- wire (DONE 2: the two example frames; DONE 4: constants; DONE 5: REOWON.UPP)
test("documented frames: HELLO and READ byte for byte, and read back by the FrameReader", () => {
  const hello = unhex("D5A5524C01" + "0201" + "0100" + "01" + "6FBDCC1F");
  same(RL.encode(RL.KINDS.HELLO, 0x0102, Uint8Array.of(1)), hello);
  const read = unhex("D5A5524C0307000900070010000000040000" + "8E0A3B67");
  const payload = new Uint8Array(9);
  new DataView(payload.buffer).setUint8(0, RL.AREAS.drive);
  new DataView(payload.buffer).setUint32(1, 0x1000, true);
  new DataView(payload.buffer).setUint32(5, 0x400, true);
  same(RL.encode(RL.KINDS.READ, 7, payload), read);
  const frames = new RL.FrameReader().feed(Uint8Array.from([...hello, ...read]));
  same(frames.map((f) => [f.kind, f.seq, hex(f.payload)]), [[1, 0x0102, "01"], [3, 7, hex(read.slice(9, 18))]]);
});

test("FrameReader: noise, a split of any kind, a flipped bit, a false header, an idle gap", () => {
  const good = [RL.encode(2, 3, Uint8Array.of(0x61, 0x62, 0x63)), RL.encode(8, 4)];
  const noise = Uint8Array.from([...Buffer.from("AT+CSQ\r\n"), ...good[0], 0xD5, 0xA5, 0x52, ...good[1], 0, 0, 0, 0, 0]);
  const want = [[2, 3, "616263"], [8, 4, ""]];
  const view = (frames) => frames.map((f) => [f.kind, f.seq, hex(f.payload)]);
  same(view(new RL.FrameReader().feed(noise)), want);
  const reader = new RL.FrameReader(), got = [];
  for (const byte of noise) got.push(...reader.feed(Uint8Array.of(byte)));
  same(view(got), want);
  const damaged = Uint8Array.from([...good[0], ...good[1]]);
  damaged[10] ^= 4;
  same(view(new RL.FrameReader().feed(damaged)), [want[1]]);
  const header = (length) => Uint8Array.from([...RL.SYNC, 1, 0, 0, length & 255, length >> 8]);
  const idle = new RL.FrameReader();
  same(idle.feed(Uint8Array.from([...header(1000), ...good[1]])), []);
  same(view(idle.idle()), [want[1]]);
  same(view(new RL.FrameReader().feed(Uint8Array.from([...header(1025), ...good[1]]))), [want[1]]);
});

test("constants equal those of ramloader_wire.py and ramloader.py (DONE 4)", () => {
  same([...RL.SYNC], ORACLE.sync);
  same(RL.WIRE, ORACLE.wire);
  same(RL.KINDS, ORACLE.kinds);
  same(RL.WRITE_KINDS, ORACLE.write_kinds);
  same(RL.IMAGE_FIELDS, ORACLE.image.fields);
  same(RL.LOADER_LIMITS, ORACLE.image.limits);
  same(RL.AREAS, ORACLE.areas);
  same(RL.ACCESS, ORACLE.access);
  same(Object.fromEntries(Object.entries(RL.REASONS).map(([code, name]) => [String(code), name])), ORACLE.reasons);
  same(RL.DEADLINE, ORACLE.deadline);
  same(RL.USB, ORACLE.usb);
  same(RL.TOOL, ORACLE.tool);
  same({head: RL.HELLO_HEAD, row: RL.ROW_BYTES}, ORACLE.hello);
  same({fields: RL.UPP.FIELDS, header: RL.UPP.HEADER, version: RL.UPP.VERSION}, ORACLE.upp);
  same(RL.KIND_NAMES, Object.fromEntries(Object.entries(ORACLE.kinds).map(([name, code]) => [code, name])));
  same(RL.AREA_NAMES, Object.fromEntries(Object.entries(ORACLE.areas).map(([name, code]) => [code, name])));
  for (const name of Object.keys(ORACLE.areas)) assert.ok(RL.AREA_LABEL[name], `a label for ${name}`);
  for (const name of Object.values(ORACLE.reasons)) assert.ok(RL.SENTENCES[name], `a sentence for ${name}`);
  same(Object.keys(RL.SENTENCES).sort(), Object.values(ORACLE.reasons).sort());
});

test("deadlines and the resend schedule equal the tool's (DONE 4)", () => {
  for (const [length, unit, want] of ORACLE.reply_samples) assert.ok(Math.abs(RL.replyDeadlineS(length, unit) - want) < 1e-9, `reply ${length} ${unit}`);
  for (const [length, unit, want] of ORACLE.write_samples) assert.ok(Math.abs(RL.writeDeadlineS(length, unit) - want) < 1e-9, `write ${length} ${unit}`);
  const gen = RL.resendTimes();
  same(ORACLE.resend.map(() => gen.next().value), ORACLE.resend);
  assert.equal(RL.replyDeadlineS(), RL.DEADLINE.BASE_S);
});

test("a REOWON.UPP built by toolchain/package gives the areas and CRC-32 of its parse (DONE 5)", () => {
  assert.ok(ORACLE.upp_cases.length >= 6);
  for (const c of ORACLE.upp_cases) {
    const blobBytes = unhex(c.hex);
    if (c.error !== undefined) {
      assert.throws(() => RL.parseUpdateFile(blobBytes), (err) => err.message === c.error, c.name);
      continue;
    }
    const parsed = RL.parseUpdateFile(blobBytes);
    same([parsed.commit, parsed.loadAddress, parsed.app.length, RL.crc32(parsed.app)], [c.commit, c.load_address, c.app_length, c.app_crc], c.name);
    if (c.fpga === null) assert.equal(parsed.fpga, null, c.name);
    else same([parsed.fpga.image.length, RL.crc32(parsed.fpga.image), parsed.fpga.imageId, parsed.fpga.mapRev],
      [c.fpga.length, c.fpga.crc, c.fpga.image_id, c.fpga.map_rev], c.name);
    // the area bytes the page takes out of the file: app -> app, FPGA image -> slot A, nothing for the others
    const app = RL.sourceBytes("REOWON.UPP", blobBytes, "app");
    same([app.data.length, app.loadAddress], [c.app_length, c.load_address], c.name);
    if (c.fpga) same(RL.crc32(RL.sourceBytes("REOWON.UPP", blobBytes, "fpga_a").data), c.fpga.crc, c.name);
    else assert.throws(() => RL.sourceBytes("REOWON.UPP", blobBytes, "fpga_a"), (err) => err instanceof RL.Failure && /an app only/.test(err.message), c.name);
    for (const area of ["boot", "drive", "fpga_b"]) assert.throws(() => RL.sourceBytes("REOWON.UPP", blobBytes, area), RL.Failure, `${c.name} ${area}`);
  }
  const plain_file = Uint8Array.of(1, 2, 3);
  same(RL.sourceBytes("x.bin", plain_file, "drive"), {data: plain_file, loadAddress: null});
});

// ---- the Web Serial adapter over the fake navigator.serial (DONE 1)
async function webPort(rig) {
  const port = new RL.WebSerialPort(rig.serial, rig.clock, PAGE_PIN);
  await port.choose();
  await rig.run(port.open());
  return port;
}

async function webSession(rig, progress = () => {}) {
  const port = await webPort(rig);
  const session = new RL.Session(port.transport, port, progress, DATE);
  await rig.run(session.connect());
  return {port, session};
}

test("port: no port chosen gives the sentence for a loader that is not running; other refusals and no Web Serial have their own", async () => {
  const rig = await newUnit();
  rig.serial.offered = false;
  await raises(RL.Failure, () => new RL.WebSerialPort(rig.serial, rig.clock).choose(), "The loader is not running");
  same(rig.serial.requests, [{filters: [{usbVendorId: ORACLE.usb.vendor, usbProductId: ORACLE.usb.product}]}]);
  const blocked = {requestPort: async () => { throw new DOMException("Access denied.", "SecurityError"); }};
  await raises(RL.Failure, () => new RL.WebSerialPort(blocked, rig.clock).choose(), "did not offer", "Access denied");
  await raises(RL.Failure, () => new RL.WebSerialPort(undefined, rig.clock).choose(), "cannot use a serial port");
});

test("port: a normal request over the streams, the open options and the clock are those of the tool", async () => {
  const rig = await newUnit();
  const {session} = await webSession(rig);
  assert.equal(rig.opens, 1);
  assert.equal(session.hello.row("drive").length, DRIVE);
  const t0 = rig.clock.now();
  await rig.run(session.host.sleep(2.0));
  assert.ok(Math.abs(rig.clock.now() - t0 - 2.0) < 1e-6);
  assert.equal((await rig.run(session.status())).phase, 0);
});

test("port: a receive that timed out leaves its read pending and the bytes of that read reach the next receive", async () => {
  const rig = await newUnit();
  const port = await webPort(rig);
  same(await rig.run(port.transport.receive(200)), new Uint8Array(0));
  same(await rig.run(port.transport.receive(200)), new Uint8Array(0));
  rig.serial.port.deliver(Uint8Array.of(1, 2, 3));
  same([...await rig.run(port.transport.receive(200))], [1, 2, 3]);
  const waiting = port.transport.receive(5000);
  rig.serial.port.deliver(Uint8Array.of(9));
  same([...await rig.run(waiting)], [9]);
});

test("port: a cut that is silent ends in the sentence of the deadline; a stream error is a lost link at once", async () => {
  const rig = await newUnit();
  const {session} = await webSession(rig);
  await unit.fault("cut_at", {value: await unit.query("sent")});
  const t0 = rig.clock.now();
  await raises(RL.LinkLost, () => rig.run(session.status()), "does not answer");
  assert.ok(rig.clock.now() - t0 >= RL.DEADLINE.BASE_S - 1e-6);
  assert.equal(session.link.resent, 2);                  // at 0.5 s and 1.5 s; the next would be at 3.5 s
  const rig2 = await newUnit();
  const second = await webSession(rig2);
  const waiting = second.port.transport.receive(5000);
  rig2.serial.port.unplug();
  await raises(RL.LinkLost, () => rig2.run(waiting), "closed by the browser");
  await raises(RL.LinkLost, () => rig2.run(second.session.status()), "refused the data");
  assert.ok(rig2.clock.now() < 1);
});

test("port: reopening finds the unit by getPorts() and takes the new port object after a plug", async () => {
  const rig = await newUnit();
  const {port, session} = await webSession(rig);
  const old = rig.serial.port;
  assert.equal(port.port, old);
  rig.serial.replug();
  await rig.run(session.reconnect());
  assert.notEqual(rig.serial.port, old);
  assert.equal(port.port, rig.serial.port);
  assert.equal(await unit.query("reopened"), 1);
  assert.equal(rig.opens, 2);
  assert.equal((await rig.run(session.status())).phase, 0);
  assert.equal(old.isOpen, false);
});

test("port: a reopening that fails, and a unit that is not listed any more, are a lost link", async () => {
  const rig = await newUnit();
  const {port} = await webSession(rig);
  await unit.fault("reopen_fails", {value: true});
  await raises(RL.LinkLost, () => rig.run(port.reopen()), "cannot be opened");
  assert.equal(rig.serial.port.isOpen, false);
  await unit.fault("reopen_fails", {value: false});
  rig.serial.known = false;
  await raises(RL.LinkLost, () => rig.run(port.reopen()), "not found");
  rig.serial.known = true;
  await rig.run(port.reopen());
  assert.equal(await unit.query("reopened"), 1);
});

// ---- backup (DONE 1: backup ok, second backup and other unit, one wrong byte)
test("backup: five files with lengths from HELLO, CRC-32 and SHA-256 of the bytes in the unit, manifest last", async () => {
  await fresh();
  const dir = new MemDir(), session = await sessionOn();
  const record = await session.backup(new RL.FolderStore(dir));
  same([...dir.files.keys()].sort(), ["drive.bin", "fpga.bin", "internal.bin", "manifest.json", "option.bin"]);
  assert.equal(dir.log[dir.log.length - 1], "manifest.json");
  assert.equal(dir.log.length, 5);
  const manifest = JSON.parse(Buffer.from(dir.files.get("manifest.json")).toString());
  same(manifest, JSON.parse(JSON.stringify(record)));
  const INTERNAL = session.hello.row("internal").length;
  const sizes = {"internal.bin": INTERNAL, "option.bin": 48, "drive.bin": DRIVE, "fpga.bin": SLOT_A + GAP + SLOT_B};
  for (const [name, size] of Object.entries(sizes)) {
    const data = dir.files.get(name);
    assert.equal(data.length, size); assert.equal(manifest.files[name].length, size);
    assert.equal(manifest.files[name].crc32, crcHex(data)); assert.equal(manifest.files[name].sha256, sha256(data));
  }
  assert.equal(hex(dir.files.get("internal.bin")), await unit.query("bytes", {area: "internal", offset: 0, length: INTERNAL}));
  assert.equal(hex(dir.files.get("drive.bin")), await unit.query("bytes", {area: "drive", offset: 0, length: DRIVE}));
  same([manifest.chip_id, manifest.jedec_drive, manifest.jedec_fpga, manifest.date], ["0f300e04", "c84017", "c84015", DATE()]);
  same(manifest.files["fpga.bin"].parts.map((p) => p.area), ["fpga_a", "gap", "fpga_b"]);
  assert.equal(manifest.areas.drive.length, DRIVE);
  assert.equal(await RL.verifyBackup(await new RL.FolderStore(dir).readAll(), session.hello, "the folder", record.files), RL.crc32(dir.files.get("internal.bin")));
});

test("backup: a folder with a manifest is refused; another unit gives other file sizes; downloads give the same files, manifest last", async () => {
  await fresh();
  const dir = new MemDir(), session = await sessionOn();
  await session.backup(new RL.FolderStore(dir));
  await raises(RL.Failure, () => session.backup(new RL.FolderStore(dir)), "already holds a backup");
  // The engine has one area table: the unit with smaller chips is a HELLO whose rows for the last area of each chip name less. The CRC-32
  // the page compares each file with is the engine's own, over the length the page asks for.
  await fresh();
  await unit.call({op: "model", set: {area_lengths: {drive: 0x20000, fpga_b: 0x30000}}});
  const other = new MemDir(), manifest = await (await sessionOn(new DirectPort())).backup(new RL.FolderStore(other));
  const smaller = {"drive.bin": 0x20000, "fpga.bin": SLOT_A + GAP + 0x30000}, whole = {"drive.bin": DRIVE, "fpga.bin": SLOT_A + GAP + SLOT_B};
  for (const [name, length] of Object.entries(smaller)) {
    assert.ok(length < whole[name], name);
    assert.equal(dir.files.get(name).length, whole[name]);
    assert.equal(manifest.files[name].length, length);
    assert.equal(crcHex(other.files.get(name)), crcHex(dir.files.get(name).subarray(0, length)));
  }
  same([manifest.areas.drive.length, manifest.areas.fpga_b.length], [0x20000, 0x30000]);
  await fresh();
  const downloads = [], saved = await sessionOn();
  const record = await saved.backup(new RL.DownloadStore((name, data) => downloads.push([name, data])));
  same(downloads.map(([name]) => name), ["internal.bin", "option.bin", "drive.bin", "fpga.bin", "manifest.json"]);
  const chosen = await RL.readChosen(downloads.map(([name, data]) => ({name, arrayBuffer: async () => data.slice().buffer})));
  assert.equal(await RL.verifyBackup(chosen, saved.hello, "the chosen files", record.files), RL.crc32(chosen["internal.bin"]));
});

test("backup: one wrong byte in a read is found by the loader's second CRC, no manifest, and no proof from that folder", async () => {
  for (const [area, offset] of [["drive", 100], ["internal", 70000], ["opt", 3], ["fpga_b", 5]]) {
    await fresh();
    await unit.fault("read_glitch", {area, offset, mask: 0x10});
    const dir = new MemDir(), session = await sessionOn();
    await raises(RL.Failure, () => session.backup(new RL.FolderStore(dir)), "not trusted", "No manifest was written");
    assert.ok(!dir.files.has("manifest.json"), area);
    await raises(RL.Failure, async () => RL.verifyBackup(await new RL.FolderStore(dir).readAll(), session.hello, "the folder"), "No finished backup");
  }
});

test("backup: a disk that keeps a wrong byte is found when the page reads the file back", async () => {
  await fresh();
  const dir = new MemDir(), session = await sessionOn();
  dir.corrupt = {name: "drive.bin", at: 7};
  await raises(RL.Failure, () => session.backup(new RL.FolderStore(dir)), "not trusted", "No manifest was written");
  assert.ok(!dir.files.has("manifest.json"));
});

// ---- link faults (DONE 1: lost and damaged frames, long reply, deadlines)
const hexFiles = (dir) => Object.fromEntries([...dir.files].map(([name, data]) => [name, hex(data)]));

async function backupRun() {
  const dir = new MemDir(), session = await sessionOn(await fresh());
  await session.backup(new RL.FolderStore(dir));
  return hexFiles(dir);
}

test("link: a lost reply, a damaged reply, a damaged and a lost request are all mended by the resend, each command runs once", async () => {
  const baseFiles = await backupRun(), baseExecuted = await unit.query("executed");
  for (const name of ["reply_lost", "reply_damaged", "request_damaged", "request_lost"]) {
    await unit.call({op: "new"});
    await unit.fault(name, {at: [5, 400, 900]});
    const dir = new MemDir(), session = await sessionOn();
    await session.backup(new RL.FolderStore(dir));
    assert.ok(session.link.resent >= 3, `${name}: resent ${session.link.resent}`);
    same(hexFiles(dir), baseFiles, name);
    same(await unit.query("executed"), baseExecuted, name);
  }
});

test("link: a reply that takes 6 s is one execution (the copies are dropped); the default deadline would have lost it", async () => {
  const {session, port} = await provenSession(await fresh());
  await unit.call({op: "model", set: {slow: {PROOF: 6.0}}});
  const t0 = port.now();
  await session.prove(session.proofCrc);
  assert.ok(port.now() - t0 >= 6.0 && session.link.resent >= 2);
  assert.equal((await unit.query("executed")).PROOF, 2);          // one for the backup, one now: not one per resend
  const dropped = session.link.dropped;
  assert.equal((await session.status()).phase, 0);
  assert.ok(session.link.dropped >= dropped);
  assert.ok(RL.replyDeadlineS(0x80000) > 6.0 && RL.replyDeadlineS() < 6.0);
  await unit.call({op: "model", set: {slow: {CRC: 400.0}}});
  await raises(RL.LinkLost, () => session.crc("boot", 0, 100), "does not answer", "checking a range");
});

// A transport that is nothing but {send, receive(ms)} over the unit, no Web Serial class: receive waits the WHOLE ms (the contract of the
// tools: what arrived within ms), so every early return of the session is the page's own. The clock is the unit's (advance).
function plainTransport() {
  const state = {t: 0, sent: 0, receives: [], reopened: 0};
  const advance = async (seconds) => { const r = await unit.call({op: "advance", s: seconds}); state.t = r.t; return r.data ?? []; };
  const transport = {
    async send(bytes) { state.sent++; await unit.call({op: "send", data: bytes}); },
    async receive(ms) {
      state.receives.push(ms);
      const end = state.t + ms / 1000, chunks = [];
      while (state.t < end - 1e-9) chunks.push(...await advance(end - state.t));
      return Uint8Array.from(chunks);
    },
  };
  const host = {
    now: () => state.t, sleep: (seconds) => transport.receive(seconds * 1000), loaderPin: () => RL.parsePin(ORACLE.image.pin),
    reopen: async () => { await unit.call({op: "reopen"}); state.reopened++; },
  };
  return {state, transport, host};
}

test("transport: the session runs over a plain {send, receive(ms)} object that waits its whole ms, replies are seen within one slice", async () => {
  await fresh();
  const {state, transport, host} = plainTransport();
  same(Object.keys(transport).sort(), ["receive", "send"]);
  const session = new RL.Session(transport, host, () => {}, DATE);
  await session.connect();
  assert.equal(session.hello.row("drive").length, DRIVE);
  assert.equal((await session.status()).phase, 0);
  // the cost of the whole-ms wait: at most one slice more per request than the early return of the direct port
  const requests = 20, t0 = state.t, sent0 = state.sent;
  for (let i = 0; i < requests; i++) await session.status();
  const slow = (state.t - t0) / (state.sent - sent0);
  const port = await fresh();
  const early = await sessionOn(port);
  const p0 = port.t;
  for (let i = 0; i < requests; i++) await early.status();
  const fast = (port.t - p0) / requests;
  assert.ok(slow - fast <= RL.RECEIVE_SLICE_S + 1e-9, `per request ${slow} s against ${fast} s`);
  assert.ok(state.receives.every((ms) => ms <= RL.RECEIVE_SLICE_S * 1000 + 1e-9), "no receive of the session is longer than a slice");
  // the backup and a write over it: framing, proof and pin are the page's, the transport only moves bytes
  await unit.call({op: "new"});
  const second = plainTransport();
  const proven = new RL.Session(second.transport, second.host, () => {}, DATE);
  await proven.connect();
  const store = new RL.FolderStore(new MemDir());
  const record = await proven.backup(store);
  await proven.prove(await RL.verifyBackup(await store.readAll(), proven.hello, "the folder", record.files));
  const image = fpgaBlob(3 * PIECE, 70);
  same(await proven.writeArea("fpga_a", image), {area: "fpga_a", offset: 0, length: image.length, crc32: RL.crc32(image)});
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

test("transport: a loader that is silent ends in the deadline sentence over the plain transport, the reopen is the host's", async () => {
  await fresh();
  await unit.fault("request_lost", {at: "all"});
  const {state, transport, host} = plainTransport();
  await raises(RL.LinkLost, () => new RL.Session(transport, host, () => {}, DATE).connect(), "connecting", "cable");
  assert.ok(state.t >= RL.DEADLINE.BASE_S - 1e-6 && state.t < RL.DEADLINE.BASE_S + 1);
});

test("link: a dead loader gives one sentence naming what was done, after the base deadline", async () => {
  const port = await fresh();
  await unit.fault("request_lost", {at: "all"});
  await raises(RL.LinkLost, () => new RL.Session(port.transport, port, () => {}, DATE).connect(), "connecting", "cable");
  assert.ok(port.now() >= RL.DEADLINE.BASE_S - 1e-6 && port.now() < RL.DEADLINE.BASE_S + 1);
});

// ---- writes (DONE 1: re-write, app cut, unfreeze, guards, wrong CRC, low battery, cut at half)
const UNIT64K = 65536, PIECE = RL.WIRE.PIECE_BYTES;
const bytesOf = (area, offset, length) => unit.query("bytes", {area, offset, length});

test("write: a re-write programs nothing, the FPGA tail stays 0xFF, a part of the drive keeps the rest, bad arguments write nothing", async () => {
  const {session} = await provenSession(await fresh());
  const gapBefore = await bytesOf("fpga_b", 0, 4096), driveBefore = await bytesOf("drive", 0, DRIVE);
  const image = fpgaBlob(70000);
  same(await session.writeArea("fpga_a", image), {area: "fpga_a", offset: 0, length: 70000, crc32: RL.crc32(image)});
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 0]]);      // the header comes last
  same(await unit.query("erased"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, 70000), hex(image));
  assert.equal(await bytesOf("fpga_a", 70000, 2 * UNIT64K - 70000), "ff".repeat(2 * UNIT64K - 70000));
  assert.equal(await bytesOf("fpga_b", 0, 4096), gapBefore);
  same(await unit.query("unfinished"), []);
  const writes = (await unit.query("executed")).WRITE;
  await session.writeArea("fpga_a", image);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 0]]);      // the header comes last
  assert.ok((await unit.query("executed")).WRITE > writes);
  const part = blob(5000, 6);
  await session.writeArea("drive", part, 4096);
  same((await unit.query("programmed")).slice(2), [["drive", 4096], ["drive", 8192]]);
  assert.equal(await bytesOf("drive", 4096, 5000), hex(part));
  assert.equal(await bytesOf("drive", 0, 4096), driveBefore.slice(0, 2 * 4096));
  assert.equal(await bytesOf("drive", 9096, DRIVE - 9096), driveBefore.slice(2 * 9096));
  await raises(RL.Failure, () => session.writeArea("drive", part, DRIVE - 10), "do not fit");
  await raises(RL.Failure, () => session.writeArea("drive", new Uint8Array(0)), "empty");
  await raises(RL.Failure, () => session.writeArea("cal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("internal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("fpga_b", part), "switch");
  assert.equal((await unit.query("programmed")).length, 4);
});

test("write: a cut in an app write is answered by the new-backup sentence (the write changed what the proof is about)", async () => {
  const {session} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 3 * PIECE});
  const err = await raises(RL.Failure, () => session.writeArea("app", appBlob(9000, 41)), "internal flash", "changed since the backup", "new backup");
  assert.ok(!(err instanceof RL.Refused) && !(err instanceof RL.Interrupted));
  assert.equal(await unit.query("reopened"), 1);
  same(await unit.query("programmed"), [["app", 0]]);
});

test("write: FPGA slot B only with its switch", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(30000, 8);
  await session.writeArea("fpga_b", image, 0, true);
  assert.equal(await bytesOf("fpga_b", 0, 30000), hex(image));
  same(await unit.query("programmed"), [["fpga_b", 0]]);
  assert.equal(await bytesOf("fpga_b", 30000, UNIT64K - 30000), "ff".repeat(UNIT64K - 30000));
});

test("write guards: no folder, no manifest, another unit, another state, a damaged file: one sentence and no WRITE", async () => {
  const port = await fresh(), session = await sessionOn(port), dir = new MemDir();
  const before = await bytesOf("drive", 0, DRIVE) + await bytesOf("fpga_a", 0, SLOT_A);
  const check = (files, s = session) => RL.verifyBackup(files, s.hello, "the folder");
  await raises(RL.Failure, () => check({}), "No finished backup");
  await raises(RL.Failure, async () => check(await new RL.FolderStore(dir).readAll()), "No finished backup");
  await session.backup(new RL.FolderStore(dir));
  const files = await new RL.FolderStore(dir).readAll();
  await unit.call({op: "new"});
  await unit.call({op: "unit", set: {chip_id: 0x11111111}});
  await raises(RL.Failure, async () => check(files, await sessionOn(new DirectPort())), "another unit");
  assert.equal((await unit.query("executed")).PROOF, undefined);
  await unit.call({op: "new"});
  await unit.call({op: "unit", poke: [{memory: "internal", offset: 100, xor: 1}]});
  const changed = await sessionOn(new DirectPort());
  await raises(RL.Refused, async () => changed.prove(await check(files, changed)), "another state");
  await fresh();
  const flashed = await sessionOn(new DirectPort());
  for (const name of ["internal.bin", "drive.bin", "fpga.bin", "option.bin"]) {
    const damaged = {...files, [name]: Uint8Array.from(files[name])};
    damaged[name][7] ^= 1;
    await raises(RL.Failure, () => check(damaged, flashed), "damaged", name);
  }
  assert.equal((await unit.query("executed")).PROOF, undefined);
  // a page that skipped its own guards meets the guard of the loader: no WRITE before PROOF
  const image = blob(3000);
  await raises(RL.Refused, async () => { await flashed.stream("CHECK", "drive", 0, 0, image); await flashed.stream("WRITE", "drive", 0, 0, image); }, "backup");
  assert.equal((await unit.query("executed")).WRITE, 1);
  same(await unit.query("erased"), []);
  assert.equal(await bytesOf("drive", 0, DRIVE) + await bytesOf("fpga_a", 0, SLOT_A), before);
});

test("write: a damaged piece is a CRC sentence (nothing written in CHECK, area unfinished in WRITE), a second run repairs it, a wrong proof is refused", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(150000, 9);
  await unit.fault("stream_glitch", {command: "CHECK", offset: 0, mask: 1});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32", "damaged");
  assert.equal((await unit.query("executed")).WRITE, undefined);
  same(await unit.query("erased"), []);
  await unit.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  const err = await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32");
  assert.equal(RL.REASONS[err.reason], "CrcMismatch");
  same(await unit.query("unfinished"), ["fpga_a"]);
  await session.connect();
  same(session.hello.unfinishedNames(), ["fpga_a"]);
  await session.prove(session.proofCrc);
  await session.writeArea("fpga_a", image);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
  const done = await unit.query("programmed");
  assert.ok(done.filter(([area, offset]) => area === "fpga_a" && offset === 0).length <= 2 && new Set(done.map(String)).size === 3);
  await raises(RL.Refused, () => session.prove(1234), "not the one of the stored backup");
  assert.equal((await unit.query("executed")).PROOF, 3);
  await session.writeArea("fpga_a", fpgaBlob(150000, 17));              // the proof before the wrong one still holds
  assert.equal((await unit.query("executed")).PROOF, 3);
});

test("write: low battery is refused before an erase; the loader reads it where a WRITE opens, so a drop during one stops the next", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(150000, 10);
  await unit.call({op: "unit", set: {battery_mv: 3000}});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "battery");
  same(await unit.query("erased"), []);
  assert.equal((await session.status()).batteryMv, 3000);
  await unit.call({op: "unit", set: {battery_mv: 4000}});
  await unit.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: 3000});
  await session.writeArea("fpga_a", image);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  const erased = await unit.query("erased");
  await raises(RL.Refused, () => session.writeArea("fpga_a", fpgaBlob(150000, 16)), "battery");
  same(await unit.query("erased"), erased);
});

test("write: a link cut at half of a WRITE is picked up in the run: reopen, HELLO, proof again, only the missing units", async () => {
  const {session} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  const image = fpgaBlob(150000, 11);
  await session.writeArea("fpga_a", image);
  assert.equal(await unit.query("reopened"), 1);
  const executed = await unit.query("executed");
  assert.equal(executed.HELLO, 2); assert.equal(executed.PROOF, 2);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

test("write: a port that does not come back ends in one sentence; the second run (new port, HELLO shows the unfinished area) writes the rest", async () => {
  const {session, dir, record} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  const image = fpgaBlob(150000, 12);
  const err = await raises(RL.Interrupted, () => session.writeArea("fpga_a", image), "link to the loader was lost", "writing FPGA slot A", "same step again");
  assert.ok(err.message.includes(" of 150000 bytes"));
  assert.equal(await unit.query("reopened"), 0);
  // the cut is in the second block: the first one is programmed, but for the 64 bytes of its header, which the loader writes last
  same(await unit.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, 64), "ff".repeat(64));
  same(await unit.query("unfinished"), ["fpga_a"]);
  await unit.fault("no_hook");
  await unit.fault("reopen_fails", {value: false});
  await unit.call({op: "new_port"});
  const second = await sessionOn(new DirectPort());
  same(second.hello.unfinishedNames(), ["fpga_a"]);
  await second.prove(await RL.verifyBackup(await new RL.FolderStore(dir).readAll(), second.hello, "the folder", record.files));
  await second.writeArea("fpga_a", image);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

// ---- boot (DONE 1: boot + COMMIT, refusals, silence after COMMIT)
const BOOT_COUNTS = (executed, before) => ["COMMIT", "STATUS", "CRC", "RESET"].map((k) => (executed[k] || 0) - (before[k] || 0));

test("boot: COMMIT, the loader writes alone, STATUS at the deadline of the write, CRC of the boot area, RESET", async () => {
  const events = [];
  const {session, port} = await provenSession(await fresh(), new MemDir(), (e) => events.push(e));
  const image = bootBlob(5000, 13), before = await unit.query("executed"), t0 = port.now();
  const text = await session.bootImage(image);
  plain(text);
  assert.ok(text.includes("confirmed") && text.includes(RL.hex8(RL.crc32(image))));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(port.now() - t0 >= ORACLE.boot_write_s);
  same(BOOT_COUNTS(await unit.query("executed"), before), [1, 1, 1, 1]);
  assert.equal(await unit.query("gone"), true);
  assert.ok(RL.writeDeadlineS(5000, 2048) > ORACLE.boot_write_s && ORACLE.boot_write_s > RL.replyDeadlineS());
  const sent = events.findIndex((e) => e.what === "commit-sent"), confirmed = events.findIndex((e) => e.what === "commit-confirmed");
  assert.ok(sent >= 0 && confirmed > sent && events[sent].deadlineS === RL.writeDeadlineS(5000, 2048));
});

test("boot: no proof, an image that does not fit, a flash fault after COMMIT (no restart, second try), a CRC that differs (no restart)", async () => {
  const image = bootBlob(5000, 14);
  await fresh();
  const bare = await sessionOn(new DirectPort()), bootBefore = await bytesOf("boot", 0, 5000);
  await raises(RL.Refused, () => bare.bootImage(image), "not ready");
  assert.equal(await bytesOf("boot", 0, 5000), bootBefore);
  await raises(RL.Failure, async () => bare.bootImage(blob(0x6001)), "does not fit");
  await raises(RL.Failure, async () => bare.bootImage(new Uint8Array(0)), "does not fit");
  const {session} = await provenSession(await fresh());
  await unit.call({op: "model", set: {commit_fault: true}});
  await raises(RL.Failure, () => session.bootImage(image), "unfinished", "do not restart");
  assert.equal((await unit.query("executed")).RESET, undefined);
  assert.equal(await unit.query("gone"), false);
  same(await unit.query("unfinished"), ["boot"]);
  await unit.call({op: "model", set: {commit_fault: false}});
  assert.ok((await session.bootImage(image)).includes("confirmed"));
  same(await unit.query("unfinished"), []);
  const {session: second} = await provenSession(await fresh());
  const crc = second.crc.bind(second);
  second.crc = async (...args) => ((await crc(...args)) ^ 1) >>> 0;
  await raises(RL.Failure, () => second.bootImage(image), "CRC-32 of the bootloader", "do not restart");
  assert.equal((await unit.query("executed")).RESET, undefined);
});

test("boot: silence after COMMIT is one sentence that says the state is not known, after the deadline of the write, no RESET", async () => {
  const {session, port} = await provenSession(await fresh());
  await unit.call({op: "model", set: {hang_after_commit: true}});
  const err = await raises(RL.Interrupted, () => session.bootImage(bootBlob(5000, 15)), "not known", "did not answer");
  assert.ok(!(err instanceof RL.LinkLost));
  const executed = await unit.query("executed");
  assert.equal(executed.COMMIT, 1); assert.equal(executed.RESET, undefined);
  assert.ok(port.now() >= RL.writeDeadlineS(5000, 2048));
});

// ---- the update file and a whole update (DONE 1: REOWON.UPP app, fpga_a, boot refused; update order)
const UPP_GOOD = () => unhex(ORACLE.upp_cases.find((c) => c.name === "app and fpga").hex);

test("update file: its app and its FPGA image are written, nothing for the other areas; the app is linked for the address of the loader's app area", async () => {
  const {session} = await provenSession(await fresh());
  const file = UPP_GOOD(), app = RL.sourceBytes("REOWON.UPP", file, "app"), fpga = RL.sourceBytes("REOWON.UPP", file, "fpga_a");
  assert.equal(app.loadAddress, session.hello.row("app").start);
  await session.writeArea("app", app.data);
  assert.equal(await bytesOf("app", 0, app.data.length), hex(app.data));
  same(await unit.query("programmed"), [["app", 0], ["app", 2048], ["app", 0x76800]]);      // the record comes last
  await session.writeArea("fpga_a", fpga.data);
  assert.equal(await bytesOf("fpga_a", 0, fpga.data.length), hex(fpga.data));
  for (const [area, words] of [["boot", "the bootloader"], ["drive", "the drive"], ["fpga_b", "FPGA slot B"]]) {
    assert.throws(() => RL.sourceBytes("REOWON.UPP", file, area), (e) => e instanceof RL.Failure && plain(e.message).includes(`nothing for ${words}`), area);
  }
  const only = unhex(ORACLE.upp_cases.find((c) => c.name === "app only").hex);
  assert.throws(() => RL.sourceBytes("REOWON.UPP", only, "fpga_a"), /an app only/);
  const broken = Uint8Array.from(file); broken[broken.length - 1] ^= 1;
  assert.throws(() => RL.sourceBytes("REOWON.UPP", broken, "app"), (e) => e instanceof RL.Failure && e.message.includes("no good update file"));
});

test("update: one proof carries the writes of every area in the order of the tool, the bootloader last", async () => {
  const {session} = await provenSession(await fresh());
  const images = {fpga_b: fpgaBlob(20000, 20000), fpga_a: fpgaBlob(70000, 70000), drive: blob(5000, 5000), app: appBlob(3000, 3000), boot: bootBlob(4000, 4000)};
  for (const area of RL.TOOL.UPDATE_ORDER) {
    if (area === "boot") assert.ok((await session.bootImage(images.boot)).includes("confirmed"));
    else await session.writeArea(area, images[area], 0, area === "fpga_b");
  }
  assert.deepEqual([...new Set((await unit.query("programmed")).map(([area]) => area))], ["fpga_b", "fpga_a", "drive", "app", "boot"]);
  assert.equal((await unit.query("executed")).PROOF, 1);
  assert.equal(await bytesOf("boot", 0, 4000), hex(images.boot));
  assert.equal(await bytesOf("app", 0, 3000), hex(images.app));
});

// ---- the same over WebSerialPort and the Rig: streams, timers and the clock of the page's adapter
async function webProven(rig, progress = () => {}) {
  const {port, session} = await webSession(rig, progress);
  const dir = new MemDir(), store = new RL.FolderStore(dir);
  const record = await rig.run(session.backup(store));
  const crc = await RL.verifyBackup(await store.readAll(), session.hello, "the folder", record.files);
  await rig.run(session.prove(crc));
  return {port, session, dir};
}

// ---- the unit of the rig (ramloader/host/engine_unit.mjs)
test("unit: the query of the unfinished areas is no request of the link: the session, its proof and its sequence go on", async () => {
  const {session} = await provenSession(await fresh()), image = fpgaBlob(150000, 90);
  await unit.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32");
  const executed = await unit.query("executed");
  same(await unit.query("unfinished"), ["fpga_a"]);
  same(await unit.query("executed"), executed);
  assert.equal((await session.status()).phase, 0);
  await session.writeArea("fpga_a", image);               // the proof still holds
  same(await unit.query("unfinished"), []);
});

test("unit: the program has ended when the reply of RESET or OFF is there; the power cut in a COMMIT starts it again", async () => {
  for (const kind of ["RESET", "OFF"]) {
    const port = await fresh();
    await sessionOn(port);
    await port.send(RL.encode(RL.KINDS[kind], 1));
    assert.equal(await unit.query("gone"), true, kind);
  }
  const {session} = await provenSession(await fresh()), starts = unit.starts;
  await unit.call({op: "model", set: {restart_in_commit: true}});
  await session.bootImage(bootBlob(5000, 91)).catch(() => {});
  assert.equal(unit.starts, starts + 1);
});

test("unit: the time of a slow reply passes once for a request, not for its repeats", async () => {
  const port = await fresh();
  await sessionOn(port);
  await unit.call({op: "model", set: {slow: {STATUS: 6.0}}});
  const frame = RL.encode(RL.KINDS.STATUS, 1), t0 = port.t;
  for (let i = 0; i < 3; i++) await port.send(frame);
  for (let i = 0; i < 3; i++) assert.ok((await port.receive(60)).length > 0, `reply ${i}`);
  assert.ok(Math.abs(port.t - t0 - 6.0) < 1e-9, `${port.t - t0} s`);
});

test("rig: a normal write over the streams, with progress", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = fpgaBlob(150000, 31);
  same(await rig.run(session.writeArea("fpga_a", image)), {area: "fpga_a", offset: 0, length: image.length, crc32: RL.crc32(image)});
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  const writes = events.filter((e) => e.what === "write");
  assert.ok(writes.length >= 150 && writes[writes.length - 1].done === image.length && writes[writes.length - 1].total === image.length);
  assert.equal(rig.opens, 1);
});

test("rig: a cut in a WRITE, the page reopens the port by getPorts() and writes the missing units", async () => {
  const rig = await newUnit();
  const {session} = await webProven(rig);
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  rig.serial.replug();
  const image = fpgaBlob(150000, 32), t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.equal(await unit.query("reopened"), 1);
  assert.equal(rig.opens, 2);
  assert.ok(rig.clock.now() - t0 >= RL.DEADLINE.BASE_S + RL.TOOL.RECONNECT_PAUSE_S);
  assert.equal(session.host.port, rig.serial.port);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
});

test("rig: boot with COMMIT over the streams, the wait for the loader's write is the clock of the page", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = bootBlob(5000, 33), t0 = rig.clock.now();
  const text = await rig.run(session.bootImage(image));
  assert.ok(text.includes("confirmed"));
  assert.ok(rig.clock.now() - t0 >= ORACLE.boot_write_s);
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.equal(await unit.query("gone"), true);
  assert.ok(events.some((e) => e.what === "commit-confirmed"));
});

test("rig: the cable pulled in a WRITE (a stream error): a lost link at once, the same port object is opened again", async () => {
  const rig = await newUnit(), plug = {pulled: false};
  const {session} = await webProven(rig, (e) => {
    if (e.what === "write" && e.done >= 70 * PIECE && !plug.pulled) { plug.pulled = true; rig.serial.port.unplug(); }
  });
  const image = fpgaBlob(150000, 34), port = rig.serial.port, t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.ok(plug.pulled && rig.serial.port === port && rig.opens === 2);
  assert.ok(rig.clock.now() - t0 < RL.DEADLINE.BASE_S + 2 * RL.TOOL.RECONNECT_PAUSE_S + 20);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

// ---- the colours of the page: every text colour on every background it is drawn on, at least 4.5:1 (WCAG AA), light and dark
function luminance(hexColor) {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(hexColor.slice(i, i + 2), 16) / 255).map((c) => c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
const contrast = (a, b) => { const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x); return (hi + 0.05) / (lo + 0.05); };
const colourVars = (block) => Object.fromEntries([...block.matchAll(/--([a-z-]+):\s*(#[0-9a-fA-F]{6})\s*;/g)].map((m) => [m[1], m[2]]));

test("colours: every text colour on every background it is drawn on has a contrast of at least 4.5:1, light and dark", () => {
  const css = /<style>([\s\S]*?)<\/style>/.exec(html)[1];
  const light = colourVars(/:root \{([^}]*)\}/.exec(css)[1]);
  const dark = colourVars(/@media \(prefers-color-scheme: dark\) \{\s*:root \{([^}]*)\}/.exec(css)[1]);
  const names = Object.keys(light);
  assert.ok(names.length >= 12 && JSON.stringify(Object.keys(dark)) === JSON.stringify(names), "both schemes define the same variables");
  const PAIRS = [["text", "bg"], ["text", "card"], ["muted", "bg"], ["muted", "card"], ["text", "accent-soft"], ["muted", "accent-soft"],
    ["accent-text", "card"], ["accent-text", "bg"], ["accent-text", "accent-soft"], ["on-accent", "accent"], ["on-danger", "danger"], ["danger", "card"],
    ["danger", "danger-soft"], ["text", "danger-soft"], ["muted", "danger-soft"], ["on-off", "off"]];
  for (const [scheme, vars] of [["light", light], ["dark", dark]]) {
    for (const [fg, bg] of PAIRS) {
      assert.ok(vars[fg] && vars[bg], `${scheme}: --${fg} or --${bg} is not defined`);
      assert.ok(contrast(vars[fg], vars[bg]) >= 4.5, `${scheme}: --${fg} ${vars[fg]} on --${bg} ${vars[bg]} is ${contrast(vars[fg], vars[bg]).toFixed(2)}:1`);
    }
  }
  assert.ok(Math.abs(contrast("#000000", "#ffffff") - 21) < 1e-9 && Math.abs(contrast("#777777", "#ffffff") - 4.48) < 0.01, "the ratio is the WCAG formula");
});

// ---- what the page allows (gates, allowedActions, blockedBy, leaveWarning, nextStep: pure functions of the state)
const baseState = (patch = {}) => ({serialSupported: true, folderSupported: true, link: "none", busy: null, afterCommit: false, backup: "none",
  unfreeze: false, bootConfirmed: false, files: {}, upp: null, unit: null, status: null, progress: null, message: null, error: null, written: [],
  fileProblems: {write: null, boot: null}, ...patch});
const FILE = {name: "x.bin", length: 100};
const ready = (patch = {}) => baseState({link: "connected", backup: "proven", ...patch});

test("allowed actions: no write before a proven backup, in every state of the backup", () => {
  const files = {app: FILE};
  assert.equal(RL.allowedActions(ready({files})).write, true);
  for (const backup of ["none", "saved", "stale"]) {
    const s = ready({files, backup});
    assert.equal(RL.allowedActions(s).write, false, backup);
    assert.equal(RL.blockedBy(s, "write"), RL.BACKUP_SENTENCE[backup]);
    plain(RL.blockedBy(s, "write"));
  }
  assert.equal(RL.allowedActions(ready({files, link: "lost", backup: "none"})).write, false);
  assert.ok(RL.blockedBy(ready({files, link: "lost"}), "write").includes("link to the scope is lost"));
  assert.ok(RL.blockedBy(ready({link: "none"}), "write").includes("not connected"));
  assert.equal(RL.blockedBy(ready(), "write"), "Choose the files to write first.");
});

test("allowed actions: no bootloader write without its confirmation; slot B only with its switch", () => {
  const boot = ready({files: {boot: FILE}});
  assert.equal(RL.allowedActions(boot).boot, false);
  assert.ok(RL.blockedBy(boot, "boot").includes("risk of writing the bootloader"));
  assert.equal(RL.allowedActions({...boot, bootConfirmed: true}).boot, true);
  assert.equal(RL.allowedActions({...boot, bootConfirmed: true, backup: "stale"}).boot, false);
  assert.equal(RL.allowedActions({...boot, bootConfirmed: true, files: {}}).boot, false);
  const slotB = ready({files: {fpga_b: FILE}});
  assert.equal(RL.allowedActions(slotB).write, false);
  assert.equal(RL.blockedBy(slotB, "write"), "FPGA slot B is the frozen fallback: it is written only when its switch is on.");
  assert.equal(RL.allowedActions({...slotB, unfreeze: true}).write, true);
  const problem = ready({files: {app: FILE}, fileProblems: {write: "The file is no good.", boot: null}});
  assert.equal(RL.blockedBy(problem, "write"), "The file is no good.");
  for (const s of [boot, slotB, problem, baseState(), ready({files: {app: FILE}})]) {
    for (const action of Object.keys(RL.gates(s))) {
      const why = RL.blockedBy(s, action);
      assert.equal(why === null, RL.allowedActions(s)[action], action);
      if (why !== null) plain(why);
    }
  }
  assert.throws(() => RL.blockedBy(baseState(), "format"), /no such action/);
});

test("allowed actions: connecting, the folder and a running step", () => {
  assert.equal(RL.allowedActions(baseState()).connect, true);
  assert.equal(RL.allowedActions(baseState({link: "lost"})).connect, true);
  assert.equal(RL.allowedActions(ready()).connect, false);
  assert.equal(RL.blockedBy(baseState({serialSupported: false}), "connect"), RL.NO_SERIAL);
  const noFolder = ready({folderSupported: false});
  assert.equal(RL.allowedActions(noFolder).backupFolder, false);
  assert.equal(RL.allowedActions(noFolder).backupDownload, true);
  assert.equal(RL.allowedActions(noFolder).loadFolder, false);
  const busy = ready({busy: "write", files: {app: FILE}});
  for (const [action, allowed] of Object.entries(RL.allowedActions(busy))) assert.equal(allowed, false, `${action} while a step runs`);
  assert.equal(RL.blockedBy(busy, "write"), "Another step is still running: wait until it has finished.");
  assert.equal(RL.allowedActions(baseState()).chooseFile, true);
  assert.equal(RL.allowedActions(baseState()).backupFolder, false);
});

test("leave warning: a write, the bootloader write and the time after COMMIT; nothing else", () => {
  assert.equal(RL.leaveWarning(baseState()), null);
  assert.equal(RL.leaveWarning(ready({busy: "backupFolder"})), null);
  assert.ok(plain(RL.leaveWarning(ready({busy: "write"}))).includes("unfinished"));
  assert.ok(plain(RL.leaveWarning(ready({busy: "boot"}))).includes("bootloader"));
  assert.ok(plain(RL.leaveWarning(ready({afterCommit: true, link: "lost"}))).includes("unable to start"));
});

test("next step: one plain sentence for every state of the page, in the order of the work", () => {
  const next = (patch) => RL.nextStep(baseState(patch));
  assert.equal(next({serialSupported: false}).id, "unsupported");
  assert.equal(next({busy: "write", link: "connected"}).id, "wait");
  assert.equal(next({afterCommit: true, busy: "boot", link: "connected"}).id, "wait");
  assert.equal(next({afterCommit: true, link: "lost"}).id, "connect");
  assert.ok(next({afterCommit: true, link: "lost"}).text.includes("do not switch the unit off") || next({afterCommit: true, link: "lost"}).text.includes("Do not switch the unit off"));
  assert.equal(next({}).id, "connect");
  assert.ok(next({link: "lost"}).text.includes("link to the scope is lost"));
  const on = {link: "connected"};
  assert.equal(next({...on}).id, "backup");
  assert.equal(next({...on, backup: "saved"}).id, "loadFiles");
  assert.equal(next({...on, backup: "stale"}).id, "backup");
  assert.equal(next({...on, backup: "proven"}).id, "chooseFiles");
  assert.equal(next({...on, backup: "proven", files: {fpga_b: FILE}}).id, "switch");
  assert.equal(next({...on, backup: "proven", files: {app: FILE}, fileProblems: {write: "Bad file.", boot: null}}).id, "fixFiles");
  assert.equal(next({...on, backup: "proven", files: {app: FILE}}).id, "write");
  assert.equal(next({...on, backup: "proven", files: {boot: FILE}}).id, "confirmBoot");
  assert.equal(next({...on, backup: "proven", files: {boot: FILE}, bootConfirmed: true}).id, "boot");
  assert.equal(next({...on, backup: "stale", written: [{area: "app"}]}).id, "done");
  assert.equal(next({backup: "stale", written: [{area: "boot"}]}).id, "done");
  for (const s of [{}, {link: "lost"}, on, {...on, backup: "saved"}, {...on, backup: "proven", files: {boot: FILE}}]) plain(next(s).text);
});

// ---- the Controller over the Rig (WebSerialPort, streams, virtual clock) against the engine
const fileOf = (name, bytes) => ({name, arrayBuffer: async () => Uint8Array.from(bytes).buffer});
const unreadable = (name) => ({name, arrayBuffer: async () => { throw new DOMException("The requested file could not be read.", "NotReadableError"); }});

function controllerOn(rig, options = {}) {
  const downloads = [], watch = {warnings: new Set(), commit: [], busy: new Set()};
  const c = new RL.Controller({serial: rig.serial, clock: rig.clock, folderSupported: true, download: (name, data) => downloads.push([name, data]),
    date: DATE, pin: PAGE_PIN, onChange: (s) => {
      const warning = RL.leaveWarning(s);
      if (warning) watch.warnings.add(warning);
      if (s.busy) watch.busy.add(s.busy);
      if (watch.commit[watch.commit.length - 1] !== s.afterCommit) watch.commit.push(s.afterCommit);
    }, ...options});
  return Object.assign(c, {downloads, watch});
}

const ok = (result) => { assert.equal(result.ok, true, `expected ok: ${result.text}`); return result; };
const blockedWith = (result, ...words) => {
  assert.deepEqual([result.ok, result.blocked], [false, true]);
  plain(result.text);
  for (const word of words) assert.ok(result.text.includes(word), `${word} is not in: ${result.text}`);
};

// A page connected to a fresh unit.
async function connectedPage(options = {}) {
  const rig = await newUnit(), c = controllerOn(rig, options);
  ok(await rig.run(c.connect()));
  return {rig, c};
}

// ... and with its backup taken into a folder, read back, shown to the loader.
async function provenPage(options = {}) {
  const {rig, c} = await connectedPage(options), dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(c.state.backup, "proven");
  return {rig, c, dir};
}

// What the unit was asked: the counts of every kind of request, and the bytes sent over the port.
const asked = async (rig) => ({executed: await unit.query("executed"), sent: rig.written.length, programmed: await unit.query("programmed")});

test("controller: connecting reads the state of the unit; no port offered is one sentence and the state stays as it was", async () => {
  const rig = await newUnit(), c = controllerOn(rig);
  assert.equal(c.state.link, "none");
  rig.serial.offered = false;
  const failed = await rig.run(c.connect());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("The loader is not running"));
  assert.deepEqual([c.state.link, c.state.busy, c.state.backup], ["none", null, "none"]);
  same(Object.keys(c.state.error), ["text", "now", "todo"]);
  assert.equal(c.state.error.todo, RL.nextStep(c.state).text);
  rig.serial.offered = true;
  ok(await rig.run(c.connect()));
  assert.equal(c.state.link, "connected");
  assert.equal(c.state.error, null);
  assert.equal(c.state.unit.chipId, RL.hex8(c.session.hello.chipId));
  assert.ok(c.state.unit.areas.some((a) => a.name === "app" && a.label === "the app"));
  assert.equal(c.state.status.phase, (await unit.query("executed")).STATUS ? c.state.status.phase : -1);
  blockedWith(await rig.run(c.connect()), "connected already");
  const noSerial = new RL.Controller({serial: undefined, clock: rig.clock, folderSupported: false, download() {}});
  assert.deepEqual(noSerial.state.serialSupported, false);
  blockedWith(await noSerial.connect(), "cannot use a serial port");
});

test("controller: no write before a proven backup; a saved backup is proven only by the saved files chosen again", async () => {
  const {rig, c} = await connectedPage(), image = appBlob(3000, 41);
  ok(await c.chooseFile("app", fileOf("app.bin", image)));
  const before = await asked(rig);
  blockedWith(await c.write(), "Nothing is written before a backup");
  assert.deepEqual(await asked(rig), before);
  ok(await rig.run(c.backupDownload()));
  assert.equal(c.state.backup, "saved");
  assert.deepEqual(c.downloads.map(([name]) => name), [...RL.TOOL.BACKUP_FILES.map(([name]) => name), "manifest.json"]);
  blockedWith(await c.write(), "not compared with the unit yet");
  assert.equal((await unit.query("executed")).PROOF, undefined);
  const saved = c.downloads.map(([name, data]) => fileOf(name, data)), wrong = saved.map((f) => f.name === "drive.bin" ? fileOf(f.name, blob(10)) : f);
  assert.equal((await rig.run(c.loadFiles(wrong))).ok, false);
  assert.ok(c.state.error.text.includes("damaged"), c.state.error.text);
  assert.equal(c.state.backup, "saved");
  ok(await rig.run(c.loadFiles(saved)));
  assert.equal(c.state.backup, "proven");
  assert.equal((await unit.query("executed")).PROOF, 1);
  ok(await rig.run(c.write()));
  assert.equal(await bytesOf("app", 0, 3000), hex(image));
  const none = await newUnit(), other = controllerOn(none);
  ok(await none.run(other.connect()));
  await other.chooseFile("app", fileOf("app.bin", image));
  blockedWith(await other.write(), "Nothing is written before a backup");
});

test("controller: a backup of another unit or a folder with no manifest is never shown to the loader as proof", async () => {
  const {rig, c, dir} = await provenPage();
  const emptied = new MemDir();
  assert.equal((await rig.run(c.loadFolder(emptied))).ok, false);
  assert.ok(c.state.error.text.includes("No finished backup"));
  assert.equal(c.state.backup, "proven");
  assert.equal((await unit.query("executed")).PROOF, 1);
  const manifest = JSON.parse(new TextDecoder().decode(dir.files.get("manifest.json")));
  manifest.chip_id = "00000000";
  const foreign = new MemDir();
  for (const [name, data] of dir.files) foreign.files.set(name, name === "manifest.json" ? new TextEncoder().encode(JSON.stringify(manifest)) : data);
  assert.equal((await rig.run(c.loadFolder(foreign))).ok, false);
  assert.ok(c.state.error.text.includes("another unit"));
  assert.equal((await unit.query("executed")).PROOF, 1);
  ok(await rig.run(c.loadFolder(dir)));
  assert.equal((await unit.query("executed")).PROOF, 2);
});

test("controller: no bootloader write without its confirmation; the confirmation is used up by one try", async () => {
  const {rig, c} = await provenPage(), image = bootBlob(4000, 42);
  ok(await c.chooseFile("boot", fileOf("boot.bin", image)));
  const before = await asked(rig);
  blockedWith(await c.boot(), "risk of writing the bootloader");
  assert.deepEqual(await asked(rig), before);
  ok(c.setBootConfirmed(true));
  assert.equal(c.state.bootConfirmed, true);
  ok(c.removeFile("boot"));
  assert.equal(c.state.bootConfirmed, false);
  ok(await c.chooseFile("boot", fileOf("boot.bin", image)));
  assert.equal(c.state.bootConfirmed, false, "a new file needs a new confirmation");
  ok(c.setBootConfirmed(true));
  ok(await rig.run(c.boot()));
  assert.equal(await bytesOf("boot", 0, 4000), hex(image));
  assert.equal((await unit.query("executed")).COMMIT, 1);
  assert.deepEqual([c.state.bootConfirmed, c.state.backup, c.state.link, c.state.afterCommit, c.state.files], [false, "stale", "none", false, {}]);
  assert.equal(c.state.written[0].area, "boot");
  assert.ok(c.state.message.includes("confirmed"));
  assert.ok([...c.watch.warnings].every((w) => w.includes("bootloader")) && c.watch.warnings.size === 1);
  same(c.watch.commit, [false, true, false]);
  assert.equal(RL.nextStep(c.state).id, "done");
});

test("controller: a bootloader write that leaves the loader unfinished keeps the link and says so; silence after COMMIT keeps the warning", async () => {
  const {rig, c} = await provenPage(), image = bootBlob(5000, 43);
  await c.chooseFile("boot", fileOf("boot.bin", image)); c.setBootConfirmed(true);
  await unit.call({op: "model", set: {commit_fault: true}});
  const failed = await rig.run(c.boot());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("unfinished") && failed.text.includes("do not restart"));
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.bootConfirmed, c.state.backup], ["connected", true, false, "proven"]);
  assert.ok(c.state.files.boot, "the file stays chosen for the second try");
  assert.equal(RL.nextStep(c.state).id, "confirmBoot");
  await unit.call({op: "model", set: {commit_fault: false}});
  c.setBootConfirmed(true);
  ok(await rig.run(c.boot()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  const second = await provenPage();
  await second.c.chooseFile("boot", fileOf("boot.bin", image)); second.c.setBootConfirmed(true);
  await unit.call({op: "model", set: {hang_after_commit: true}});
  const silent = await second.rig.run(second.c.boot());
  assert.equal(silent.ok, false);
  assert.ok(silent.text.includes("not known"));
  assert.deepEqual([second.c.state.link, second.c.state.afterCommit, second.c.state.backup], ["lost", true, "none"]);
  assert.ok(RL.leaveWarning(second.c.state).includes("unable to start"));
  assert.ok(second.c.state.error.now.includes("still be writing the bootloader"));
  assert.equal(RL.nextStep(second.c.state).id, "connect");
});

// ---- RL-D10C in the page: COMMIT is never repeated in a new session, a lost link from COMMIT on goes one way, every WRITE piece has the erase deadline
const COMMIT_WORDS = ["CRC-32 of the bootloader", "do not restart the unit or switch it off"];
async function bootPage(size, seed) {
  const page = await provenPage(), image = bootBlob(size, seed);
  ok(await page.c.chooseFile("boot", fileOf("boot.bin", image)));
  ok(page.c.setBootConfirmed(true));
  return {...page, image};
}

test("controller boot: the confirmation reply is lost, the loader writes and lives: HELLO without a proof, the checks, the restart; COMMIT once (tool: test_commit_reply_lost_loader_writes_and_lives)", async () => {
  const {rig, c, image} = await bootPage(5000, 21);
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  const t0 = rig.clock.t;
  const done = ok(await rig.run(c.boot()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(c.state.message.includes("confirmed") && c.state.message.includes(crcHex(image)));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.PROOF, executed.HELLO, executed.RESET], [1, 1, 2, 1]);
  assert.ok(rig.clock.t - t0 >= 4.0, "the page waited for the write of the loader");
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.backup], ["none", false, "stale"]);
  same(c.watch.commit, [false, true, false]);
  assert.ok(done);
});

test("controller boot: the link is cut at the confirmation before the loader took it: no second confirmation in a new session, one way back (Connect), the warning stays (tool: test_commit_cut_before_the_loader_took_it)", async () => {
  const {rig, c, image} = await bootPage(5000, 22);
  const before = await bytesOf("boot", 0, 5000);
  await unit.fault("cut_at_request_of", {kind: "COMMIT"});
  const failed = await rig.run(c.boot());
  assert.equal(failed.ok, false);
  plain(failed.text);
  for (const word of COMMIT_WORDS) assert.ok(failed.text.includes(word), `${word} in ${failed.text}`);
  let executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT || 0, executed.RESET || 0, executed.PROOF], [0, 0, 1], "no second COMMIT, no proof in the new session");
  assert.equal(await bytesOf("boot", 0, 5000), before);
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.backup], ["connected", true, "none"], "the new session has no proof");
  assert.ok(c.state.error.now.includes("Do not switch the unit off"));
  assert.ok(RL.leaveWarning(c.state).includes("unable to start"));
  await unit.fault("no_kind_faults");
  // reading the state again: the CRC-32 of the bootloader is compared with the file before anything else; the warning stays until it is equal
  const again = await rig.run(c.readState());
  assert.equal(again.ok, false);
  for (const word of COMMIT_WORDS) assert.ok(again.text.includes(word), `${word} in ${again.text}`);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["connected", true]);
  executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT || 0, executed.RESET || 0], [0, 0]);
  const step = RL.nextStep(c.state);
  assert.equal(step.id, "backup");
  assert.ok(step.text.includes("not the file's") && step.text.includes("write the bootloader again"), step.text);
  assert.ok(c.state.files.boot, "the file is still chosen");
  blockedWith(await c.write(), "not finished");
  assert.ok(RL.leaveWarning(c.state));
  // the next step is the one named: a new backup, the confirmation, the bootloader again
  const dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(RL.nextStep(c.state).id, "confirmBoot");
  ok(c.setBootConfirmed(true));
  assert.equal(RL.nextStep(c.state).id, "boot");
  ok(await rig.run(c.boot()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.equal((await unit.query("executed")).COMMIT, 1);
  assert.deepEqual([c.state.afterCommit, c.state.link], [false, "none"]);
});

test("controller boot: the loader restarts in the write: unfinished is 0, only the CRC-32 of the bootloader tells; no restart, COMMIT once, no proof in the new session (tool: test_commit_loader_restarts_during_the_write)", async () => {
  const {rig, c, image} = await bootPage(5000, 23);
  await unit.call({op: "model", set: {restart_in_commit: true}});
  const failed = await rig.run(c.boot());
  assert.equal(failed.ok, false);
  plain(failed.text);
  for (const word of [...COMMIT_WORDS, "half written"]) assert.ok(failed.text.includes(word), `${word} in ${failed.text}`);
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.RESET || 0, executed.PROOF], [1, 0, 1]);
  assert.deepEqual(await unit.query("unfinished"), []);
  assert.equal(c.state.unit.unfinished.length, 0, "the loader says nothing is unfinished");
  assert.deepEqual([c.state.link, c.state.afterCommit], ["connected", true]);
  assert.notEqual(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(c.state.error.now.includes("not the file's"));
  assert.equal(RL.nextStep(c.state).id, "backup");
  // reading the state does not forget it
  await rig.run(c.readState());
  assert.equal(c.state.afterCommit, true);
  assert.ok(RL.leaveWarning(c.state));
  // press Connect on a lost link: the same check, the same answer
  c.state.link = "lost"; await c.closePort();
  const again = await rig.run(c.connect());
  assert.equal(again.ok, false);
  assert.ok(again.text.includes("half written") && c.state.afterCommit && c.state.link === "connected");
});

test("controller boot: no answer on the way back, then Connect finds the bootloader written: the CRC-32 equals the file's, the unit is restarted, the warning ends there", async () => {
  const {rig, c, image} = await bootPage(5000, 26);
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  await unit.fault("reopen_fails", {value: true});
  const failed = await rig.run(c.boot());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("not known") && failed.text.includes("Do not restart the unit or switch it off"), failed.text);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["lost", true]);
  assert.equal(RL.nextStep(c.state).id, "connect");
  await unit.fault("reopen_fails", {value: false});
  await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.RESET], [1, 1]);
  assert.deepEqual([c.state.afterCommit, c.state.link, c.state.files], [false, "none", {}]);
  assert.ok(c.state.message.includes("confirmed") && c.state.written[0].area === "boot");
  assert.equal(RL.nextStep(c.state).id, "done");
});

test("controller boot: a refused restart after the CRC-32 was confirmed says the bootloader IS written (tool: test_commit_then_reset_refused_is_written)", async () => {
  const {rig, c, image} = await bootPage(5000, 25);
  const ask = RL.Session.prototype.ask;
  RL.Session.prototype.ask = function (kind, ...rest) { return kind === "RESET" ? Promise.reject(new RL.Refused(2, RL.KINDS.RESET, 0)) : ask.call(this, kind, ...rest); };
  try { ok(await rig.run(c.boot())); } finally { RL.Session.prototype.ask = ask; }
  assert.ok(c.state.message.includes("is confirmed") && c.state.message.includes("switch it off and on") && !c.state.message.includes("not known"));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.deepEqual([c.state.afterCommit, c.state.link], [false, "none"]);
});

test("controller write: every WRITE piece may erase for the time of one erase unit, no lost link, no second connect (tool: test_every_write_piece_may_erase_for_a_set_time)", async () => {
  const {rig, c} = await provenPage(), image = fpgaBlob(70000, 24);
  await unit.call({op: "model", set: {first_erase_s: 20.0}});
  assert.ok(RL.replyDeadlineS(0, 65536) > 20.0 && 20.0 > RL.replyDeadlineS());
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", image)));
  ok(await rig.run(c.write()));
  assert.equal(await bytesOf("fpga_a", 0, 70000), hex(image));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.HELLO, executed.PROOF], [1, 1]);
  assert.equal(c.state.link, "connected");
});

test("controller: slot B only with its switch, and one slot-B file blocks the whole write", async () => {
  const {rig, c} = await provenPage(), slotB = fpgaBlob(20000, 44), app = appBlob(3000, 45);
  await c.chooseFile("fpga_b", fileOf("b.bin", slotB)); await c.chooseFile("app", fileOf("app.bin", app));
  const before = await asked(rig);
  blockedWith(await c.write(), "frozen fallback", "switch");
  assert.deepEqual(await asked(rig), before);
  ok(c.setUnfreeze(true));
  ok(await rig.run(c.write()));
  assert.equal(await bytesOf("fpga_b", 0, 20000), hex(slotB));
  assert.equal(await bytesOf("app", 0, 3000), hex(app));
  assert.deepEqual(c.state.written.map((w) => w.area), ["fpga_b", "app"]);
});

test("controller: a double click sends once, a blocked action sends nothing", async () => {
  const {rig, c} = await provenPage(), image = fpgaBlob(150000, 46);
  await c.chooseFile("fpga_a", fileOf("a.bin", image));
  const first = c.write();
  assert.equal(c.state.busy, "write", "busy is set before the first await");
  const second = c.write(), third = c.backupFolder(new MemDir()), fourth = c.chooseFile("app", fileOf("app.bin", blob(10)));
  for (const click of [await second, await third, await fourth]) blockedWith(click, "still running");
  assert.equal(c.state.error, null);
  ok(await rig.run(first));
  assert.equal(c.state.busy, null);
  assert.equal((await unit.query("executed")).PROOF, 1);
  same(await unit.query("programmed"), [["fpga_a", 65536], ["fpga_a", 131072], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  assert.ok(c.watch.warnings.size === 1 && [...c.watch.warnings][0].includes("unfinished"));
  const idle = await asked(rig);
  blockedWith(await c.write(), "Choose the files to write first");
  const cold = controllerOn(rig), sentBefore = rig.written.length;
  for (const call of [() => cold.readState(), () => cold.backupFolder(new MemDir()), () => cold.backupDownload(), () => cold.write(), () => cold.boot()]) {
    blockedWith(await call(), "not connected");
  }
  assert.equal(rig.written.length, sentBefore);
  assert.deepEqual(await asked(rig), idle);
});

test("controller: after an app write the old backup is stale, after a slot write it is not", async () => {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("drive", fileOf("d.bin", blob(5000, 47))));
  ok(await rig.run(c.write()));
  assert.equal(c.state.backup, "proven");
  await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(70000, 48))); await c.chooseFile("app", fileOf("app.bin", appBlob(3000, 49)));
  ok(await rig.run(c.write()));
  assert.equal(c.state.backup, "stale");
  assert.equal(c.state.link, "connected");
  assert.deepEqual(c.state.written.map((w) => w.area), ["fpga_a", "app"]);
  assert.deepEqual(c.state.files, {});
  assert.ok(c.state.message.startsWith("Written, read back and found equal"));
  await c.chooseFile("drive", fileOf("d.bin", blob(100, 50)));
  blockedWith(await c.write(), "no longer shows the unit");
  assert.equal(RL.nextStep(c.state).id, "backup");
  const dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(c.state.backup, "proven");
  ok(await rig.run(c.write()));
});

test("controller: a lost link takes the backup proof away; the same step goes on after a new proof", async () => {
  const {rig, c, dir} = await provenPage(), image = fpgaBlob(150000, 51);
  await c.chooseFile("fpga_a", fileOf("a.bin", image));
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  const failed = await rig.run(c.write());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("link to the loader was lost") && failed.text.includes("same step again"));
  assert.deepEqual([c.state.link, c.state.backup, c.state.busy, c.state.unit], ["lost", "none", null, null]);
  assert.ok(c.state.files.fpga_a, "the file stays chosen");
  assert.ok(c.state.error.now.includes("link to the scope is lost") && c.state.error.todo.includes("link to the scope is lost"));
  const before = await asked(rig);
  blockedWith(await c.write(), "link to the scope is lost");
  assert.deepEqual(await asked(rig), before);
  await unit.fault("no_hook"); await unit.fault("reopen_fails", {value: false});
  ok(await rig.run(c.connect()));
  same(c.state.unit.unfinished, ["fpga_a"]);
  assert.equal(c.state.backup, "none");
  blockedWith(await c.write(), "Nothing is written before a backup");
  ok(await rig.run(c.loadFolder(dir)));
  ok(await rig.run(c.write()));
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
});

test("controller: an update file brings its app and its image, a file of its own for the same area is refused (both given), either order", async () => {
  const {c} = await connectedPage(), upp = UPP_GOOD(), own = fileOf("own.bin", blob(500, 52));
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.deepEqual(c.state.upp, {name: "REOWON.UPP", areas: ["app", "fpga_a"]});
  assert.deepEqual(Object.keys(c.state.files), ["app", "fpga_a"]);
  const refused = await c.chooseFile("app", own);
  assert.equal(refused.ok, false);
  for (const word of ["REOWON.UPP", "own.bin", "both given for the app"]) assert.ok(refused.text.includes(word), refused.text);
  plain(refused.text);
  assert.ok(c.state.error.text === refused.text);
  assert.equal((await c.chooseFile("fpga_a", own)).ok, false);
  ok(await c.chooseFile("drive", own));
  ok(c.removeFile("app"));
  assert.deepEqual([c.state.upp, c.state.files.drive.name], [null, "own.bin"]);
  assert.deepEqual(Object.keys(c.state.files), ["drive"]);
  ok(await c.chooseFile("app", own));
  const second = await c.chooseUpdateFile(fileOf("REOWON.UPP", upp));
  assert.equal(second.ok, false);
  assert.ok(second.text.includes("both given for the app"));
  assert.equal(c.state.files.app.name, "own.bin");
  const only = unhex(ORACLE.upp_cases.find((x) => x.name === "app only").hex);
  ok(c.removeFile("app"));
  ok(await c.chooseUpdateFile(fileOf("app.upp", only)));
  assert.deepEqual(c.state.upp.areas, ["app"]);
  ok(await c.chooseFile("fpga_a", own));
});

test("controller: an unreadable file, a file that is no update file, a damaged update file and a read-only area are refused with one sentence and nothing chosen", async () => {
  const {c} = await connectedPage();
  let r = await c.chooseFile("app", unreadable("gone.bin"));
  assert.equal(r.ok, false);
  assert.ok(r.text.includes("gone.bin cannot be read") && r.text.includes("could not be read"), r.text);
  plain(r.text);
  assert.equal(c.state.busy, null);
  r = await c.chooseUpdateFile(unreadable("gone.upp"));
  assert.ok(r.text.includes("gone.upp cannot be read"));
  r = await c.chooseUpdateFile(fileOf("plain.bin", blob(100, 53)));
  assert.ok(r.text.includes("plain.bin is no update file"), r.text);
  const damaged = Uint8Array.from(UPP_GOOD()); damaged[damaged.length - 1] ^= 1;
  r = await c.chooseUpdateFile(fileOf("bad.upp", damaged));
  assert.ok(r.text.includes("no good update file (the checksum of an image is wrong)") && plain(r.text));
  r = await c.chooseFile("app", fileOf("bad.upp", damaged));
  assert.ok(r.text.includes("no good update file"));
  r = await c.chooseFile("internal", fileOf("i.bin", blob(10)));
  assert.ok(r.text.includes("the internal flash") && r.text.includes("read only") && plain(r.text));
  r = await c.chooseFile("boot", fileOf("REOWON.UPP", UPP_GOOD()));
  assert.ok(r.text.includes("nothing for the bootloader"), r.text);
  assert.deepEqual([c.state.files, c.state.upp], [{}, null]);
});

test("controller: an app linked for another address is judged when the unit is known, before any proof, and blocks the write", async () => {
  const rig = await newUnit(), c = controllerOn(rig), upp = Uint8Array.from(UPP_GOOD());
  new DataView(upp.buffer).setUint32(32, 0x08010000, true);
  new DataView(upp.buffer).setUint32(RL.UPP.FIELDS, RL.crc32(upp.subarray(0, RL.UPP.FIELDS)), true);
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.deepEqual(c.state.fileProblems, {write: null, boot: null}, "the unit is not known yet");
  ok(await rig.run(c.connect()));
  const start = c.session.hello.row("app").start;
  assert.ok(start !== 0x08010000);
  const problem = c.state.fileProblems.write;
  for (const word of ["REOWON.UPP is linked for the address 0x08010000", `starts at 0x${RL.hex8(start)}`]) assert.ok(problem.includes(word), problem);
  plain(problem);
  assert.equal(RL.nextStep(c.state).id, "backup");
  assert.equal((await unit.query("executed")).PROOF, undefined, "said before the loader was shown a backup");
  ok(await rig.run(c.backupFolder(new MemDir())));
  assert.equal(RL.nextStep(c.state).id, "fixFiles");
  const before = await asked(rig);
  blockedWith(await c.write(), "linked for the address");
  assert.deepEqual(await asked(rig), before);
  ok(c.removeFile("app"));
  assert.equal(c.state.fileProblems.write, null);
  const fits = Uint8Array.from(UPP_GOOD());
  assert.equal(RL.sourceBytes("REOWON.UPP", fits, "app").loadAddress, start);
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", fits)));
  assert.equal(c.state.fileProblems.write, null);
  assert.equal(RL.nextStep(c.state).id, "write");
});

test("controller: files that do not fit or are empty are judged at choosing, the plan is checked before the first byte is sent", async () => {
  const {rig, c} = await provenPage();
  await c.chooseFile("app", fileOf("big.bin", new Uint8Array(c.session.hello.row("app").length + 1)));
  assert.ok(c.state.fileProblems.write.includes("do not fit the app"), c.state.fileProblems.write);
  await c.chooseFile("drive", fileOf("d.bin", blob(100, 54)));
  const before = await asked(rig);
  blockedWith(await c.write(), "do not fit the app");
  assert.deepEqual(await asked(rig), before);
  ok(c.removeFile("app"));
  await c.chooseFile("app", fileOf("empty.bin", new Uint8Array(0)));
  assert.ok(c.state.fileProblems.write.includes("is empty"));
  assert.equal((await unit.query("programmed")).length, 0);
  ok(c.removeFile("app"));
  assert.equal(c.state.fileProblems.write, null);
  assert.deepEqual(c.buildPlan().map((p) => p.area), ["drive"]);
});

test("controller: the update order is the tool's whatever the order of choosing, the bootloader is never part of it", async () => {
  const {rig, c} = await provenPage();
  const images = {app: appBlob(3000, 55), drive: blob(5000, 56), fpga_a: fpgaBlob(70000, 57), fpga_b: fpgaBlob(20000, 58)};
  for (const area of ["app", "drive", "fpga_b", "fpga_a"]) await c.chooseFile(area, fileOf(`${area}.bin`, images[area]));
  await c.chooseFile("boot", fileOf("boot.bin", bootBlob(4000, 59)));
  ok(c.setUnfreeze(true));
  assert.deepEqual(c.buildPlan().map((p) => p.area), RL.TOOL.UPDATE_ORDER.filter((a) => a !== "boot"));
  assert.deepEqual(RL.WRITE_AREAS, ["fpga_b", "fpga_a", "drive", "app"]);
  ok(await rig.run(c.write()));
  assert.deepEqual([...new Set((await unit.query("programmed")).map(([area]) => area))], ["fpga_b", "fpga_a", "drive", "app"]);
  assert.deepEqual(c.state.written.map((w) => w.area), ["fpga_b", "fpga_a", "drive", "app"]);
  assert.equal((await unit.query("executed")).PROOF, 1);
  assert.equal((await unit.query("executed")).COMMIT, undefined);
  assert.deepEqual(Object.keys(c.state.files), ["boot"]);
  for (const area of ["fpga_b", "fpga_a", "drive", "app"]) assert.equal(await bytesOf(area, 0, images[area].length), hex(images[area]));
});

// ---- Session.stream: a BadOffset of the loader moves the stream to the offset the loader expects (ramloader.py Session.stream)
// A loader that keeps one stream of one request kind. Its rules are those of LoaderModel.piece (ramloader_model.py): `expected` is the length of what
// it holds, an offset that is neither expected nor 0 is refused with BadOffset(expected), offset 0 starts the stream again; its replies
// are pack("<IB", held, finished) (LoaderModel.piece) and the refusal frame is ERROR_KIND with (reason, request kind, detail).
class StreamLoader {
  constructor(total) { this.held = []; this.total = total; this.requests = []; this.script = {}; this.t = 0; this.out = []; this.reader = new RL.FrameReader(); }
  now() { return this.t; }
  async sleep(seconds) { this.t += seconds; }
  async send(bytes) {
    for (const frame of this.reader.feed(bytes)) this.answer(frame);
  }
  async receive(ms) { const data = this.out.splice(0).flatMap((f) => [...f]); if (!data.length) this.t += ms / 1000; return Uint8Array.from(data); }
  reply(frame, payload) { this.out.push(RL.encode(frame.kind | RL.WIRE.REPLY_FLAG, frame.seq, payload)); }
  refuse(frame, reason, detail) {
    const payload = new Uint8Array(6), v = new DataView(payload.buffer);
    v.setUint8(0, Object.keys(RL.REASONS).find((k) => RL.REASONS[k] === reason)); v.setUint8(1, frame.kind); v.setUint32(2, detail, true);
    this.out.push(RL.encode(RL.WIRE.ERROR_KIND, frame.seq, payload));
  }
  answer(frame) {
    const v = new DataView(frame.payload.buffer, frame.payload.byteOffset), offset = v.getUint32(6, true), piece = frame.payload.subarray(18);
    this.requests.push(offset);
    const hook = this.script[this.requests.length];
    if (hook) hook(this);
    if (offset !== this.held.length && offset !== 0) return this.refuse(frame, "BadOffset", this.held.length);
    if (offset === 0) this.held = [];
    this.held.push(...piece);
    const payload = new Uint8Array(5);
    new DataView(payload.buffer).setUint32(0, this.held.length, true);
    payload[4] = this.held.length === this.total ? 1 : 0;
    this.reply(frame, payload);
  }
}

async function streamThrough(script, size = 5 * PIECE + 100) {
  const data = blob(size, 60), loader = new StreamLoader(size), events = [];
  loader.script = script(data);
  const session = new RL.Session(loader, loader, (e) => events.push(e.done), DATE);
  session.hello = {row: () => ({unitBytes: 4096})};
  const crc = await session.stream("CHECK", "app", 0, 0, data);
  return {crc, loader, events, data};
}

test("stream: the loader expects an earlier offset (it lost a piece): the page goes back to it, and in the end no byte is skipped or repeated", async () => {
  const {crc, loader, events, data} = await streamThrough(() => ({3: (l) => { l.held = l.held.slice(0, PIECE); }}));
  assert.equal(crc, RL.crc32(data));
  same(loader.requests, [0, PIECE, 2 * PIECE, PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE]);
  same(events, [PIECE, 2 * PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE, data.length]);
  assert.equal(hex(Uint8Array.from(loader.held)), hex(data));
});

test("stream: the loader is ahead of the page (it took a piece whose reply was lost): the page goes on at the loader's offset, the stream stays whole", async () => {
  const {crc, loader, events, data} = await streamThrough((all) => ({2: (l) => { l.held.push(...all.subarray(PIECE, 2 * PIECE)); }}));
  assert.equal(crc, RL.crc32(data));
  same(loader.requests, [0, PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE]);
  same(events, [PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE, data.length]);
  assert.equal(hex(Uint8Array.from(loader.held)), hex(data));
});

test("stream: a loader that keeps asking for another offset ends after three resyncs; an offset outside the data is not followed", async () => {
  const size = 3 * PIECE, stubbornLoader = new StreamLoader(size), session = new RL.Session(stubbornLoader, stubbornLoader, () => {}, DATE);
  session.hello = {row: () => ({unitBytes: 4096})};
  const stubborn = session.host;
  let tries = 0;
  stubborn.answer = function (frame) { tries++; this.refuse(frame, "BadOffset", PIECE); };
  const err = await raises(RL.Refused, () => session.stream("CHECK", "app", 0, 0, blob(size, 61)), "expected the next piece of data at offset");
  assert.equal(RL.REASONS[err.reason], "BadOffset");
  assert.equal(tries, 4, "the first request and three resyncs");
  const outsideLoader = new StreamLoader(size), outside = new RL.Session(outsideLoader, outsideLoader, () => {}, DATE);
  outside.hello = session.hello;
  outside.host.answer = function (frame) { this.refuse(frame, "BadOffset", size); };
  await raises(RL.Refused, () => outside.stream("CHECK", "app", 0, 0, blob(size, 62)), `offset ${size}`);
  assert.equal(outside.host.requests.length, 0);
});

//@GROUP-END
// ---- the pin of the loader image (the tool: ramloader_pin_test.py)
const pinWith = (fields) => JSON.stringify({...JSON.parse(ORACLE.image.pin), ...fields});
const PINNED = ORACLE.image.numbers;
const REFUSED_PINS = {
  "no pin": [null, "No loader image is pinned"], "wrong header CRC": [pinWith({header_crc: "00000001"}), "not the pinned one"],
  "wrong read-only CRC": [pinWith({read_only_crc: "00000001"}), "not the pinned one"], "wrong size": [pinWith({image_length: PINNED.image_length + 4}), "not the pinned one"],
  "wrong read-only size": [pinWith({read_only_length: PINNED.read_only_length - 4}), "not the pinned one"], "damaged pin": [ORACLE.image.damaged.cut, "damaged"],
};
const ONE_PIECE = (() => {
  const data = bootBlob(512, 81), crc = RL.crc32(data), piece = (area) => {
    const out = new Uint8Array(18 + data.length), v = new DataView(out.buffer);
    out[0] = area; v.setUint32(10, data.length, true); v.setUint32(14, crc, true); out.set(data, 18);
    return out;
  };
  const commit = new Uint8Array(8);
  new DataView(commit.buffer).setUint32(0, data.length, true); new DataView(commit.buffer).setUint32(4, crc, true);
  return {WRITE: piece(RL.AREAS.drive), BOOT: piece(RL.AREAS.boot), COMMIT: commit};
})();
const kindsSent = (rig) => rig.written.map((frame) => RL.KIND_NAMES[frame[4]]);

// A session over a WebSerialPort with the pin line `pin` on a fresh unit: what the page does with a scope.
async function pinSession(pin = PAGE_PIN) {
  const rig = await newUnit(), port = new RL.WebSerialPort(rig.serial, rig.clock, pin);
  await port.choose();
  await rig.run(port.open());
  const session = new RL.Session(port.transport, port, () => {}, DATE);
  await rig.run(session.connect());
  return {rig, session};
}

async function refusedRequests({rig, session}, kinds, word) {
  for (const kind of kinds) {
    await raises(RL.NotPinned, () => rig.run(session.ask(kind, ONE_PIECE[kind])), word, "nothing is written");
    const sent = kindsSent(rig);
    assert.ok(!sent.some((name) => RL.WRITE_KINDS.includes(name)), `${kind}: ${sent}`);
  }
}

test("pin: the same damaged lines as in the tool are refused, the right line names the image", () => {
  same(RL.parsePin(ORACLE.image.pin), ORACLE.image.numbers);
  for (const [name, text] of Object.entries(ORACLE.image.damaged)) {
    let error = null;
    try { RL.parsePin(text); } catch (err) { error = err; }
    assert.ok(error instanceof RL.NotPinned && plain(error.message).includes("damaged"), name);
  }
});

test("pin: no writing request leaves the page without the right pin; each leaves with it", async () => {
  for (const [name, [text, word]] of Object.entries(REFUSED_PINS)) {
    const page = await pinSession(text);
    await refusedRequests(page, RL.WRITE_KINDS, word);
    assert.equal(kindsSent(page.rig).includes("IMAGE"), !["no pin", "damaged pin"].includes(name), name);
  }
  for (const kind of RL.WRITE_KINDS) {
    const {rig, session} = await pinSession();
    try { await rig.run(session.ask(kind, ONE_PIECE[kind])); } catch (err) {        // the loader answers: no CHECK, no bootloader before
      assert.ok(err instanceof RL.Refused && ["NotChecked", "WrongPhase"].includes(RL.REASONS[err.reason]), `${kind}: ${err.message}`);
    }
    same(kindsSent(rig), ["HELLO", "IMAGE", kind]);
  }
});

test("pin: the cases above see a removed check", async () => {
  for (const kind of RL.WRITE_KINDS) {
    const page = await pinSession(null);
    page.session.link.requirePinnedImage = async () => {};
    await assert.rejects(refusedRequests(page, [kind], "No loader image is pinned"));
    same(kindsSent(page.rig), ["HELLO", kind]);
  }
});

test("pin: a loader that does not name its image is read, not written", async () => {
  const page = await pinSession(), {rig, session} = page;
  await unit.call({op: "model", set: {no_image_kind: true}});
  await refusedRequests(page, RL.WRITE_KINDS, "does not name its image");
  assert.equal((await rig.run(session.read("app", 0, 16))).length, 16);
  assert.equal(await rig.run(session.crc("app", 0, 16)), RL.crc32(unhex(await unit.query("bytes", {area: "app", offset: 0, length: 16}))));
  assert.equal((await rig.run(session.status())).phase, 0);
});

test("pin: a page without a pin connects and backs up, and stops a write and the bootloader with one sentence", async () => {
  const rig = await newUnit();
  const c = new RL.Controller({serial: rig.serial, clock: rig.clock, folderSupported: true, download() {}, date: DATE, pin: null});
  ok(await rig.run(c.connect()));
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("drive", fileOf("drive.bin", blob(5000, 82)));
  await c.chooseFile("boot", fileOf("boot.bin", bootBlob(5000, 83)));
  c.setBootConfirmed(true);
  for (const act of [() => c.write(), () => c.boot()]) {
    const result = await rig.run(act());
    same([result.ok, !!result.blocked], [false, false]);
    assert.ok(plain(c.state.error.text).includes("No loader image is pinned"), c.state.error.text);
  }
  assert.ok(!kindsSent(rig).some((name) => ["CHECK", ...RL.WRITE_KINDS].includes(name)));
});

test("pin: a new session asks again, one session asks once", async () => {
  const session = await sessionOn(await fresh());
  await session.link.requirePinnedImage();
  await session.link.requirePinnedImage();
  assert.equal((await unit.query("executed")).IMAGE, 1);
  await unit.call({op: "model", set: {image: [22504, 1, 22400, 1]}});
  await session.reconnect();
  for (const kind of RL.WRITE_KINDS) await raises(RL.NotPinned, () => session.ask(kind, ONE_PIECE[kind]), "not the pinned one");
});

test("a loader whose code changed refuses the bootloader", async () => {
  const {session} = await provenSession(await fresh()), before = await unit.query("bytes", {area: "boot", offset: 0, length: 0x6000});
  await session.link.requirePinnedImage();                             // the code changes after the page asked for the image
  await unit.call({op: "model", set: {image_changed: true}});
  const err = await raises(RL.Refused, () => session.bootImage(bootBlob(5000, 84)), "has changed since its start", ORACLE.image.changed_crc);
  assert.equal(RL.REASONS[err.reason], "ImageChanged");
  assert.equal(await unit.query("bytes", {area: "boot", offset: 0, length: 0x6000}), before);
  await session.reconnect();                                            // the image the loader names now is another one
  await raises(RL.NotPinned, () => session.bootImage(bootBlob(5000, 84)), "not the pinned one", ORACLE.image.changed_crc);
});

// ---- Install: the first install on the original flash, the way on after a cut behind the bootloader
const SWITCHED = "Switch the scope off and on: it then runs the new firmware.";
const RESTARTED = "The scope restarted and runs the Re:OWON firmware. You can unplug it.";
const NO_FIRMWARE = "The scope has a new bootloader but no complete firmware: do not switch it off.";

async function firstInstallPage(change) {
  const rig = await originalUnit(change), c = controllerOn(rig), app = appBlob(30000, 91), boot = bootBlob(9000, 92);
  ok(await rig.run(c.connect()));
  return {rig, c, app, boot};
}

test("install: the first install on the original flash writes the bootloader and the update file in one go and restarts the scope", async () => {
  const {rig, c, boot} = await firstInstallPage(), upp = UPP_GOOD();
  assert.equal(c.state.message, "This scope has the original firmware. The first install writes the bootloader and the firmware together.");
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  blockedWith(await c.install(), "missing now: the bootloader");
  ok(await c.chooseFile("boot", fileOf("boot.bin", boot)));
  blockedWith(await c.install(), "risk of writing the bootloader");
  ok(c.setBootConfirmed(true));
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).text, `Installed and read back: the bootloader, the app, FPGA slot A. ${RESTARTED}`);
  assert.equal(await bytesOf("boot", 0, boot.length), hex(boot));
  for (const area of ["app", "fpga_a"]) {
    const {data} = RL.sourceBytes("REOWON.UPP", upp, area);
    assert.equal(await bytesOf(area, 0, data.length), hex(data), area);
  }
  assert.equal(kindsSent(rig).at(-1), "RESET");
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.files, c.state.upp], ["none", null, {}, null]);
});

test("install: a flash that the loader does not know gets a backup and no install", async () => {
  const {rig, c, app} = await firstInstallPage((internal) => { internal[0x4000] ^= 1; });
  same(RL.nextStep(c.state), {id: "unknown", text: RL.UNKNOWN_FLASH});
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app));
  assert.equal((await c.install()).text, RL.UNKNOWN_FLASH);
});

test("install: a cut behind the bootloader keeps the warning, a new backup and Install write the rest without a restart", async () => {
  const {rig, c, app, boot} = await firstInstallPage();
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  await unit.fault("cut_in_write", {offset: 2 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(c.install())).ok, false);
  assert.deepEqual([c.state.link, c.state.unwritten, Object.keys(c.state.files)], ["lost", "app", ["app"]]);
  assert.equal(RL.leaveWarning(c.state), NO_FIRMWARE);
  await unit.fault("no_hook"); await unit.fault("reopen_fails", {value: false});
  ok(await rig.run(c.connect()));
  assert.equal(RL.nextStep(c.state).text, "Take a new backup into another folder, then press Install: the rest is written.");
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).text, `Installed and read back: the app. ${SWITCHED}`);
  assert.equal(await bytesOf("app", 0, app.length), hex(app));
  assert.equal(RL.leaveWarning(c.state), null);
  assert.ok(!kindsSent(rig).includes("RESET"));
});

test("install: the link is lost at the confirmation: Connect finds the bootloader written and restarts nothing while the app is missing", async () => {
  const {rig, c, app, boot} = await firstInstallPage();
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(c.install())).ok, false);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["lost", true]);
  await unit.fault("reopen_fails", {value: false}); await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.unwritten], ["connected", false, "app"]);
  assert.ok(!kindsSent(rig).includes("RESET"));
  assert.equal(RL.nextStep(c.state).text, "Take a new backup into another folder, then press Install: the rest is written.");
});

test("sentences: other bytes in the page of the start code, and no port chosen", async () => {
  const {rig, c, app, boot} = await firstInstallPage((internal) => { internal[0xC010] = 0x55; });
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  const programmed = await unit.query("programmed");
  assert.equal((await rig.run(c.install())).text, "The page of the flash at 0x0800c000 holds data the installer does not know, and the first install " +
    "needs that page: nothing was written, the scope keeps its original firmware.");
  same(await unit.query("programmed"), programmed);
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.unwritten], ["connected", false, null]);
  assert.ok(!RL.NOT_RUNNING.includes("not running") && plain(RL.NOT_RUNNING).startsWith("No port was chosen"));
  assert.ok(RL.refusalSentence(14, RL.KINDS.COMMIT, 0).includes("not ready"));
});

// ---------------------------------------------------------------- run
const started = performance.now();
let failures = 0, ran = 0;
for (const [name, fn] of CASES) {
  if (process.env.RL_PAGE_CASE && !name.includes(process.env.RL_PAGE_CASE)) continue;          // one case while debugging
  const t0 = performance.now();
  ran++;
  try { await fn(); console.log(`ok   ${name.padEnd(64)} ${((performance.now() - t0) / 1000).toFixed(2)} s`); } catch (err) {
    failures++; console.log(`FAIL ${name}\n${err && err.stack || err}`);
  }
}
await unit.close();
console.log(`ramloader_page_test: ${ran - failures} of ${ran} cases passed (${CASES.length} in the file) in ${((performance.now() - started) / 1000).toFixed(1)} s`);
process.exit(failures || !ran ? 1 : 0);
