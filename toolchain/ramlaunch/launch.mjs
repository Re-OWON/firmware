#!/usr/bin/env node
// Load the RAM loader on a scope with stock firmware V8.8.2 from the command line: stock_stream.js on a serial port of this PC (Linux).
// RAM only, no flash write.
// usage: node launch.mjs RESIDENT.bin [--port DEVICE] [--dry | --no-usb-check]
//   --port          default: the only USB serial port with the scope's stock id 5345:1234
//   --dry           opens no port and needs no package: a stand-in answers *IDN?
//   --no-usb-check  do not wait for the loader on USB (test on a pseudo terminal)
// setup once: npm install (in this directory)
// exit 0 = the loader is on USB as 5345:1236 (--dry, --no-usb-check: all packets sent), 1 = not, 2 = bad arguments
import {existsSync, readdirSync, readFileSync, realpathSync} from "node:fs";
import {dirname, join} from "node:path";
import {parseArgs} from "node:util";
import stock from "./stock_stream.js";

const STOCK_ID = "5345:1234", LOADER_ID = "5345:1236", LOADER_WAIT_S = 20;
const pause = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** The USB serial ports of this PC with the USB id "vendor:product". */
function portsWithId(id) {
  return readdirSync("/sys/class/tty").filter((tty) => /^tty(USB|ACM)\d+$/.test(tty)).filter((tty) => {
    let dir;
    try { dir = realpathSync(`/sys/class/tty/${tty}/device`); } catch { return false; }
    while (dir.length > 1 && !existsSync(join(dir, "idVendor"))) dir = dirname(dir);
    try { return ["idVendor", "idProduct"].map((name) => readFileSync(join(dir, name), "ascii").trim()).join(":") === id; } catch { return false; }
  }).map((tty) => `/dev/${tty}`);
}

/** The transport of stock_stream.js on a serial port. */
async function serialTransport(path) {
  const {autoDetect} = await import("@serialport/bindings-cpp");
  const port = await autoDetect().open({path, baudRate: 115200});
  let received = [];
  (async () => {   // one read loop: a pending read cannot be taken back
    const buffer = Buffer.alloc(4096);
    for (;;) {
      const {bytesRead} = await port.read(buffer, 0, buffer.length);
      received.push(Buffer.from(buffer.subarray(0, bytesRead)));
    }
  })().catch(() => {});   // ends when the port is closed or the scope leaves the bus
  return {
    async send(bytes) { received = []; await port.write(Buffer.from(bytes)); await port.drain(); },   // the reply can come before receive()
    async receive(ms) { await pause(ms); return Uint8Array.from(Buffer.concat(received)); },
    close: () => port.close(),
  };
}

const dryTransport = {send: async () => {}, receive: async () => new TextEncoder().encode("OWON,DRY\n"), close: async () => {}};

let options, files;
try {
  ({values: options, positionals: files} = parseArgs({allowPositionals: true,
    options: {port: {type: "string"}, dry: {type: "boolean"}, "no-usb-check": {type: "boolean"}}}));
  if (files.length !== 1) throw new Error("one RESIDENT.bin is needed");
} catch (err) {
  console.error(`${err.message}\nusage: node launch.mjs RESIDENT.bin [--port DEVICE] [--dry | --no-usb-check]`);
  process.exit(2);
}

const t0 = performance.now();
const log = (text) => console.log(`+${((performance.now() - t0) / 1000).toFixed(3)} s  ${text}`);
try {
  let path = options.port;
  if (!path && !options.dry) {
    const found = portsWithId(STOCK_ID);
    if (found.length !== 1) throw new Error(`${found.length} serial ports have the USB id ${STOCK_ID} (${found.join(" ") || "none"}); use --port`);
    [path] = found;
  }
  const transport = options.dry ? dryTransport : await serialTransport(path);
  log(options.dry ? "dry run, no port" : `port ${path}`);
  const result = await stock.launch(transport, new Uint8Array(readFileSync(files[0])), {log});
  log(`${result.sent} of ${result.total} packets sent, last one: ${result.last}`);
  await transport.close().catch(() => {});
} catch (err) {
  console.log(`VERDICT launch FAIL: ${err.message}`);
  process.exit(1);
}
if (options.dry || options["no-usb-check"]) { console.log("VERDICT send PASS (loader not checked)"); process.exit(0); }
for (let i = 0; i < LOADER_WAIT_S * 5; i++, await pause(200)) {
  const [path] = portsWithId(LOADER_ID);
  if (path) { console.log(`VERDICT launch PASS: the RAM loader is on ${path}`); process.exit(0); }
}
console.log(`VERDICT launch FAIL: no serial port with the USB id ${LOADER_ID} within ${LOADER_WAIT_S} s`);
process.exit(1);
