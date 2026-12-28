// The command `start IMAGE` of the command line tool (reowon.mjs): finds the port of our app or of our bootloader (the rescue), takes the
// loader image over it and starts it (rl_start.js), then finds the loader's port and says HELLO.
// Reads: the image file, the list of serial ports. Writes: the console of the starter; nothing with --dry.
// The serial package comes from toolchain/package.json (`npm ci` in toolchain/).
import {access, readFile, realpath} from "node:fs/promises";
import {parseArgs} from "node:util";
import RLWire from "./rl_wire.js";
import RLStart from "./rl_start.js";
import stockStream from "../ramlaunch/stock_stream.js";
import {NodeSerialPort, serialBinding} from "./rl_node.mjs";

const {Failure, LinkLost, USB, reasonOf} = RLWire;
const {START, STARTERS} = RLStart;

// The third starter: a scope on the original firmware, started through stock_stream.js. `stock` marks the two paths (console / stream) apart.
const STOCK = {name: "scope with the original firmware", usb: {vendor: USB.vendor, product: 0x1234}, stock: true};
const STOCK_BAUD = 115200;        // the original firmware's USB-CDC rate (docs/50-stock-ram-launch.md)
const STOCK_IDN_MS = 1500;        // a reply to *IDN? is expected within this (docs/50-stock-ram-launch.md)
const STOCK_IDN = /^OWON,HDS307S,[^,]*,V8\.8\.2$/;    // the original firmware's *IDN? answer, a host-visible format (docs/16-usb-scpi.md)
// A real clock for the loader wait, in seconds; the console starters use their NodeSerialPort for this.
const clock = {now: () => performance.now() / 1000, sleep: (seconds) => new Promise((resolve) => setTimeout(resolve, seconds * 1000))};

const USAGE = `usage: reowon.mjs [--port PATH] start IMAGE [--console PATH] [--dry]
  start IMAGE      take the RAM loader image to one scope and start it; the starter is found by its USB id:
    the app        the scope running our app
    the rescue     the scope in our bootloader's rescue mode
    the original   a scope with the original firmware V8.8.2, started through stock_stream.js
  --console PATH   the serial port of the starter (default: its own id; the app or the rescue first, then the original firmware)
  --dry            check the image, tell the starter and port and the expected time, send nothing
  --port PATH      the loader's serial port (default: the one with the loader's USB id)`;

// The listed ports ({path, vendorId, productId}, the ids as hex text) with this USB id.
const withId = (ports, usb) => ports.filter((p) => parseInt(p.vendorId, 16) === usb.vendor && parseInt(p.productId, 16) === usb.product);
const realPath = (path) => realpath(path).catch(() => path);

// {starter, paths}. A named port is taken as whichever starter owns its USB id, else the app's. Without one: our own firmware first (the
// rescue, then the app), or a scope with the original firmware; the two are refused together, as it cannot be told which to start.
async function startPorts(named, ports) {
  const rescue = withId(ports, STARTERS.rescue.usb).map((p) => p.path);
  const stock = withId(ports, STOCK.usb).map((p) => p.path);
  if (named !== null) {
    const real = await realPath(named);
    const owns = async (paths) => (await Promise.all(paths.map(realPath))).includes(real);
    const starter = await owns(stock) ? STOCK : await owns(rescue) ? STARTERS.rescue : STARTERS.app;
    return {starter, paths: [named]};
  }
  const app = withId(ports, STARTERS.app.usb).map((p) => p.path);
  const ours = rescue.length ? {starter: STARTERS.rescue, paths: rescue} : app.length ? {starter: STARTERS.app, paths: app} : null;
  if (stock.length && ours) {
    throw new Failure(`Two starters are connected at once (the ${ours.starter.name} and a ${STOCK.name}): disconnect all but one, or name one with --console.`);
  }
  if (stock.length) return {starter: STOCK, paths: stock};
  return ours ?? {starter: STARTERS.app, paths: []};
}

function onePath({starter, paths}) {
  if (paths.length === 1) return paths[0];
  const [port, next] = starter.stock ? ["serial port", "connect one scope on the original firmware, or name its port with --console"]
    : starter === STARTERS.app ? ["console port", "connect the unit with the app running, or name it with --console"]
    : ["serial port", "connect one unit in rescue mode, or name the port with --console"];
  throw new Failure(`${paths.length ? "More than one" : "No"} ${port} of the ${starter.name} was found: ${next}.`);
}

function dry(image, chosen, say) {
  const path = onePath(chosen);
  if (chosen.starter.stock) {
    say(`Image checked: ${image.length} bytes.`);
    say(`Starter: the ${chosen.starter.name}, port ${path}. Expected time: the loader stream over USB (not measured), then up to ` +
      `${START.LOADER_WAIT_S} s for the loader's port.`);
    return;
  }
  const lines = RLStart.checked(image);
  say(`Image checked: ${image.length} bytes, ${lines.length} lines of up to ${START.LINE_BYTES} bytes.`);
  say(`Starter: the ${chosen.starter.name}, port ${path}. Expected time: transfer about ${(lines.length * START.LINE_PLAN_S).toFixed(0)} s (a planning ` +
    `figure of ${START.LINE_PLAN_S.toFixed(2)} s per line, not measured), then up to ${START.LOADER_WAIT_S} s for the loader's port.`);
}

// A {send, receive} transport over an open serial port for stock_stream.js: one send is one USB transfer (drain), receive gathers for `ms`.
function stockTransport(port) {
  let received = [];
  (async () => {   // one read loop: a pending read cannot be taken back
    const buffer = Buffer.alloc(4096);
    for (;;) { const {bytesRead} = await port.read(buffer, 0, buffer.length); received.push(Buffer.from(buffer.subarray(0, bytesRead))); }
  })().catch(() => {});   // ends when the port is closed or the scope leaves the bus
  return {
    async send(bytes) { received = []; await port.write(Buffer.from(bytes)); await port.drain(); },
    async receive(ms) { await clock.sleep(ms / 1000); return Uint8Array.from(Buffer.concat(received)); },
  };
}

// Send *IDN? and check the original firmware V8.8.2 answered, before any packet of the stream; a Failure in one sentence otherwise.
async function identifyStock(transport) {
  await transport.send(new TextEncoder().encode("*IDN?"));
  const reply = new TextDecoder().decode(await transport.receive(STOCK_IDN_MS)).trim();
  if (STOCK_IDN.test(reply)) return;
  throw new Failure(reply
    ? `The scope answered *IDN? with ${JSON.stringify(reply)}, which is not the original firmware V8.8.2; nothing was sent.`
    : `The scope did not answer *IDN? within ${STOCK_IDN_MS / 1000} s; it may not be the original firmware, and nothing was sent.`);
}

// Take `image` to a scope on the original firmware (stock_stream.js), then wait for the loader and say HELLO, as for the other starters.
async function stockStart(image, path, line, binding, say) {
  let port;
  try { port = await binding.open({path, baudRate: STOCK_BAUD}); } catch (err) {
    throw new Failure(`The scope with the original firmware cannot be opened at ${path} (${reasonOf(err)}): connect it, or name its port with --console.`);
  }
  const transport = stockTransport(port);
  let loaderPort = null;
  try {
    await identifyStock(transport);
    try { await stockStream.launch(transport, image, {log: say}); } catch (err) {
      throw new Failure(`The scope stopped taking the loader stream (${reasonOf(err)}): switch the scope off and on again, then run start again.`);
    }
    const loader = {
      release: () => port.close().catch(() => {}),
      find: async () => (line.port === null ? withId(await binding.list(), USB)
        : access(line.port).then(() => [{path: line.port}], () => [])),
      connect: (found) => { loaderPort = new NodeSerialPort(binding, found.path); return RLStart.connectLoader(loaderPort); },
    };
    await RLStart.reachLoader({clock, say, loader});
  } finally {
    await port.close().catch(() => {});
    if (loaderPort) await loaderPort.close();
  }
}

async function readImage(path) {
  try { return new Uint8Array(await readFile(path)); } catch (err) { throw new Failure(`The image ${path} cannot be read (${reasonOf(err)}).`); }
}

// {image, console, port, dry} of a `start` command line, null for a wrong one, undefined for another command.
function commandLine(argv) {
  const options = {port: {type: "string"}, console: {type: "string"}, dry: {type: "boolean"}};
  if (parseArgs({args: argv, options, allowPositionals: true, strict: false}).positionals[0] !== "start") return undefined;
  let parsed;
  try { parsed = parseArgs({args: argv, options, allowPositionals: true}); } catch (err) { return null; }
  const {port = null, console: named = null, dry: only = false} = parsed.values;
  return parsed.positionals.length === 2 && port !== "" && named !== "" ? {image: parsed.positionals[1], console: named, port, dry: only} : null;
}

async function run(line, binding, say) {
  const image = await readImage(line.image);
  RLStart.checked(image);                                     // a bad image is told before a port is looked for
  const chosen = await startPorts(line.console, await binding.list());
  if (line.dry) { dry(image, chosen, say); return; }
  const path = onePath(chosen);
  if (chosen.starter.stock) { await stockStart(image, path, line, binding, say); return; }
  const starterPort = new NodeSerialPort(binding, path);
  let loaderPort = null;
  try {
    await starterPort.reopen().catch((err) => {
      if (!(err instanceof LinkLost)) throw err;
      throw new Failure(`The console of the ${chosen.starter.name} cannot be opened (${reasonOf(err)}): connect the unit with the app running or in ` +
        "rescue mode, or name the port with --console.");
    });
    const loader = {
      release: () => starterPort.close(),
      find: async () => (line.port === null ? withId(await binding.list(), USB)
        : access(line.port).then(() => [{path: line.port}], () => [])),
      connect: (port) => { loaderPort = new NodeSerialPort(binding, port.path); return RLStart.connectLoader(loaderPort); },
    };
    await RLStart.start(image, chosen.starter, {transport: starterPort, clock: starterPort, say, loader});
  } finally {
    await starterPort.close();
    if (loaderPort) await loaderPort.close();
  }
}

/** `argv`: the whole command line of the tool. Returns null when its command is not `start`, else the exit code: 0 the loader runs (or the
 *  dry run is told), 1 a failure told in one sentence, 2 a wrong command line. `binding`, `say`, `complain`: the serial package, stdout, stderr. */
export async function startCommand(argv, {binding = null, say = console.log, complain = console.error} = {}) {
  const line = commandLine(argv);
  if (line === undefined) return null;
  if (line === null) { complain(USAGE); return 2; }
  try {
    await run(line, binding ?? await serialBinding(), say);
    return 0;
  } catch (err) {
    complain(err instanceof Failure || err.code ? err.message : err.stack);       // a stack is a fault of this tool
    return 1;
  }
}
