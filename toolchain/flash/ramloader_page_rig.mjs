// The helpers of the page tests: a unit with the engine of the loader (ramloader/host/engine_unit.mjs), a virtual clock, a fake navigator.serial with real web streams
// and a fake backup folder, one unit per Rig. Shared by ramloader_page_test.mjs and ramloader_page_shots.mjs (the shots build the states of
// the page through the same Controller and the same fake port). `makeHarness` takes what the host has: the page's core `RL`, the oracle JSON
// (USB id, baud rate) the path of the program ramloader-host and a directory for the chip files. Opens no port.
import assert from "node:assert/strict";
import {EngineUnit} from "../../ramloader/host/engine_unit.mjs";
import {FakeConsole} from "./rl_start_fake.mjs";

export const unhex = (text) => Uint8Array.from(Buffer.from(text, "hex"));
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


const ORIGINAL = {bytes: 0x8004, crc: 0xD859BAE6, erasedTo: 0x7D000};   // its app: ORACLE.original_app_at

export function makeHarness({RL, ORACLE, program, dir}) {
  const unit = new EngineUnit({program, dir, kinds: ORACLE.kinds, areas: ORACLE.areas, bootWriteS: ORACLE.boot_write_s});

  // ---------------------------------------------------------------- a Session straight on the unit (no streams, no timers)
  // `transport` is the plain {send, receive(ms)} of the tools; the port is the host of the page (clock, pin, reopen) over the same unit.
  class DirectPort {
    constructor() {
      this.t = 0; this.pinText = ORACLE.image.pin;
      this.transport = {send: (bytes) => this.send(bytes), receive: (ms) => this.receive(ms / 1000)};
    }
    now() { return this.t; }
    loaderPin() { return RL.parsePin(this.pinText); }
    async send(bytes) { await unit.call({op: "send", data: bytes}); }
    async receive(waitS) { const r = await unit.call({op: "advance", s: waitS}); this.t = r.t; return r.data ?? new Uint8Array(0); }
    async sleep(seconds) { await this.receive(seconds); }
    // the contract of a port: a reopen that fails is a lost link (WebSerialPort.reopen does the same)
    async reopen() { try { await unit.call({op: "reopen"}); } catch (err) { throw new RL.LinkLost(`The serial port cannot be opened (${err.message}).`); } }
  }

  // ---------------------------------------------------------------- virtual clock, fake navigator.serial, fake folder
  const settle = async () => {
    for (;;) {
      await new Promise((resolve) => setImmediate(resolve));
      if (unit.inflight === 0) { await new Promise((resolve) => setImmediate(resolve)); if (unit.inflight === 0) return; }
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
        try { await unit.call({op: "reopen"}); } catch (err) { throw new DOMException("Failed to open serial port.", "NetworkError"); }
      }
      rig.opens++; rig.openPort = this; this.isOpen = true; this.lost = false;
      this.readable = new ReadableStream({start: (controller) => { this.controller = controller; }});
      this.writable = new WritableStream({write: async (chunk) => {
        if (this.lost) throw new DOMException("The device has been lost.", "NetworkError");
        rig.written.push(chunk);
        await unit.call({op: "send", data: chunk});
      }});
    }

    async close() {
      if (this.readable.locked || this.writable.locked) throw new TypeError("close() with a locked stream (the page must release its locks)");
      this.isOpen = false; this.readable = this.writable = null;
    }

    deliver(bytes) { if (this.isOpen && !this.lost) this.controller.enqueue(bytes); }
    unplug() { this.lost = true; this.controller.error(new DOMException("The device has been lost.", "NetworkError")); }
  }

  // The port of our app or of the rescue: the console `fake` behind the streams. The port is lost when the starter leaves the USB.
  class ConsolePort extends FakePort {
    constructor(rig, starter, faults) { super(rig); this.lostAt = null; this.usb = starter.usb; this.fake = new FakeConsole(starter, rig.clock, faults); }
    getInfo() { return {usbVendorId: this.usb.vendor, usbProductId: this.usb.product}; }

    async open(options) {
      assert.equal(options.baudRate, ORACLE.tool.BAUD, "baud rate");
      this.isOpen = true;
      this.readable = new ReadableStream({start: (controller) => { this.controller = controller; }});
      this.writable = new WritableStream({write: async (chunk) => {
        try { await this.fake.send(chunk); this.deliver(await this.fake.receive(0)); } catch (err) {
          if (!(err instanceof RL.LinkLost)) throw err;
          this.unplug(); this.lostAt = this.rig.clock.now();
        }
      }});
    }
  }

  /* The scope has one port at a time: the one of the starter (`console`, null: none) until that is lost, then the loader's, which getPorts
     lists `listedAfterS` later when the user has allowed it (`known`). */
  class FakeSerial {
    constructor(rig) { this.rig = rig; this.port = new FakePort(rig); this.console = null; this.offered = true; this.known = false; this.listedAfterS = 0; this.requests = []; }
    async requestPort(options) {
      this.requests.push(options);
      if (!this.offered) throw new DOMException("No port selected by the user.", "NotFoundError");
      if (this.starting()) return this.console;
      this.known = true;
      return this.port;
    }
    async getPorts() { return this.known && !this.starting() && this.appeared() ? [this.port] : []; }
    appeared() { return this.console === null || this.rig.clock.now() >= this.console.lostAt + this.listedAfterS; }
    starting() { return this.console !== null && !this.console.lost; }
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

  // One unit with a clock and a fake serial; `run(promise)` lets the clock go until the promise is settled.
  class Rig {
    constructor() {
      this.clock = new VirtualClock(); this.vendor = ORACLE.usb.vendor; this.product = ORACLE.usb.product;
      this.opens = 0; this.openPort = null; this.written = []; this.serial = new FakeSerial(this);
    }

    // The scope runs `starter` (a row of STARTERS) instead of the loader; `faults` as in FakeConsole.
    startsFrom(starter, faults) { return (this.serial.console = new ConsolePort(this, starter, faults)); }

    async step() {
      const timers = [...this.clock.timers];
      if (!timers.length) return false;
      const at = Math.min(...timers.map((e) => e.at));
      const r = await unit.call({op: "advance", s: Math.max(0, at - this.clock.t)});
      this.clock.t = r.t;
      if (r.data) { this.openPort.deliver(r.data); await settle(); }       // the page sees the bytes before a timer of the same instant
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

  async function newUnit() {
    await unit.call({op: "new"});
    return new Rig();
  }

  /* A unit with the original firmware: a code of ORIGINAL.bytes with the CRC-32 the loader knows (the last word is solved for it, as in
     ramloader/src/tests_layout.rs with_original_crc), the vectors of its app, a blank page 0x0800C000, no marker and no record.
     `change(internal)` alters the flash before the loader starts. */
  async function originalUnit(change = () => {}) {
    const ours = unit.chips["internal.bin"], internal = Buffer.from(ours), code = blob(ORIGINAL.bytes - 4, 71);
    withBytes(code, 0, [0, 0, 1, 0x20, 1, 1, 0, 8]);
    let state = ~ORIGINAL.crc >>> 0;
    for (let i = 0; i < 32; i++) state = (state >>> 31 ? ((state ^ 0xEDB88320) << 1 | 1) : state << 1) >>> 0;
    internal.fill(0xFF, 0, ORIGINAL.erasedTo);
    internal.set(code, 0);
    internal.writeUInt32LE((state ^ ~RL.crc32(code)) >>> 0, code.length);
    internal.set([0, 0, 1, 0x20, 1, 0xC9, 0, 8], ORACLE.original_app_at);
    change(internal);
    unit.chips["internal.bin"] = internal;
    try { return await newUnit(); } finally { unit.chips["internal.bin"] = ours; }
  }

  return {originalUnit, unit, DirectPort, VirtualClock, FakePort, FakeSerial, MemDir, Rig, settle, newUnit};
}
