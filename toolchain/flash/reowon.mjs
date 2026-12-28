#!/usr/bin/env node
// The command line tool of the RAM loader, on the same core as the web page (rl_wire.js, rl_session.js). It has no pinned loader image, so
// it writes nothing to the scope. Reads: the scope over the loader's serial port. Writes: the backup folder it is given.
// Exit codes: 0 done, 1 a failure told in one sentence on stderr, 2 a wrong command line.
import {parseArgs} from "node:util";
import RLWire from "./rl_wire.js";
import RLSession from "./rl_session.js";
import {DiskFolder, NodeSerialPort, serialBinding} from "./rl_node.mjs";

const USAGE = `usage: reowon.mjs [--port PATH] COMMAND
  status       what the loader says about itself and the scope
  backup DIR   every memory of the scope as files in DIR, manifest.json last
--port PATH    the loader's serial port (default: the one with the loader's USB id)`;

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

const COMMANDS = {
  status: {operands: 0, async run(session) {
    return statusText(session.hello, await session.status(), await session.link.image());
  }},
  backup: {operands: 1, async run(session, dir) {
    const record = await session.backup(new DiskFolder(dir));
    return `Backup of ${Object.keys(record.files).length} files with manifest.json written to ${dir}; the loader's CRC-32 of a second read equals the stored bytes.`;
  }},
};

// {command, operands, port}, or null for a command line that is not in USAGE.
function commandLine(argv) {
  let parsed;
  try { parsed = parseArgs({args: argv, options: {port: {type: "string"}}, allowPositionals: true}); } catch (err) { return null; }
  const [name, ...operands] = parsed.positionals;
  const known = Object.hasOwn(COMMANDS, name ?? "") && COMMANDS[name].operands === operands.length && parsed.values.port !== "";
  return known ? {command: COMMANDS[name], operands, port: parsed.values.port ?? null} : null;
}

async function main(argv) {
  const line = commandLine(argv);
  if (line === null) { console.error(USAGE); return 2; }
  let port = null;
  try {
    port = new NodeSerialPort(await serialBinding(), line.port);
    await port.reopen();
    const session = new RLSession.Session(port, port, (p) => { if (p.done === p.total) console.log(`${p.area}: 100%`); });
    await session.connect();
    console.log(await line.command.run(session, ...line.operands));
    return 0;
  } catch (err) {
    console.error(err instanceof RLWire.Failure || err.code ? err.message : err.stack);       // a stack is a fault of this tool
    return 1;
  } finally { if (port) await port.close(); }
}

process.exitCode = await main(process.argv.slice(2));
