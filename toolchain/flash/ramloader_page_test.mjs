// The test of ramloader.html under node: the page's own script (taken out of the HTML, no copy) against the model of the loader
// (ramloader_model.py serve) through a fake navigator.serial with real web streams, a virtual clock and a fake backup folder.
// Run by ramloader_page_test.py, which gives the arguments: HTML path, oracle JSON path, model path. Opens no port.
import {spawn} from "node:child_process";
import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";

const [htmlPath, oraclePath, modelPath] = process.argv.slice(2);
const ORACLE = JSON.parse(readFileSync(oraclePath, "utf8"));
const scripts = [...readFileSync(htmlPath, "utf8").matchAll(/<script>([\s\S]*?)<\/script>/g)];
assert.equal(scripts.length, 1, "the page has one script");
const RL = new Function(scripts[0][1] + "\nreturn RL;")();

// ---------------------------------------------------------------- the model of the loader, over stdin/stdout
const unhex = (text) => Uint8Array.from(text.match(/../g) || [], (h) => parseInt(h, 16));
const hex = (bytes) => Buffer.from(bytes).toString("hex");

class Model {
  constructor() {
    this.child = spawn("python3", ["-I", modelPath, "serve"], {stdio: ["pipe", "pipe", "inherit"]});
    this.waiting = []; this.inflight = 0;
    createInterface({input: this.child.stdout}).on("line", (line) => this.waiting.shift()(JSON.parse(line)));
    this.child.on("exit", () => { for (const w of this.waiting) w({error: "the model process ended"}); });
  }

  call(request) {
    return new Promise((resolve, reject) => {
      this.inflight++;
      this.waiting.push((reply) => { this.inflight--; if (reply.error) reject(new Error(`model: ${reply.error}`)); else resolve(reply); });
      this.child.stdin.write(JSON.stringify(request) + "\n");
    });
  }

  query(what, extra = {}) { return this.call({op: "query", what, ...extra}).then((r) => r.value); }
  fault(name, extra = {}) { return this.call({op: "fault", name, ...extra}); }
  close() { this.child.stdin.end(); }
}
const model = new Model();

// ---------------------------------------------------------------- a Link port straight on the model (no streams, no timers)
class ModelPort {
  constructor() { this.t = 0; }
  now() { return this.t; }
  async send(bytes) { await model.call({op: "send", data: hex(bytes)}); }
  async receive(waitS) { const r = await model.call({op: "advance", s: waitS}); this.t = r.t; return unhex(r.data); }
  async sleep(seconds) { await this.receive(seconds); }
  // the contract of a port: a reopen that fails is a lost link (WebSerialPort.reopen does the same)
  async reopen() { try { await model.call({op: "reopen"}); } catch (err) { throw new RL.LinkLost(`The serial port cannot be opened (${err.message}).`); } }
}

// ---------------------------------------------------------------- virtual clock, fake navigator.serial, fake folder
const settle = async () => {
  for (;;) {
    await new Promise((resolve) => setImmediate(resolve));
    if (model.inflight === 0) { await new Promise((resolve) => setImmediate(resolve)); if (model.inflight === 0) return; }
  }
};

class VirtualClock {
  constructor() { this.t = 0; this.timers = new Set(); }
  now() { return this.t; }
  timer(seconds) {
    let entry;
    const promise = new Promise((resolve) => { entry = {at: this.t + seconds, resolve}; });
    this.timers.add(entry);
    return {promise, cancel: () => this.timers.delete(entry)};
  }
}

class FakePort {
  constructor(rig) { this.rig = rig; this.isOpen = false; this.readable = this.writable = null; this.lost = false; }
  getInfo() { return {usbVendorId: this.rig.vendor, usbProductId: this.rig.product}; }

  async open(options) {
    assert.equal(options.baudRate, ORACLE.tool.BAUD, "baud rate");
    if (this.isOpen) throw new DOMException("The port is already open.", "InvalidStateError");
    const rig = this.rig;
    if (rig.opens > 0) {
      try { await model.call({op: "reopen"}); } catch (err) { throw new DOMException("Failed to open serial port.", "NetworkError"); }
    }
    rig.opens++; rig.openPort = this; this.isOpen = true; this.lost = false;
    this.readable = new ReadableStream({start: (controller) => { this.controller = controller; }});
    this.writable = new WritableStream({write: async (chunk) => {
      if (this.lost) throw new DOMException("The device has been lost.", "NetworkError");
      rig.written.push(chunk);
      await model.call({op: "send", data: hex(chunk)});
    }});
  }

  async close() {
    if (this.readable.locked || this.writable.locked) throw new TypeError("close() with a locked stream (the page must release its locks)");
    this.isOpen = false; this.readable = this.writable = null;
  }

  deliver(bytes) { if (this.isOpen && !this.lost) this.controller.enqueue(bytes); }
  unplug() { this.lost = true; this.controller.error(new DOMException("The device has been lost.", "NetworkError")); }
}

class FakeSerial {
  constructor(rig) { this.rig = rig; this.port = new FakePort(rig); this.offered = true; this.known = false; this.requests = []; }
  async requestPort(options) {
    this.requests.push(options);
    if (!this.offered) throw new DOMException("No port selected by the user.", "NotFoundError");
    this.known = true;
    return this.port;
  }
  async getPorts() { return this.known ? [this.port] : []; }
  // the unit was plugged in again: the browser hands out a new object for the same device
  replug() { this.port = new FakePort(this.rig); }
}

class MemDir {
  constructor() { this.files = new Map(); this.log = []; this.corrupt = null; }
  async getFileHandle(name, options = {}) {
    if (!this.files.has(name)) {
      if (!options.create) throw new DOMException(`${name} was not found.`, "NotFoundError");
      this.files.set(name, new Uint8Array(0));
    }
    return {
      createWritable: async () => ({
        write: async (data) => { this.pending = data; },
        close: async () => {
          const stored = Uint8Array.from(this.pending);
          if (this.corrupt && this.corrupt.name === name) stored[this.corrupt.at] ^= 1;      // the disk keeps a wrong byte
          this.files.set(name, stored); this.log.push(name);
        },
      }),
      getFile: async () => ({arrayBuffer: async () => this.files.get(name).slice().buffer}),
    };
  }
}

// One unit with its model, a clock and a fake serial; `run(promise)` lets the clock go until the promise is settled.
class Rig {
  constructor() {
    this.clock = new VirtualClock(); this.vendor = ORACLE.usb.vendor; this.product = ORACLE.usb.product;
    this.opens = 0; this.openPort = null; this.written = []; this.serial = new FakeSerial(this);
  }

  async step() {
    const timers = [...this.clock.timers];
    if (!timers.length) return false;
    const at = Math.min(...timers.map((e) => e.at));
    const r = await model.call({op: "advance", s: Math.max(0, at - this.clock.t)});
    this.clock.t = r.t;
    if (r.data) { this.openPort.deliver(unhex(r.data)); await settle(); }       // the page sees the bytes before a timer of the same instant
    for (const e of timers) if (this.clock.timers.has(e) && e.at <= this.clock.t + 1e-9) { this.clock.timers.delete(e); e.resolve(); }
    return true;
  }

  async run(promise) {
    let finished = false, failed = false, value;
    promise.then((v) => { finished = true; value = v; }, (e) => { finished = failed = true; value = e; });
    for (let idle = 0; ;) {
      await settle();
      if (finished) break;
      if (await this.step()) { idle = 0; continue; }
      if (++idle > 400) throw new Error("the page waits for something and no timer is set: it would wait for ever");
      await new Promise((resolve) => setTimeout(resolve, 5));          // real work of the page that is no timer: a digest
    }
    if (failed) throw value;
    return value;
  }
}

async function newUnit(unit = "small") {
  await model.call({op: "new", unit});
  return new Rig();
}

// ---------------------------------------------------------------- helpers
function blob(n, seed = 5) {
  let state = (seed * 2654435761) >>> 0 || 1;
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0;
    out[i] = state & 0xFF;
  }
  return out;
}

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
const sessionOn = async (port = new ModelPort(), progress = () => {}) => { const s = new RL.Session(port, progress, DATE); await s.connect(); return s; };

// A session that has taken a backup of its unit into `dir` and shown it to the loader as proof (what the page does before a write).
async function provenSession(port = new ModelPort(), dir = new MemDir(), progress = () => {}) {
  const session = await sessionOn(port, progress);
  const store = new RL.FolderStore(dir);
  const record = await session.backup(store);
  await session.prove(await RL.verifyBackup(await store.readAll(), session.hello, "the folder", record.files));
  return {session, port, dir, record};
}
const fresh = async (unit = "small") => { await model.call({op: "new", unit}); return new ModelPort(); };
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
  const port = new RL.WebSerialPort(rig.serial, rig.clock);
  await port.choose();
  await rig.run(port.open());
  return port;
}

async function webSession(rig, progress = () => {}) {
  const port = await webPort(rig);
  const session = new RL.Session(port, progress, DATE);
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
  assert.equal(session.hello.row("drive").length, 0x10000);
  const t0 = rig.clock.now();
  await rig.run(session.port.sleep(2.0));
  assert.ok(Math.abs(rig.clock.now() - t0 - 2.0) < 1e-6);
  assert.equal((await rig.run(session.status())).phase, 0);
});

test("port: a receive that timed out leaves its read pending and the bytes of that read reach the next receive", async () => {
  const rig = await newUnit();
  const port = await webPort(rig);
  same(await rig.run(port.receive(0.2)), new Uint8Array(0));
  same(await rig.run(port.receive(0.2)), new Uint8Array(0));
  rig.serial.port.deliver(Uint8Array.of(1, 2, 3));
  same([...await rig.run(port.receive(0.2))], [1, 2, 3]);
  const waiting = port.receive(5);
  rig.serial.port.deliver(Uint8Array.of(9));
  same([...await rig.run(waiting)], [9]);
});

test("port: a cut that is silent ends in the sentence of the deadline; a stream error is a lost link at once", async () => {
  const rig = await newUnit();
  const {session} = await webSession(rig);
  await model.fault("cut_at", {value: await model.query("sent")});
  const t0 = rig.clock.now();
  await raises(RL.LinkLost, () => rig.run(session.status()), "does not answer");
  assert.ok(rig.clock.now() - t0 >= RL.DEADLINE.BASE_S - 1e-6);
  assert.equal(session.link.resent, 2);                  // at 0.5 s and 1.5 s; the next would be at 3.5 s
  const rig2 = await newUnit();
  const second = await webSession(rig2);
  const waiting = second.port.receive(5);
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
  assert.equal(await model.query("reopened"), 1);
  assert.equal(rig.opens, 2);
  assert.equal((await rig.run(session.status())).phase, 0);
  assert.equal(old.isOpen, false);
});

test("port: a reopening that fails, and a unit that is not listed any more, are a lost link", async () => {
  const rig = await newUnit();
  const {port} = await webSession(rig);
  await model.fault("reopen_fails", {value: true});
  await raises(RL.LinkLost, () => rig.run(port.reopen()), "cannot be opened");
  assert.equal(rig.serial.port.isOpen, false);
  await model.fault("reopen_fails", {value: false});
  rig.serial.known = false;
  await raises(RL.LinkLost, () => rig.run(port.reopen()), "not found");
  rig.serial.known = true;
  await rig.run(port.reopen());
  assert.equal(await model.query("reopened"), 1);
});

// ---- backup (DONE 1: backup ok, second backup and other unit, one wrong byte)
test("backup: five files with lengths from HELLO, CRC-32 and SHA-256 of the bytes in the model, manifest last", async () => {
  await fresh();
  const dir = new MemDir(), session = await sessionOn();
  const record = await session.backup(new RL.FolderStore(dir));
  same([...dir.files.keys()].sort(), ["drive.bin", "fpga.bin", "internal.bin", "manifest.json", "option.bin"]);
  assert.equal(dir.log[dir.log.length - 1], "manifest.json");
  assert.equal(dir.log.length, 5);
  const manifest = JSON.parse(Buffer.from(dir.files.get("manifest.json")).toString());
  same(manifest, JSON.parse(JSON.stringify(record)));
  const INTERNAL = session.hello.row("internal").length;
  const sizes = {"internal.bin": INTERNAL, "option.bin": 32, "drive.bin": 0x10000, "fpga.bin": 0x30000 + 0x10000 + 0x20000};
  for (const [name, size] of Object.entries(sizes)) {
    const data = dir.files.get(name);
    assert.equal(data.length, size); assert.equal(manifest.files[name].length, size);
    assert.equal(manifest.files[name].crc32, crcHex(data)); assert.equal(manifest.files[name].sha256, sha256(data));
  }
  assert.equal(hex(dir.files.get("internal.bin")), await model.query("bytes", {area: "internal", offset: 0, length: INTERNAL}));
  assert.equal(hex(dir.files.get("drive.bin")), await model.query("bytes", {area: "drive", offset: 0, length: 0x10000}));
  same([manifest.chip_id, manifest.jedec_drive, manifest.jedec_fpga, manifest.date], ["0f300e04", "ef4017", "ef4015", DATE()]);
  same(manifest.files["fpga.bin"].parts.map((p) => p.area), ["fpga_a", "gap", "fpga_b"]);
  assert.equal(manifest.areas.drive.length, 0x10000);
  assert.equal(await RL.verifyBackup(await new RL.FolderStore(dir).readAll(), session.hello, "the folder", record.files), RL.crc32(dir.files.get("internal.bin")));
});

test("backup: a folder with a manifest is refused; another unit gives other file sizes; downloads give the same files, manifest last", async () => {
  await fresh();
  const dir = new MemDir(), session = await sessionOn();
  await session.backup(new RL.FolderStore(dir));
  await raises(RL.Failure, () => session.backup(new RL.FolderStore(dir)), "already holds a backup");
  await model.call({op: "new", unit: {drive_bytes: 0x20000, slots: [0x30000, 0x10000, 0x20000], seed: 1}});
  const other = new MemDir();
  await (await sessionOn(new ModelPort())).backup(new RL.FolderStore(other));
  assert.equal(other.files.get("drive.bin").length, 0x20000);
  assert.equal(dir.files.get("drive.bin").length, 0x10000);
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
    await model.fault("read_glitch", {area, offset, mask: 0x10});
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
  const baseFiles = await backupRun(), baseExecuted = await model.query("executed");
  for (const name of ["reply_lost", "reply_damaged", "request_damaged", "request_lost"]) {
    await model.call({op: "new", unit: "small"});
    await model.fault(name, {at: [5, 400, 900]});
    const dir = new MemDir(), session = await sessionOn();
    await session.backup(new RL.FolderStore(dir));
    assert.ok(session.link.resent >= 3, `${name}: resent ${session.link.resent}`);
    same(hexFiles(dir), baseFiles, name);
    same(await model.query("executed"), baseExecuted, name);
  }
});

test("link: a reply that takes 6 s is one execution (the copies are dropped); the default deadline would have lost it", async () => {
  const {session, port} = await provenSession(await fresh());
  await model.call({op: "model", set: {slow: {PROOF: 6.0}}});
  const t0 = port.now();
  await session.prove(session.proofCrc);
  assert.ok(port.now() - t0 >= 6.0 && session.link.resent >= 2);
  assert.equal((await model.query("executed")).PROOF, 2);          // one for the backup, one now: not one per resend
  const dropped = session.link.dropped;
  assert.equal((await session.status()).phase, 0);
  assert.ok(session.link.dropped >= dropped);
  assert.ok(RL.replyDeadlineS(0x80000) > 6.0 && RL.replyDeadlineS() < 6.0);
  await model.call({op: "model", set: {slow: {CRC: 400.0}}});
  await raises(RL.LinkLost, () => session.crc("boot", 0, 100), "does not answer", "checking a range");
});

test("link: a dead loader gives one sentence naming what was done, after the base deadline", async () => {
  const port = await fresh();
  await model.fault("request_lost", {at: "all"});
  await raises(RL.LinkLost, () => new RL.Session(port, () => {}, DATE).connect(), "connecting", "cable");
  assert.ok(port.now() >= RL.DEADLINE.BASE_S - 1e-6 && port.now() < RL.DEADLINE.BASE_S + 1);
});

// ---- writes (DONE 1: re-write, app cut, unfreeze, guards, wrong CRC, low battery, cut at half)
const UNIT64K = 65536, PIECE = RL.WIRE.PIECE_BYTES;
const bytesOf = (area, offset, length) => model.query("bytes", {area, offset, length});

test("write: a re-write programs nothing, the FPGA tail stays 0xFF, a part of the drive keeps the rest, bad arguments write nothing", async () => {
  const {session} = await provenSession(await fresh());
  const gapBefore = await bytesOf("fpga_b", 0, 4096), driveBefore = await bytesOf("drive", 0, 0x10000);
  const image = blob(70000);
  same(await session.writeArea("fpga_a", image), {area: "fpga_a", offset: 0, length: 70000, crc32: RL.crc32(image)});
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  same(await model.query("erased"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, 70000), hex(image));
  assert.equal(await bytesOf("fpga_a", 70000, 2 * UNIT64K - 70000), "ff".repeat(2 * UNIT64K - 70000));
  assert.equal(await bytesOf("fpga_b", 0, 4096), gapBefore);
  same(await model.query("unfinished"), []);
  const writes = (await model.query("executed")).WRITE;
  await session.writeArea("fpga_a", image);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.ok((await model.query("executed")).WRITE > writes);
  const part = blob(5000, 6);
  await session.writeArea("drive", part, 4096);
  same((await model.query("programmed")).slice(2), [["drive", 4096], ["drive", 8192]]);
  assert.equal(await bytesOf("drive", 4096, 5000), hex(part));
  assert.equal(await bytesOf("drive", 0, 4096), driveBefore.slice(0, 2 * 4096));
  assert.equal(await bytesOf("drive", 9096, 0x10000 - 9096), driveBefore.slice(2 * 9096));
  await raises(RL.Failure, () => session.writeArea("drive", part, 0x10000 - 10), "do not fit");
  await raises(RL.Failure, () => session.writeArea("drive", new Uint8Array(0)), "empty");
  await raises(RL.Failure, () => session.writeArea("cal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("internal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("fpga_b", part), "switch");
  assert.equal((await model.query("programmed")).length, 4);
});

test("write: a cut in an app write is answered by the new-backup sentence (the write changed what the proof is about)", async () => {
  const {session} = await provenSession(await fresh());
  await model.fault("cut_in_write", {offset: 3 * PIECE});
  const err = await raises(RL.Failure, () => session.writeArea("app", blob(9000, 41)), "internal flash", "changed since the backup", "new backup");
  assert.ok(!(err instanceof RL.Refused) && !(err instanceof RL.Interrupted));
  assert.equal(await model.query("reopened"), 1);
  same(await model.query("programmed"), [["app", 0]]);
});

test("write: FPGA slot B only with its switch", async () => {
  const {session} = await provenSession(await fresh());
  const image = blob(30000, 8);
  await session.writeArea("fpga_b", image, 0, true);
  assert.equal(await bytesOf("fpga_b", 0, 30000), hex(image));
  same(await model.query("programmed"), [["fpga_b", 0]]);
  assert.equal(await bytesOf("fpga_b", 30000, UNIT64K - 30000), "ff".repeat(UNIT64K - 30000));
});

test("write guards: no folder, no manifest, another unit, another state, a damaged file: one sentence and no WRITE", async () => {
  const port = await fresh(), session = await sessionOn(port), dir = new MemDir();
  const before = await bytesOf("drive", 0, 0x10000) + await bytesOf("fpga_a", 0, 0x30000);
  const check = (files, s = session) => RL.verifyBackup(files, s.hello, "the folder");
  await raises(RL.Failure, () => check({}), "No finished backup");
  await raises(RL.Failure, async () => check(await new RL.FolderStore(dir).readAll()), "No finished backup");
  await session.backup(new RL.FolderStore(dir));
  const files = await new RL.FolderStore(dir).readAll();
  await model.call({op: "new", unit: "small"});
  await model.call({op: "unit", set: {chip_id: 0x11111111}});
  await raises(RL.Failure, async () => check(files, await sessionOn(new ModelPort())), "another unit");
  assert.equal((await model.query("executed")).PROOF, undefined);
  await model.call({op: "new", unit: "small"});
  await model.call({op: "unit", poke: [{memory: "internal", offset: 100, xor: 1}]});
  const changed = await sessionOn(new ModelPort());
  await raises(RL.Refused, async () => changed.prove(await check(files, changed)), "another state");
  await fresh();
  const flashed = await sessionOn(new ModelPort());
  for (const name of ["internal.bin", "drive.bin", "fpga.bin", "option.bin"]) {
    const damaged = {...files, [name]: Uint8Array.from(files[name])};
    damaged[name][7] ^= 1;
    await raises(RL.Failure, () => check(damaged, flashed), "damaged", name);
  }
  assert.equal((await model.query("executed")).PROOF, undefined);
  // a page that skipped its own guards meets the guard of the loader: no WRITE before PROOF
  const image = blob(3000);
  await raises(RL.Refused, async () => { await flashed.stream("CHECK", "drive", 0, 0, image); await flashed.stream("WRITE", "drive", 0, 0, image); }, "backup");
  assert.equal((await model.query("executed")).WRITE, 1);
  same(await model.query("erased"), []);
  assert.equal(await bytesOf("drive", 0, 0x10000) + await bytesOf("fpga_a", 0, 0x30000), before);
});

test("write: a damaged piece is a CRC sentence (nothing written in CHECK, area unfinished in WRITE), a second run repairs it, a wrong proof is refused", async () => {
  const {session} = await provenSession(await fresh());
  const image = blob(150000, 9);
  await model.fault("stream_glitch", {command: "CHECK", offset: 0, mask: 1});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32", "damaged");
  assert.equal((await model.query("executed")).WRITE, undefined);
  same(await model.query("erased"), []);
  await model.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  const err = await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32");
  assert.equal(RL.REASONS[err.reason], "CrcMismatch");
  same(await model.query("unfinished"), ["fpga_a"]);
  await session.connect();
  same(session.hello.unfinishedNames(), ["fpga_a"]);
  await session.prove(session.proofCrc);
  await session.writeArea("fpga_a", image);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await model.query("unfinished"), []);
  const done = await model.query("programmed");
  assert.ok(done.filter(([area, offset]) => area === "fpga_a" && offset === 0).length <= 2 && new Set(done.map(String)).size === 3);
  await raises(RL.Refused, () => session.prove(1234), "not the one of the stored backup");
  assert.equal((await model.query("executed")).PROOF, 3);
  assert.equal(await model.query("proven"), true);
});

test("write: low battery is refused before an erase; a drop during a WRITE stops it and the run after a charge programs only what is missing", async () => {
  const {session} = await provenSession(await fresh());
  const image = blob(150000, 10);
  await model.call({op: "unit", set: {battery_mv: 3000}});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "battery");
  same(await model.query("erased"), []);
  assert.equal((await session.status()).batteryMv, 3000);
  await model.call({op: "unit", set: {battery_mv: 4000}});
  await model.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: 3000});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "battery");
  same(await model.query("programmed"), [["fpga_a", 0]]);
  same(await model.query("unfinished"), ["fpga_a"]);
  await model.fault("no_hook");
  await model.call({op: "unit", set: {battery_mv: 4000}});
  await session.writeArea("fpga_a", image);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  same(await model.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

test("write: a link cut at half of a WRITE is picked up in the run: reopen, HELLO, proof again, only the missing units", async () => {
  const {session} = await provenSession(await fresh());
  await model.fault("cut_in_write", {offset: 70 * PIECE});
  const image = blob(150000, 11);
  await session.writeArea("fpga_a", image);
  assert.equal(await model.query("reopened"), 1);
  const executed = await model.query("executed");
  assert.equal(executed.HELLO, 2); assert.equal(executed.PROOF, 2);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  same(await model.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

test("write: a port that does not come back ends in one sentence; the second run (new port, HELLO shows the unfinished area) writes the rest", async () => {
  const {session, dir, record} = await provenSession(await fresh());
  await model.fault("cut_in_write", {offset: 70 * PIECE});
  await model.fault("reopen_fails", {value: true});
  const image = blob(150000, 12);
  const err = await raises(RL.Interrupted, () => session.writeArea("fpga_a", image), "link to the loader was lost", "writing FPGA slot A", "same step again");
  assert.ok(err.message.includes(" of 150000 bytes"));
  assert.equal(await model.query("reopened"), 0);
  same(await model.query("programmed"), [["fpga_a", 0]]);
  same(await model.query("unfinished"), ["fpga_a"]);
  await model.fault("no_hook");
  await model.fault("reopen_fails", {value: false});
  await model.call({op: "new_port"});
  const second = await sessionOn(new ModelPort());
  same(second.hello.unfinishedNames(), ["fpga_a"]);
  await second.prove(await RL.verifyBackup(await new RL.FolderStore(dir).readAll(), second.hello, "the folder", record.files));
  await second.writeArea("fpga_a", image);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  same(await model.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

// ---- boot (DONE 1: boot + COMMIT, refusals, silence after COMMIT)
const BOOT_COUNTS = (executed, before) => ["COMMIT", "STATUS", "CRC", "RESET"].map((k) => (executed[k] || 0) - (before[k] || 0));

test("boot: COMMIT, the loader writes alone, STATUS at the deadline of the write, CRC of the boot area, RESET", async () => {
  const events = [];
  const {session, port} = await provenSession(await fresh(), new MemDir(), (e) => events.push(e));
  const image = blob(5000, 13), before = await model.query("executed"), t0 = port.now();
  const text = await session.bootImage(image);
  plain(text);
  assert.ok(text.includes("confirmed") && text.includes(RL.hex8(RL.crc32(image))));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(port.now() - t0 >= ORACLE.boot_write_s);
  same(BOOT_COUNTS(await model.query("executed"), before), [1, 1, 1, 1]);
  assert.equal(await model.query("gone"), true);
  assert.ok(RL.writeDeadlineS(5000, 2048) > ORACLE.boot_write_s && ORACLE.boot_write_s > RL.replyDeadlineS());
  const sent = events.findIndex((e) => e.what === "commit-sent"), confirmed = events.findIndex((e) => e.what === "commit-confirmed");
  assert.ok(sent >= 0 && confirmed > sent && events[sent].deadlineS === RL.writeDeadlineS(5000, 2048));
});

test("boot: no proof, an image that does not fit, a flash fault after COMMIT (no restart, second try), a CRC that differs (no restart)", async () => {
  const image = blob(5000, 14);
  await fresh();
  const bare = await sessionOn(new ModelPort()), bootBefore = await bytesOf("boot", 0, 5000);
  await raises(RL.Refused, () => bare.bootImage(image), "not ready");
  assert.equal(await bytesOf("boot", 0, 5000), bootBefore);
  await raises(RL.Failure, async () => bare.bootImage(blob(0x6001)), "does not fit");
  await raises(RL.Failure, async () => bare.bootImage(new Uint8Array(0)), "does not fit");
  const {session} = await provenSession(await fresh());
  await model.call({op: "model", set: {commit_fault: true}});
  await raises(RL.Failure, () => session.bootImage(image), "unfinished", "do not restart");
  assert.equal((await model.query("executed")).RESET, undefined);
  assert.equal(await model.query("gone"), false);
  same(await model.query("unfinished"), ["boot"]);
  await model.call({op: "model", set: {commit_fault: false}});
  assert.ok((await session.bootImage(image)).includes("confirmed"));
  same(await model.query("unfinished"), []);
  const {session: second} = await provenSession(await fresh());
  const crc = second.crc.bind(second);
  second.crc = async (...args) => ((await crc(...args)) ^ 1) >>> 0;
  await raises(RL.Failure, () => second.bootImage(image), "CRC-32 of the bootloader", "do not restart");
  assert.equal((await model.query("executed")).RESET, undefined);
});

test("boot: silence after COMMIT is one sentence that says the state is not known, after the deadline of the write, no RESET", async () => {
  const {session, port} = await provenSession(await fresh());
  await model.call({op: "model", set: {hang_after_commit: true}});
  const err = await raises(RL.Interrupted, () => session.bootImage(blob(5000, 15)), "not known", "did not answer");
  assert.ok(!(err instanceof RL.LinkLost));
  const executed = await model.query("executed");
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
  same(await model.query("programmed"), [["app", 0], ["app", 2048]]);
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
  const images = {fpga_b: blob(20000, 20000), fpga_a: blob(70000, 70000), drive: blob(5000, 5000), app: blob(3000, 3000), boot: blob(4000, 4000)};
  for (const area of RL.TOOL.UPDATE_ORDER) {
    if (area === "boot") assert.ok((await session.bootImage(images.boot)).includes("confirmed"));
    else await session.writeArea(area, images[area], 0, area === "fpga_b");
  }
  assert.deepEqual([...new Set((await model.query("programmed")).map(([area]) => area))], ["fpga_b", "fpga_a", "drive", "app"]);
  assert.equal((await model.query("executed")).PROOF, 1);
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

test("rig: a normal write over the streams, with progress", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = blob(150000, 31);
  same(await rig.run(session.writeArea("fpga_a", image)), {area: "fpga_a", offset: 0, length: image.length, crc32: RL.crc32(image)});
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  const writes = events.filter((e) => e.what === "write");
  assert.ok(writes.length >= 150 && writes[writes.length - 1].done === image.length && writes[writes.length - 1].total === image.length);
  assert.equal(rig.opens, 1);
});

test("rig: a cut in a WRITE, the page reopens the port by getPorts() and writes the missing units", async () => {
  const rig = await newUnit();
  const {session} = await webProven(rig);
  await model.fault("cut_in_write", {offset: 70 * PIECE});
  rig.serial.replug();
  const image = blob(150000, 32), t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.equal(await model.query("reopened"), 1);
  assert.equal(rig.opens, 2);
  assert.ok(rig.clock.now() - t0 >= RL.DEADLINE.BASE_S + RL.TOOL.RECONNECT_PAUSE_S);
  assert.equal(session.port.port, rig.serial.port);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await model.query("unfinished"), []);
});

test("rig: boot with COMMIT over the streams, the wait for the loader's write is the clock of the page", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = blob(5000, 33), t0 = rig.clock.now();
  const text = await rig.run(session.bootImage(image));
  assert.ok(text.includes("confirmed"));
  assert.ok(rig.clock.now() - t0 >= ORACLE.boot_write_s);
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.equal(await model.query("gone"), true);
  assert.ok(events.some((e) => e.what === "commit-confirmed"));
});

test("rig: the cable pulled in a WRITE (a stream error): a lost link at once, the same port object is opened again", async () => {
  const rig = await newUnit(), plug = {pulled: false};
  const {session} = await webProven(rig, (e) => {
    if (e.what === "write" && e.done >= 70 * PIECE && !plug.pulled) { plug.pulled = true; rig.serial.port.unplug(); }
  });
  const image = blob(150000, 34), port = rig.serial.port, t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.ok(plug.pulled && rig.serial.port === port && rig.opens === 2);
  assert.ok(rig.clock.now() - t0 < RL.DEADLINE.BASE_S + 2 * RL.TOOL.RECONNECT_PAUSE_S + 20);
  same(await model.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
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
  assert.equal(next({afterCommit: true, link: "lost"}).id, "wait");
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

//@GROUP-END
//@CASES

// ---------------------------------------------------------------- run
const started = performance.now();
let failures = 0;
for (const [name, fn] of CASES) {
  if (process.env.RL_PAGE_CASE && !name.includes(process.env.RL_PAGE_CASE)) continue;          // one case while debugging
  const t0 = performance.now();
  try { await fn(); console.log(`ok   ${name.padEnd(64)} ${((performance.now() - t0) / 1000).toFixed(2)} s`); } catch (err) {
    failures++; console.log(`FAIL ${name}\n${err && err.stack || err}`);
  }
}
model.close();
console.log(`ramloader_page_test: ${CASES.length - failures} of ${CASES.length} cases passed in ${((performance.now() - started) / 1000).toFixed(1)} s`);
process.exit(failures ? 1 : 0);
