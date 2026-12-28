// The helpers of the page tests: the model of the loader over stdin/stdout, a virtual clock, a fake navigator.serial with real web streams
// and a fake backup folder, one unit per Rig. Shared by ramloader_page_test.mjs and ramloader_page_shots.mjs (the shots build the states of
// the page through the same Controller and the same fake port). `makeHarness` takes what the host has: the page's core `RL`, the oracle JSON
// (USB id, baud rate) and the path of ramloader_model_server.py. Opens no port.
import {spawn} from "node:child_process";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";

export const unhex = (text) => Uint8Array.from(text.match(/../g) || [], (h) => parseInt(h, 16));
export const hex = (bytes) => Buffer.from(bytes).toString("hex");

export function blob(n, seed = 5) {
  let state = (seed * 2654435761) >>> 0 || 1;
  const out = new Uint8Array(n);
  for (let i = 0; i < n; i++) {
    state ^= state << 13; state >>>= 0; state ^= state >>> 17; state ^= state << 5; state >>>= 0;
    out[i] = state & 0xFF;
  }
  return out;
}

function withBytes(image, at, bytes) {
  image.set(bytes, at);
  return image;
}

/** Images of the form the loader asks for: the vectors of an app, vectors and marker of our bootloader, the header of our FPGA image. */
export const appBlob = (n, seed) => withBytes(blob(n, seed), 0, [0, 0, 1, 0x20, 1, 0x61, 0, 8]);
export const bootBlob = (n, seed) =>
  withBytes(withBytes(blob(n, seed), 0, [0, 0, 1, 0x20, 0x45, 1, 0, 8]), 0x40, new TextEncoder().encode("REOWBOOT"));
export const fpgaBlob = (n, seed) =>
  withBytes(withBytes(blob(n, seed), 0x20, [0xCC, 0x55, 0xAA, 0x33]), 0x38, [0xC3, 0, 0, 6, 0, 0, 0, 1]);


export function makeHarness({RL, ORACLE, serverPath}) {
  class Model {
    constructor() {
      this.child = spawn("python3", ["-I", serverPath], {stdio: ["pipe", "pipe", "inherit"]});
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

  // ---------------------------------------------------------------- a Session straight on the model (no streams, no timers)
  // `transport` is the plain {send, receive(ms)} of the tools; the port is the host of the page (clock, pin, reopen) over the same model.
  class ModelPort {
    constructor() {
      this.t = 0; this.pinText = ORACLE.image.pin;
      this.transport = {send: (bytes) => this.send(bytes), receive: (ms) => this.receive(ms / 1000)};
    }
    now() { return this.t; }
    loaderPin() { return RL.parsePin(this.pinText); }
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


  return {model, ModelPort, VirtualClock, FakePort, FakeSerial, MemDir, Rig, settle, newUnit};
}
