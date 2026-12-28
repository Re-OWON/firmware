// What the cases of the page tests share: the page's own core (the files its script tags name) on the engine of the loader (ramloader-host, a unit
// of ramloader/host/engine_unit.mjs) through the fakes of ramloader_page_rig.mjs, a page connected to a unit, and the run of the cases.
// ramloader_page_test.py gives the arguments: HTML path, oracle JSON path, path of ramloader-host, a directory for its chip files. Opens no port.
import {readFileSync, writeSync} from "node:fs";
import {createHash} from "node:crypto";
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {makeHarness, hex, unhex, blob, bootBlob} from "./ramloader_page_rig.mjs";

const [htmlPath, oraclePath, program, chipDir] = process.argv.slice(2);
export const ORACLE = JSON.parse(readFileSync(oraclePath, "utf8"));
export const html = readFileSync(htmlPath, "utf8");
// The page loads the core from these files, in this order, and holds the drawing and its pin line itself; the test runs the same files.
const CORE_FILES = ["rl_wire.js", "rl_session.js", "rl_restore.js", "rl_start.js",
  "../ramlaunch/stock_stream.js", "../ramlaunch/stock_web_transport.js", "rl_stock.js", "rl_page_start.js", "rl_page_state.js"];
assert.deepEqual([...html.matchAll(/<script(?: src="(.*?)")?>/g)].map((m) => m[1]), [...CORE_FILES, undefined]);
export const PAGE_PIN = /^const LOADER_PIN = '(.*)';$/m.exec(html)[1];       // the pin of the image of ramloader-host (page_for_the_program)
assert.match(html, /new RL\.Controller\(\{[^}]*\bpin: LOADER_PIN\b/, "the page gives its pin to the Controller");

// the unit with the engine of the loader, the virtual clock, the fake navigator.serial and the fake folder: ramloader_page_rig.mjs (shared with the shots)
export const {originalUnit, unit, DirectPort, MemDir, newUnit} = makeHarness({RL, ORACLE, program, dir: chipDir});

// The sizes of the unit as its HELLO gives them: the asserts below take them from here.
await newUnit();
export const {DRIVE, SLOT_A, GAP, SLOT_B} = await (async () => {
  const port = new DirectPort(), session = new RL.Session(port.transport, port, () => {}, () => "");
  await session.connect();
  const length = (name) => session.hello.row(name).length;
  return {DRIVE: length("drive"), SLOT_A: length("fpga_a"), GAP: length("gap"), SLOT_B: length("fpga_b")};
})();

// ---------------------------------------------------------------- helpers
export const COMMAND_WORDS = /\b(HELLO|READ|CHECK|WRITE|BOOT|COMMIT|STATUS|RESET|OFF|PROOF)\b|\bCRC\b(?!-)|--|\bunfreeze\b|run the command/;
// A sentence for the user: one line, ends with a full stop, no frame name, no command line word.
export function plain(text) {
  assert.ok(typeof text === "string" && text.length > 0, "an empty sentence");
  assert.ok(!text.includes("\n") && text.endsWith("."), `not one plain sentence: ${text}`);
  assert.ok(!COMMAND_WORDS.test(text) && !text.includes("%"), `a frame name or command line word in: ${text}`);
  return text;
}

export async function raises(Kind, fn, ...words) {
  try { await fn(); } catch (err) {
    assert.ok(err instanceof Kind, `expected ${Kind.name}, got ${err && err.constructor.name}: ${err && err.message}`);
    plain(err.message);
    for (const word of words) assert.ok(err.message.includes(word), `${JSON.stringify(word)} is not in: ${err.message}`);
    return err;
  }
  assert.fail(`no ${Kind.name}`);
}

export const DATE = () => "2026-12-26T00:00:00+00:00";
export const sessionOn = async (port = new DirectPort(), progress = () => {}) => { const s = new RL.Session(port.transport, port, progress, DATE); await s.connect(); return s; };

// A session that has taken a backup of its unit into `dir` and shown it to the loader as proof (what the page does before a write).
export async function provenSession(port = new DirectPort(), dir = new MemDir(), progress = () => {}) {
  const session = await sessionOn(port, progress);
  const store = new RL.FolderStore(dir);
  const record = await session.backup(store);
  await session.prove(await RL.verifyBackup(await store.readAll(), session.hello, "the folder", record.files));
  return {session, port, dir, record};
}
export const fresh = async () => { await unit.call({op: "new"}); return new DirectPort(); };
export const sha256 = (bytes) => createHash("sha256").update(bytes).digest("hex");
export const crcHex = (bytes) => RL.hex8(RL.crc32(bytes));

// ---------------------------------------------------------------- the cases
const CASES = [];
export const test = (name, fn) => CASES.push([name, fn]);
export const same = assert.deepEqual;

// ---- the Web Serial adapter over the fake navigator.serial (DONE 1)
export async function webPort(rig) {
  const port = new RL.WebSerialPort(rig.serial, rig.clock, PAGE_PIN);
  await port.choose();
  await rig.run(port.open());
  return port;
}

export async function webSession(rig, progress = () => {}) {
  const port = await webPort(rig);
  const session = new RL.Session(port.transport, port, progress, DATE);
  await rig.run(session.connect());
  return {port, session};
}

export const UNIT64K = 65536;
export const PIECE = RL.WIRE.PIECE_BYTES;
export const bytesOf = (area, offset, length) => unit.query("bytes", {area, offset, length});

// ---- the update file and a whole update (DONE 1: REOWON.UPP app, fpga_a, boot refused; update order)
export const UPP_GOOD = () => unhex(ORACLE.upp_cases.find((c) => c.name === "app and fpga").hex);

// ---- the same over WebSerialPort and the Rig: streams, timers and the clock of the page's adapter
export async function webProven(rig, progress = () => {}) {
  const {port, session} = await webSession(rig, progress);
  const dir = new MemDir(), store = new RL.FolderStore(dir);
  const record = await rig.run(session.backup(store));
  const crc = await RL.verifyBackup(await store.readAll(), session.hello, "the folder", record.files);
  await rig.run(session.prove(crc));
  return {port, session, dir};
}

// ---- the Controller over the Rig (WebSerialPort, streams, virtual clock) against the engine
export const fileOf = (name, bytes) => ({name, arrayBuffer: async () => Uint8Array.from(bytes).buffer});
export const unreadable = (name) => ({name, arrayBuffer: async () => { throw new DOMException("The requested file could not be read.", "NotReadableError"); }});

// `core`: the page's core, or a changed copy of it that a case must notice.
export function controllerOn(rig, options = {}, core = RL) {
  const downloads = [], watch = {warnings: new Set(), commit: [], busy: new Set()};
  const c = new core.Controller({serial: rig.serial, clock: rig.clock, folderSupported: true, download: (name, data) => downloads.push([name, data]),
    date: DATE, pin: PAGE_PIN, onChange: (s) => {
      const warning = core.leaveWarning(s);
      if (warning) watch.warnings.add(warning);
      if (s.busy) watch.busy.add(s.busy);
      if (watch.commit[watch.commit.length - 1] !== s.afterCommit) watch.commit.push(s.afterCommit);
    }, ...options});
  return Object.assign(c, {downloads, watch});
}

export const ok = (result) => { assert.equal(result.ok, true, `expected ok: ${result.text}`); return result; };
export const blockedWith = (result, ...words) => {
  assert.deepEqual([result.ok, result.blocked], [false, true]);
  plain(result.text);
  for (const word of words) assert.ok(result.text.includes(word), `${word} is not in: ${result.text}`);
};

// A page connected to a fresh unit.
export async function connectedPage(options = {}) {
  const rig = await newUnit(), c = controllerOn(rig, options);
  ok(await rig.run(c.connect()));
  return {rig, c};
}

// ... and with its backup taken into a folder, read back, shown to the loader.
export async function provenPage(options = {}) {
  const {rig, c} = await connectedPage(options), dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(c.state.backup, "proven");
  return {rig, c, dir};
}

// What the unit was asked: the counts of every kind of request, and the bytes sent over the port.
export const asked = async (rig) => ({executed: await unit.query("executed"), sent: rig.written.length, programmed: await unit.query("programmed")});

// ---- RL-D10C in the page: COMMIT is never repeated in a new session, a lost link from COMMIT on goes one way, every WRITE piece has the erase deadline
export const COMMIT_WORDS = ["CRC-32 of the bootloader", "do not restart the unit or switch it off"];
export async function bootPage(size, seed) {
  const page = await provenPage(), image = bootBlob(size, seed);
  ok(await page.c.chooseFile("boot", fileOf("boot.bin", image)));
  ok(page.c.setBootConfirmed(true));
  return {...page, image};
}

export const kindsSent = (rig) => rig.written.map((frame) => RL.KIND_NAMES[frame[4]]);


// ---- sentences that more than one file of cases compares
export const SWITCHED = "Switch the scope off and on: it then runs the new firmware.";
export const RESTARTED = "The scope restarted and runs the Re:OWON firmware. You can unplug it.";
export const NO_FIRMWARE = "The scope has a new bootloader but no complete firmware: do not switch it off.";
export const REST_LEFT = "Take a new backup into another folder, then press Install: the rest is written.";

// ---------------------------------------------------------------- run
const CASE_SECONDS = 100;           // a case takes a few seconds; below NODE_SECONDS of ramloader_page_test.py
const say = (text) => writeSync(1, text);

// `fn` or, after CASE_SECONDS, a failure: a case may wait for something that never comes.
async function inTime(fn) {
  let timer;
  const late = new Promise((resolve, reject) => { timer = setTimeout(() => reject(Object.assign(new Error(`no end after ${CASE_SECONDS} s`), {hangs: true})), CASE_SECONDS * 1000); });
  try { await Promise.race([fn(), late]); } finally { clearTimeout(timer); }
}

/* Runs the cases (RL_PAGE_CASE = a part of the names) and ends the process. The name is out before its case starts, so it is the last line when
   the whole run is stopped; a case that hangs ends the run, because the unit is still in its hands. */
export async function runCases() {
  const started = performance.now(), chosen = CASES.filter(([name]) => name.includes(process.env.RL_PAGE_CASE || ""));
  let failures = 0, ran = 0;
  for (const [name, fn] of chosen) {
    const t0 = performance.now();
    ran++;
    say(`${name} ... `);
    try { await inTime(fn); say(`ok ${((performance.now() - t0) / 1000).toFixed(2)} s\n`); } catch (err) {
      failures++; say(`FAIL\n${err && err.stack || err}\nFAIL ${name}\n`);
      if (err && err.hangs) break;
    }
  }
  say(`ramloader_page_test: ${ran - failures} of ${chosen.length} cases passed (${CASES.length} in the files) in ${((performance.now() - started) / 1000).toFixed(1)} s\n`);
  if (!failures) await unit.close();
  process.exit(failures || !ran ? 1 : 0);
}
