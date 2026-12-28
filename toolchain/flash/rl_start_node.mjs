// The command `start IMAGE` of the command line tool (reowon.mjs): finds the port of our app or of our bootloader (the rescue), takes the
// loader image over it and starts it (rl_start.js), then finds the loader's port and says HELLO.
// Reads: the image file, the list of serial ports. Writes: the console of the starter; nothing with --dry.
// The serial package comes from toolchain/package.json (`npm ci` in toolchain/).
import {access, readFile, realpath} from "node:fs/promises";
import {parseArgs} from "node:util";
import RLWire from "./rl_wire.js";
import RLStart from "./rl_start.js";
import {NodeSerialPort, serialBinding} from "./rl_node.mjs";

const {Failure, LinkLost, USB, reasonOf} = RLWire;
const {START, STARTERS} = RLStart;

const USAGE = `usage: reowon.mjs [--port PATH] start IMAGE [--console PATH] [--dry]
  start IMAGE      the RAM loader image to the running app, or to the scope in rescue mode, and start it
  --console PATH   the serial port of the app or the rescue (default: the one with its USB id, the rescue first)
  --dry            check the image, tell the port and the expected time, send nothing
  --port PATH      the loader's serial port (default: the one with the loader's USB id)`;

// The listed ports ({path, vendorId, productId}, the ids as hex text) with this USB id.
const withId = (ports, usb) => ports.filter((p) => parseInt(p.vendorId, 16) === usb.vendor && parseInt(p.productId, 16) === usb.product);
const realPath = (path) => realpath(path).catch(() => path);

// {starter, paths}: a named port is the rescue's when its USB id says so, else the app's; without one the rescue's port when there is one,
// else the app's.
async function startPorts(named, ports) {
  const rescue = withId(ports, STARTERS.rescue.usb).map((p) => p.path);
  if (named !== null) {
    const same = (await Promise.all(rescue.map(realPath))).includes(await realPath(named));
    return {starter: same ? STARTERS.rescue : STARTERS.app, paths: [named]};
  }
  if (rescue.length) return {starter: STARTERS.rescue, paths: rescue};
  return {starter: STARTERS.app, paths: withId(ports, STARTERS.app.usb).map((p) => p.path)};
}

function onePath({starter, paths}) {
  if (paths.length === 1) return paths[0];
  const [port, next] = starter === STARTERS.app
    ? ["console port", "connect the unit with the app running, or name it with --console"]
    : ["serial port", "connect one unit in rescue mode, or name the port with --console"];
  throw new Failure(`${paths.length ? "More than one" : "No"} ${port} of the ${starter.name} was found: ${next}.`);
}

function dry(image, chosen, say) {
  const lines = RLStart.checked(image);
  say(`Image checked: ${image.length} bytes, ${lines.length} lines of up to ${START.LINE_BYTES} bytes.`);
  const path = onePath(chosen);
  say(`Starter: the ${chosen.starter.name}, port ${path}. Expected time: transfer about ${(lines.length * START.LINE_PLAN_S).toFixed(0)} s (a planning ` +
    `figure of ${START.LINE_PLAN_S.toFixed(2)} s per line, not measured), then up to ${START.LOADER_WAIT_S} s for the loader's port.`);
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
  const starterPort = new NodeSerialPort(binding, onePath(chosen));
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
