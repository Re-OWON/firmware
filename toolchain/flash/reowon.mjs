#!/usr/bin/env node
// The command line tool of the RAM loader, on the same core as the web page (rl_wire.js, rl_session.js). It writes to the
// scope only with a pin (the text of ramloader.pin) and a backup, both named on the command line. Reads: the scope over the loader's
// serial port, the files it is given. Writes: the backup folder of `backup`; the flash of the scope with `install`, `update` and `restore`. `start` is in rl_start_node.mjs.
// Exit codes: 0 done, 1 a failure or a stop (Ctrl-C, SIGTERM) told in one sentence on stderr, 2 a wrong command line.
import {readFile} from "node:fs/promises";
import {parseArgs} from "node:util";
import RLWire from "./rl_wire.js";
import RLSession from "./rl_session.js";
import RLRestore from "./rl_restore.js";
import {DiskFolder, NodeSerialPort, serialBinding, stopSignal} from "./rl_node.mjs";
import {startCommand} from "./rl_start_node.mjs";

const USAGE = `usage: reowon.mjs [--port PATH] COMMAND
  start IMAGE [--console PATH] [--dry]
               take the RAM loader image to one scope and start it; the starter is found by its USB id:
               the running app, the scope in rescue mode, or a scope with the original firmware V8.8.2
  status       what the loader says about itself and the scope
  backup DIR   every memory of the scope as files in DIR, manifest.json last
  install --backup DIR --pin FILE --boot FILE (--app FILE | --upp FILE) [more files]
               the bootloader and the app together, as the first install on the original firmware needs them
  update --backup DIR --pin FILE [files]
               any of the files; the scope is restarted at the end when the bootloader is among them
               (install and update do not write a bootloader again that the scope has already)
  restore ORIGINAL_DIR --backup DIR --pin FILE
               back to the original firmware: the bootloader, the app and FPGA slot A out of ORIGINAL_DIR, the backup
               taken before the first install of this scope; switch the scope off and on after it
--port PATH    the loader's serial port (default: the one with the loader's USB id)
For install, update and restore:
--backup DIR   a backup of this scope as it is now, taken with the backup command
--pin FILE     the pin of the loader image that runs (ramloader.pin); without it nothing is written
--upp FILE     a REOWON.UPP: the app and, when it holds one, the image of FPGA slot A
--boot, --app, --fpga-a, --fpga-b, --drive FILE   the file for one area
--unfreeze     the switch for FPGA slot B, the frozen fallback: --fpga-b needs it`;

const AREA_OPTIONS = {boot: "boot", app: "app", "fpga-a": "fpga_a", "fpga-b": "fpga_b", drive: "drive"};       // option -> area
const TEXT = {type: "string"};
const WRITE_OPTIONS = {backup: TEXT, pin: TEXT, upp: TEXT, unfreeze: {type: "boolean"}, ...Object.fromEntries(Object.keys(AREA_OPTIONS).map((name) => [name, TEXT]))};

function statusText(hello, status, image) {
  const hex = (n) => RLWire.hex8(n);
  const rows = Object.values(hello.areas).map((r) => `  ${RLWire.AREA_NAMES[r.code].padEnd(8)} start 0x${hex(r.start)} length ${String(r.length).padStart(8)} ` +
    `unit ${String(r.unitBytes).padStart(6)} access ${r.access}`);
  return [
    `Loader version ${hello.version}, battery ${status.batteryMv} mV, chip id ${hex(hello.chipId)}.`,
    `Loader image: ${image ? RLWire.imageText(image) : "the loader does not name it, so it is not the pinned one"}.`,
    `Unfinished areas: ${hello.unfinishedNames().join(", ") || "none"}.`,
    `Session phase ${status.phase}${status.area ? ` in ${status.area} at offset ${status.nextOffset}` : ""}.`,
    ...rows].join("\n");
}

async function fileBytes(path) {
  try { return new Uint8Array(await readFile(path)); } catch (err) { throw new RLWire.Failure(`The file ${path} cannot be read (${err.code}).`); }
}

// What install and update need from the disk. Everything that can be judged without the scope is judged here, before the port is opened.
async function writeInput(options) {
  const pin = options.pin === undefined ? null : new TextDecoder().decode(await fileBytes(options.pin));
  RLWire.parsePin(pin);
  if (options.backup === undefined) throw new RLWire.Failure("No backup given: take one with 'backup DIR' and name its folder with --backup DIR.");
  const backup = await new DiskFolder(options.backup).readAll();
  await RLSession.wholeBackup(backup, options.backup);
  const files = [];
  for (const [name, area] of Object.entries(AREA_OPTIONS)) {
    if (options[name] !== undefined) files.push({area, name: options[name], blob: await fileBytes(options[name])});
  }
  if (options.upp !== undefined) {
    const blob = await fileBytes(options.upp);
    for (const area of RLSession.updateFileAreas(options.upp, blob)) {
      if (files.some((file) => file.area === area)) throw new RLWire.Failure(`${options.upp} and a file of its own are both given for ${RLSession.AREA_LABEL[area]}.`);
      files.push({area, name: options.upp, blob});
    }
  }
  return {pin, backup, files};
}

async function write(session, options, {backup, files}) {
  const plan = session.planUpdate(files, options.unfreeze);
  await session.link.requirePinnedImage();
  await session.prove(await RLSession.verifyBackup(backup, session.hello, options.backup));
  const written = await session.update(plan, options.unfreeze, (item) => console.log(
    `Wrote ${item.length} bytes to ${RLSession.AREA_LABEL[item.area]}; the loader confirmed the CRC-32 ${RLWire.hex8(item.crc32)}.`));
  if (!written.length) return "The bootloader of this file is already in the scope: nothing was written; the loader still runs.";
  return plan.some((item) => item.area === "boot") ? "All files are written; the scope was restarted." : "All files are written; the loader still runs.";
}

/* What an install or update has written, from the steps its Session tells (`hear`), and what to do when it is stopped there (`sentence`).
   `files`: how many it has to write, without a bootloader that is there already. */
class Writes {
  constructor() { this.files = 0; this.done = []; this.unfinished = null; }

  hear({what, area, done, total}) {
    if (what === "boot-present") this.files -= 1;
    else if (what === "commit-sent") this.unfinished = "boot";
    else if (what === "commit-confirmed") this.finish("boot");
    else if (what === "check" && done === total) this.unfinished = area;            // the first piece of its WRITE is the next request
    else if (what === "write" && done === total) this.finish(area);
  }

  finish(area) { this.done.push(area); this.unfinished = null; }

  // A write into the internal flash changes it, so the backup is no proof any more. The same command then writes what is missing.
  sentence() {
    const {done, unfinished} = this, internal = ["boot", "app"].some((area) => area === unfinished || done.includes(area));
    if (unfinished === "boot") {
      return "Stopped while the loader writes the bootloader, which may be unfinished: do not switch the scope off, wait a little, take a new backup " +
        "into another folder and run the same command again with it.";
    }
    if (unfinished === null && !done.length) return "Stopped before the first write: nothing was written; leave the scope switched on and run the same command again.";
    if (done.length === this.files) return "Stopped after the last file: all files are written; switch the scope off and on.";
    const where = unfinished === null ? `after writing ${done.map((area) => RLSession.AREA_LABEL[area]).join(", ")}`
      : `while writing ${RLSession.AREA_LABEL[unfinished]}, which is unfinished now`;
    const again = internal ? ", take a new backup into another folder and run the same command again with it" : " and run the same command again";
    return `Stopped ${where}: leave the scope switched on${again}.`;
  }
}

// What `restore` needs from the disk: both backups, judged before the port is opened.
async function restoreInput(options, dir) {
  const pin = options.pin === undefined ? null : new TextDecoder().decode(await fileBytes(options.pin));
  RLWire.parsePin(pin);
  const original = await new DiskFolder(dir).readAll(), backup = await new DiskFolder(options.backup).readAll();
  await RLRestore.checkFiles(original, dir, backup, options.backup);
  return {pin, original, backup, log: new RLRestore.RestoreLog(`reowon.mjs restore ${dir} --backup NEW_DIR --pin ${options.pin}`)};
}

async function restoreRun(session, options, {original, backup}, dir) {
  const plan = await RLRestore.planRestore(session, original, dir, backup, options.backup);
  return RLRestore.restore(session, plan, (item) => console.log(
    `Wrote ${item.length} bytes of the original firmware to ${RLSession.AREA_LABEL[item.area]}; the loader confirmed the CRC-32 ${RLWire.hex8(item.crc32)}.`));
}

const STOPPED = "Stopped: nothing was written to the scope.";
const STOPPED_START = "Stopped: the loader may not run yet; run start again, and switch the scope off and on before it if the scope does not answer.";

const hasApp = (options) => options.app !== undefined || options.upp !== undefined;
const hasFile = (options) => options.upp !== undefined || Object.keys(AREA_OPTIONS).some((name) => options[name] !== undefined);

/* `operands`: how many; `options`: those beside --port; `complete`: whether the options make a command; `input`: what is read from the disk
   before the port is opened ({pin} is the port's); `run` gives the last text. */
const COMMANDS = {
  status: {operands: 0, options: {}, async run(session) {
    return statusText(session.hello, await session.status(), await session.link.image());
  }},
  backup: {operands: 1, options: {}, async run(session, _options, _input, dir) {
    const record = await session.backup(new DiskFolder(dir));
    return `Backup of ${Object.keys(record.files).length} files with manifest.json written to ${dir}; the loader's CRC-32 of a second read equals the stored bytes.`;
  }},
  install: {operands: 0, options: WRITE_OPTIONS, complete: (options) => options.boot !== undefined && hasApp(options), input: writeInput, run: write},
  update: {operands: 0, options: WRITE_OPTIONS, complete: hasFile, input: writeInput, run: write},
  restore: {operands: 1, options: {backup: TEXT, pin: TEXT}, complete: (options) => options.backup !== undefined, input: restoreInput, run: restoreRun},
};

// {command, operands, options}, or null for a command line that is not in USAGE.
function commandLine(argv) {
  let parsed;
  try { parsed = parseArgs({args: argv, options: {port: TEXT, ...WRITE_OPTIONS}, allowPositionals: true}); } catch (err) { return null; }
  const [name, ...operands] = parsed.positionals, options = parsed.values;
  if (!Object.hasOwn(COMMANDS, name ?? "")) return null;
  const command = COMMANDS[name], allowed = Object.keys(options).every((option) => option === "port" || Object.hasOwn(command.options, option));
  const known = allowed && command.operands === operands.length && !Object.values(options).includes("") && (!command.complete || command.complete(options));
  return known ? {command, operands, options} : null;
}

// A long step is told at its end; the loader's own write of the bootloader before it begins. A bootloader that is there already and is
// the only file is told by the end of the command.
function tellProgress(step) {
  if (step.what === "boot-present") {
    if (!step.alone) console.log(`The bootloader of this file is already in the scope (CRC-32 ${RLWire.hex8(step.crc32)}): it is not written again.`);
  } else if (step.what === "commit-sent") console.log(`The loader writes the bootloader (at most ${Math.ceil(step.deadlineS)} s): do not switch the unit off.`);
  else if (step.total !== undefined && step.done === step.total) console.log(`${step.what === "read" ? "" : `${step.what} `}${step.area}: 100%`);
}

// `start` has ports of its own and writes no flash: a stop ends the process, which closes them.
async function startOrStop(argv, signal) {
  const stopped = () => { console.error(STOPPED_START); process.exit(1); };
  signal.addEventListener("abort", stopped);
  try { return await startCommand(argv); } finally { signal.removeEventListener("abort", stopped); }
}

async function main(argv) {
  const signal = stopSignal(), started = await startOrStop(argv, signal);
  if (started !== null) return started;
  const line = commandLine(argv);
  if (line === null) { console.error(USAGE); return 2; }
  const {command, operands, options} = line;
  let port = null, writes = command.input ? new Writes() : null;       // `writes`: what a stop or a fault leaves
  try {
    const input = command.input ? await command.input(options, ...operands) : null;
    port = new NodeSerialPort(await serialBinding(), options.port, input && input.pin, signal);
    if (input && input.log) writes = input.log;
    else if (writes) writes.files = input.files.length;
    await port.reopen();
    const session = new RLSession.Session(port, port, (step) => { tellProgress(step); if (writes) writes.hear(step); });
    await session.connect();
    console.log(await command.run(session, options, input, ...operands));
    return 0;
  } catch (err) {
    if (err === signal.reason) console.error(writes ? writes.sentence() : STOPPED);
    else if (err instanceof RLWire.Failure && writes && writes.fault && port) console.error(writes.fault(err.message));
    else console.error(err instanceof RLWire.Failure || err.code ? err.message : err.stack);       // a stack is a fault of this tool
    return 1;
  } finally { if (port) await port.close(); }
}

process.exitCode = await main(process.argv.slice(2));
