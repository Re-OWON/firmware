"use strict";
/* The way back to the original firmware (ramloader/README.md "Way back"): the three streams out of the backup taken before the first
   install, what is refused before the first of them, and what a stop or a fault leaves. Loaded after rl_session.js, in the same two ways. */
const RLRestore = ((wire, core) => {
const {REASONS, crc32, hex8, view, Failure, Refused} = wire;
const {AREA_LABEL, RAM, FPGA_HEADER_BYTES, UNKNOWN_FLASH, isOwnFpgaImage, unfinishedAreas, wholeBackup, verifyBackup} = core;

const ORIGINAL_FLAG = 2;                                  // ramloader/src/protocol/request.rs ORIGINAL: on every CHECK and WRITE piece
/* Offsets in internal.bin. codeBytes, codeCrc: ramloader/src/formats.rs ORIGINAL_CODE_BYTES, ORIGINAL_CODE_CRC; appAt: app_start.rs
   ORIGINAL_APP_BASE; recordAt: layout.rs RECORD, the 16 bytes the loader erases and does not write. */
const ORIGINAL = {codeBytes: 0x8004, codeCrc: 0xD859BAE6, appAt: 0xC800, recordAt: 0x7CFF0, recordBytes: 16};
const BATTERY_FLOOR_MV = 3500;                            // ramloader/src/battery.rs: the floor of a write
const ORDER = ["fpga_a", "app", "boot"];                  // the loader takes the bootloader only after the app, in the same start of it

const NOT_ORIGINAL = (where, why) => `The backup in ${where} does not hold the original firmware (${why}): name the backup taken before the ` +
  "first install of this scope.";
const NOT_PRESENT = (where, how) => `The backup in ${where} is not this scope's flash as it is now: ${how}.`;
// How the user of the command line tool gives a new backup; a page gives its own words for both.
const TOOL_NEW_BACKUP = "take a new backup into another folder and name it with --backup";
const toolAgain = (command) => `take a new backup into another folder and run '${command}' with it`;
const RECORD_NOTE = (kept) => `The ${ORIGINAL.recordBytes} bytes at 0x0807CFF0 are not restored, they stay erased` +
  (kept ? "; the backup holds other bytes there" : " as they are in the backup");

// What can be judged without the scope: both backups whole, of one unit, and the first one with the original firmware in it.
async function checkFiles(original, originalWhere, now, nowWhere) {
  const first = await wholeBackup(original, originalWhere), second = await wholeBackup(now, nowWhere);
  for (const id of ["chip_id", "jedec_drive", "jedec_fpga"]) {
    if (first[id] !== second[id]) throw new Failure(`The backups in ${originalWhere} and ${nowWhere} are of two different units: nothing is written.`);
  }
  const internal = original["internal.bin"];
  if (internal.length < ORIGINAL.recordAt + ORIGINAL.recordBytes) throw new Failure(NOT_ORIGINAL(originalWhere, "its internal flash file is too short"));
  if (crc32(internal.subarray(0, ORIGINAL.codeBytes)) !== ORIGINAL.codeCrc) throw new Failure(NOT_ORIGINAL(originalWhere, "its bootloader is another one"));
}

/* The three streams [{area, start, data}] in the order of the loader, cut from the files of the original backup by the rows of HELLO. */
function streamsOf(original, hello) {
  const internal = original["internal.bin"], fpga = original["fpga.bin"];
  const appAt = hello.row("app").start - hello.row("internal").start, slotBytes = hello.row("fpga_a").length;
  const all = {
    fpga_a: {start: 0, data: fpga.subarray(0, slotBytes)},
    app: {start: ORIGINAL.appAt - appAt, data: internal.subarray(ORIGINAL.appAt, ORIGINAL.recordAt)},
    boot: {start: 0, data: internal.subarray(0, ORIGINAL.appAt)},
  };
  return ORDER.map((area) => ({area, ...all[area]}));
}

// The first 8 bytes of `vectors` are the stack pointer and the reset vector of an app of `length` bytes at the address `base`.
function startsApp(vectors, base, length) {
  const [stack, start] = [view(vectors).getUint32(0, true), view(vectors).getUint32(4, true)];
  return stack > RAM.start && stack <= RAM.end && start % 2 === 1 && start >= base + 8 && start < base + length;
}

/* Both backups against the unit that answers, the app of the original one against its place, the battery, then the present backup as
   proof to the loader. Nothing is written here; the answer is the plan of `restore`. `newBackup`: what to do when the present backup is
   not the unit's, without its full stop. */
async function planRestore(session, original, originalWhere, now, nowWhere, newBackup = TOOL_NEW_BACKUP) {
  const hello = session.hello;
  await verifyBackup(original, hello, originalWhere);
  const proof = await verifyBackup(now, hello, nowWhere);
  const streams = streamsOf(original, hello), app = streams.find((stream) => stream.area === "app"), base = hello.row("app").start + app.start;
  if (!startsApp(app.data, base, app.data.length)) throw new Failure(NOT_ORIGINAL(originalWhere, `no app begins at 0x${hex8(base).toUpperCase()}`));
  const {batteryMv} = await session.status();
  if (batteryMv < BATTERY_FLOOR_MV) throw new Failure(wire.refusalSentence(REASONS_BY_NAME.BatteryLow, 0, batteryMv));
  await session.link.requirePinnedImage();
  try { await session.prove(proof); } catch (err) {
    if (err instanceof Refused && REASONS[err.reason] === "CrcMismatch") throw new Failure(NOT_PRESENT(nowWhere, newBackup));
    throw err;
  }
  const record = original["internal.bin"].subarray(ORIGINAL.recordAt, ORIGINAL.recordAt + ORIGINAL.recordBytes);
  return {streams, note: `${RECORD_NOTE(record.some((byte) => byte !== 0xFF))}.`};
}
const REASONS_BY_NAME = Object.fromEntries(Object.entries(REASONS).map(([code, name]) => [name, Number(code)]));

const SWITCH = "Switch the scope off and on: it starts the original firmware.";

/* Sends the plan: each stream CHECK then WRITE with the original flag. `onWritten({area, length, crc32})` hears each finished stream.
   The loader restarts nothing: the unit starts the original firmware at the next power-on. */
async function restore(session, plan, onWritten = () => {}) {
  for (const {area, start, data} of plan.streams) {
    const crc = await session.resumable(async () => {
      await session.stream("CHECK", area, ORIGINAL_FLAG, start, data);
      return session.stream("WRITE", area, ORIGINAL_FLAG, start, data);
    }, `writing ${AREA_LABEL[area]}`).catch((err) => {
      if (err instanceof Refused) session.progress({what: "refused", area});         // the loader answered: it did not take that piece
      throw err;
    });
    onWritten({area, length: data.length, crc32: crc});
  }
  return `The original firmware is written and the loader confirmed all three parts. ${plan.note} ${SWITCH}`;
}

/* What a restore has written, from the steps its Session tells (`hear`), and what to do when it stops there. `command`: the text of the
   command to run again, with NEW_DIR for the folder of a new backup. `again`: the clause that says how to go on, for a host without a
   command; it begins "take a new backup into another folder". */
class RestoreLog {
  constructor(command, again = toolAgain(command)) { this.again = again; this.done = []; this.unfinished = null; this.begun = false; this.confirmed = false; }

  hear({what, area, done, total}) {
    this.begun = true;
    // After a CHECK the first piece of the WRITE is the next request: the loader may have it, `confirmed` when it answered one.
    if (what === "check" && done === total) { this.unfinished = area; this.confirmed = false; }
    else if (what === "write" && done === total) { this.done.push(area); this.unfinished = null; }
    else if (what === "write") this.confirmed = true;
    else if (what === "refused" && !this.confirmed) this.unfinished = null;         // its WRITE was refused at the first piece
  }

  // The state of the unit in one text: what is written, whether it may be switched off, what to run.
  state() {
    const {done, unfinished, again} = this, begun = this.confirmed ? "unfinished" : "possibly begun";
    if (done.length === ORDER.length) return `All three parts are written. ${SWITCH}`;
    if (unfinished === null && !done.length) {
      return `Nothing was written; the scope may be switched off. To restore, ${again.replace("a new backup into another folder", "a backup")}.`;
    }
    const written = done.length ? `${done.map((area) => AREA_LABEL[area]).join(" and ")} of the original firmware written` : "nothing whole written";
    const open = unfinished === null ? "" : `, ${AREA_LABEL[unfinished]} ${begun}`;
    if (unfinished === "boot") {
      return `With ${written}${open}: do not switch the scope off, it may not start again; leave it on USB power, ${again}.`;
    }
    const starts = done.includes("app") || unfinished === "app" ? "our bootloader, which finds no app and waits in rescue mode"
      : unfinished === "fpga_a" ? `our firmware, ${this.confirmed ? "" : "possibly "}without an image in FPGA slot A`
      : "our firmware, with the image of the original firmware in FPGA slot A";
    return `With ${written}${open}: the scope may be switched off (it then starts ${starts}), but it is not restored yet; ${again}.`;
  }

  sentence() { return `Stopped. ${this.state()}`; }

  // A refusal before the first stream is its own sentence: nothing was sent.
  fault(message) { return this.begun ? `${message} ${this.state()}` : message; }
}

/* What each of the three parts holds, judged from the flash as it is and from no earlier run: {fpga_a, app, boot}, each "ours", "original"
   or "none" (erased, half written, anything else), boot also "unknown" (a bootloader the loader does not know). The loader writes the bytes
   that are judged here last (ramloader/README.md "Way back", column "written last"), so a part that shows them is whole.
   `read`: layout = Session.layout(); unfinished = the area names of a STATUS; bootCodeCrc = the CRC-32 of the first ORIGINAL.codeBytes of
   the internal flash; ownApp = Session.holdsApp(); appVectors = the 8 bytes at ORIGINAL.appAt; appBase = the address of those;
   slotHead = the first FPGA_HEADER_BYTES of FPGA slot A. */
function unitState({layout, unfinished, bootCodeCrc, ownApp, appVectors, appBase, slotHead}) {
  const open = (area, held) => unfinished.includes(area) ? "none" : held;
  const boot = bootCodeCrc === ORIGINAL.codeCrc ? "original" : layout === "ours" ? "ours" : layout === "unknown" ? "unknown" : "none";
  const app = ownApp ? "ours" : startsApp(appVectors, appBase, ORIGINAL.recordAt - ORIGINAL.appAt) ? "original" : "none";
  const slot = isOwnFpgaImage(slotHead) ? "ours" : slotHead.every((byte) => byte === 0xFF) ? "none" : "original";
  return {fpga_a: open("fpga_a", slot), app: open("app", app), boot: open("boot", boot)};
}

// "ours" or "original" when all three parts are of that firmware, else null.
function wholeFirmware(state) {
  return ORDER.every((area) => state[area] === state.boot) && ["ours", "original"].includes(state.boot) ? state.boot : null;
}

/* The state of `unitState` in one text: what is in the flash, whether the scope may be switched off, what it starts then, what to run.
   `again`: the clause that says how to go on; it begins "take a new backup into another folder". */
function stateSentence(state, again) {
  const whole = wholeFirmware(state), labels = (held) => ORDER.filter((area) => state[area] === held).map((area) => AREA_LABEL[area]).join(" and ");
  if (state.boot === "unknown") return UNKNOWN_FLASH;
  if (whole === "original") return `All three parts of the original firmware are in the flash. ${SWITCH}`;
  if (whole === "ours") {
    return "Nothing of the original firmware is in the flash; the scope may be switched off (it then starts our firmware). To restore, " +
      `${again.replace("a new backup into another folder", "a backup")}.`;
  }
  const holds = `With ${labels("original") || "nothing"} of the original firmware in the flash${labels("none") && `, ${labels("none")} unfinished`}`;
  if (state.boot !== "ours") return `${holds}: do not switch the scope off, it may not start again; leave it on USB power, ${again}.`;
  const starts = state.app !== "ours" ? "our bootloader, which finds no app and waits in rescue mode"
    : state.fpga_a === "none" ? "our firmware, without an image in FPGA slot A"
    : "our firmware, with the image of the original firmware in FPGA slot A";
  return `${holds}: the scope may be switched off (it then starts ${starts}), but it is not restored yet; ${again}.`;
}

/* The state of the unit that answers `session`, read now: {fpga_a, app, boot, sentence}. It sends STATUS, CRC and READ only, so it needs
   no proof and writes nothing; a link that is down throws, and then nothing is known before the loader answers again. */
async function readUnitState(session, again) {
  const hello = session.hello, appBase = hello.row("internal").start + ORIGINAL.appAt;
  const state = unitState({
    layout: session.layout(), unfinished: unfinishedAreas((await session.status()).unfinished),
    bootCodeCrc: await session.crc("internal", 0, ORIGINAL.codeBytes), ownApp: await session.holdsApp(),
    appVectors: await session.read("internal", ORIGINAL.appAt, 8), appBase, slotHead: await session.read("fpga_a", 0, FPGA_HEADER_BYTES),
  });
  return {...state, sentence: stateSentence(state, again)};
}

return {ORIGINAL_FLAG, ORIGINAL, BATTERY_FLOOR_MV, ORDER, checkFiles, streamsOf, planRestore, restore, RestoreLog, toolAgain, unitState,
  wholeFirmware, stateSentence, readUnitState};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire, typeof module === "object" ? require("./rl_session.js") : RLSession);
if (typeof module === "object") module.exports = RLRestore;
