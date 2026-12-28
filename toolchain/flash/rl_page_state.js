"use strict";
/* What only the web page needs beside the drawing: the Web Serial adapter (WebSerialTransport for the bytes, WebSerialPort for
   choosing, opening and reopening), one pure function from the state of the page to the allowed actions (allowedActions) and
   the Controller. Loaded after rl_wire.js, rl_session.js, rl_restore.js, rl_start.js and rl_page_start.js; RL is this file, rl_wire.js, rl_session.js and
   rl_page_start.js in one object, for the drawing code and the tests. */
const RL = ((wire, session, pageStart, wayBack) => {
const {
  TOOL, AREA_NAMES, REASONS, EMPTY, crc32, hex8, concat, reasonOf, Failure, LinkLost, Refused, SessionLost, Interrupted,
  BootWritten, NOT_RUNNING, parsePin, writeDeadlineS,
} = wire;
const {AREA_LABEL, INSTALL_ORDER, UNKNOWN_FLASH, isoDate, Session, verifyBackup, FolderStore, DownloadStore, readChosen, updateFileAreas, sourceBytes,
  FirmwareMissing, NotRestarted, switchOffClause, unfinishedAreas} = session;
const {SERIAL_FILTERS, programOn, loaderPorts, loaderFileFault, startLoader, startLoaderStock, StreamStopped} = pageStart;
const {checkFiles, planRestore, restore, readUnitState, wholeFirmware, stateNotRead, longestPieceS} = wayBack;

// ---------------------------------------------------------------- the Web Serial adapter
const NO_SERIAL = "This browser cannot use a serial port: open this page in a current desktop browser that offers Web Serial.";

const browserClock = {
  now: () => performance.now() / 1000,
  timer(seconds) {
    let handle;
    const promise = new Promise((resolve) => { handle = setTimeout(resolve, seconds * 1000); });
    return {promise, cancel: () => clearTimeout(handle)};
  },
};

// A port that is cut refuses to be closed in the usual order; every step is tried on its own.
async function ignoringErrors(step) { try { await step(); } catch (err) { /* the port is gone already */ } }

/* The {send, receive} transport of the tools on the streams of a Web Serial port (the same two calls as in ramlaunch/reowon_launcher.html).
   receive(ms) waits the whole ms and returns what arrived. A read that is pending at the end is kept (a read cannot be taken back); its
   bytes reach the next receive. `clock` has timer(seconds) -> {promise, cancel}. */
class WebSerialTransport {
  constructor(clock) { this.clock = clock; this.reader = this.writer = null; this.pending = null; }

  attach(reader, writer) { this.reader = reader; this.writer = writer; this.pending = null; }

  // The streams are let go in the order that works on a port that is cut; every step is tried on its own.
  async detach() {
    const {reader, writer} = this;
    this.reader = this.writer = this.pending = null;
    if (reader) { await ignoringErrors(() => reader.cancel()); await ignoringErrors(() => reader.releaseLock()); }
    if (writer) await ignoringErrors(() => writer.releaseLock());
  }

  async send(bytes) {
    try { await this.writer.write(bytes); } catch (err) { throw new LinkLost(`The serial port refused the data (${reasonOf(err)}): check the cable.`); }
  }

  async receive(ms) {
    const timer = this.clock.timer(ms / 1000), chunks = [];
    for (;;) {
      if (this.pending === null) {
        if (!this.reader) { timer.cancel(); throw new LinkLost("The serial port is not open: check the cable."); }
        this.pending = this.reader.read().then((r) => r, (err) => ({done: true, err}));
      }
      const winner = await Promise.race([this.pending, timer.promise.then(() => null)]);
      if (winner === null) return chunks.length ? concat(...chunks) : EMPTY;
      this.pending = null;
      if (winner.done) {
        timer.cancel();
        throw new LinkLost(`The serial port was closed by the browser or the unit (${winner.err ? reasonOf(winner.err) : "no more data"}): check the cable.`);
      }
      chunks.push(winner.value);
    }
  }
}

/* The host of a Session on a Web Serial port: choosing, opening and reopening the port, the clock and the pinned image. `serial` is
   navigator.serial, `clock` has now() and timer(seconds), `pin` is the pin line (null: none, nothing is written).
   The bytes go through `transport`. */
class WebSerialPort {
  constructor(serial, clock, pin = null) {
    this.serial = serial; this.clock = clock; this.pin = pin; this.port = null; this.transport = new WebSerialTransport(clock);
  }

  loaderPin() { return parsePin(this.pin); }

  async choose() {
    if (!this.serial) throw new Failure(NO_SERIAL);
    try { this.port = await this.serial.requestPort({filters: SERIAL_FILTERS}); } catch (err) {
      if (err && err.name === "NotFoundError") throw new Failure(NOT_RUNNING);
      throw new Failure(`The browser did not offer a serial port (${reasonOf(err)}).`);
    }
  }

  async open() {
    try {
      await this.port.open({baudRate: TOOL.BAUD});
      this.transport.attach(this.port.readable.getReader(), this.port.writable.getWriter());
    } catch (err) {
      await this.close();
      throw new LinkLost(`The serial port cannot be opened (${reasonOf(err)}).`);
    }
  }

  // A scope on the original firmware: open the port but take neither the reader nor the writer, so stock_web_transport.js can use a fresh
  // writer per send (one send = one USB transfer). Nothing is sent here; the link is told by the USB id alone.
  async openStock() {
    try { await this.port.open({baudRate: TOOL.BAUD}); } catch (err) {
      await this.close();
      throw new LinkLost(`The serial port cannot be opened (${reasonOf(err)}).`);
    }
  }

  async close() {
    await this.transport.detach();
    if (this.port) await ignoringErrors(() => this.port.close());
  }

  // The unit was unplugged and plugged in again, or the loader restarted: close, find the unit among the ports the user allowed, open.
  async reopen() {
    await this.close();
    let listed = [];
    try { listed = await loaderPorts(this.serial); } catch (err) { /* none listed */ }
    if (!listed.length) throw new LinkLost("The scope is not found on the serial ports any more: check the cable.");
    if (!listed.includes(this.port)) this.port = listed[0];
    await this.open();
  }

  now() { return this.clock.now(); }
  sleep(seconds) { return this.clock.timer(seconds).promise; }
}

// ---------------------------------------------------------------- what the page allows
/* The state of the page (the object of Controller, below) -> what may be done now. `gates` is the one table: per action the
   ordered [ok, sentence] pairs; the first that fails is the reason the action is blocked, as a sentence for the user. The buttons
   show allowedActions, the Controller asks blockedBy before it sends anything. */
const FILE_AREAS = INSTALL_ORDER;
const BUSY = "Another step is still running: wait until it has finished.";
const NOT_CONNECTED = "The scope is not connected: connect first.";
const LINK_LOST = "The link to the scope is lost: check the cable and connect again.";
const STARTER_NEXT = {
  app: "The scope runs the Re:OWON firmware. Choose the loader file, then press Start the loader.",
  rescue: "The scope is in rescue mode. Choose the loader file, then press Start the loader.",
  original: "The scope runs the original firmware. Choose the loader file, then press Start the loader.",
};
const CHOOSE_AGAIN = "The loader runs. Press Connect once more and choose the scope again: it is a new port now.";
const START_FIRST = "The loader does not run on the scope yet: start it first.";
const NOTHING_WRITTEN = "Nothing was written to the flash.";
const START_AGAIN = "Press Connect and start the loader again.";
const SWITCH_OFF_START = "Switch the scope off and on again, then press Connect and start the loader again.";
const NO_FOLDER = "This browser cannot save into a folder: take the backup as downloads and choose the saved files again.";
const FPGA_B_SWITCH = "FPGA slot B is the frozen fallback: it is written only when its switch is on.";
const BOOT_UNFINISHED = "The bootloader on the unit is not finished: write the bootloader again first, and do not switch the unit off.";
const BOOT_UNFINISHED_NOW = "The bootloader on the unit is not the file's, it may be half written: do not switch the unit off.";
const ORIGINAL_FIRMWARE = "This scope has the original firmware. The first install writes the bootloader and the firmware together.";
const NO_FIRMWARE = `The scope has a new bootloader but no complete firmware: ${switchOffClause("app")}.`;
const NO_APP_CHOSEN = "The scope has no complete firmware: choose the update file REOWON.UPP or the file of the app.";
const REST_NOT_CHOSEN = "The scope does not have every file of the install yet: choose the update file REOWON.UPP or the single files that are left.";
const NEW_BACKUP_THEN_REST = "Take a new backup into another folder, then press Install: the rest is written.";
const CHARGE_FIRST = "The loader refused to write because the battery was too low: leave the scope connected until it is charged.";
const BACKUP_SENTENCE = {
  none: "Nothing is written before a backup of the unit has been read back from the disk and found equal: take a backup first, or load the folder of an earlier one.",
  saved: "The backup files are saved but not compared with the unit yet: choose the saved files again.",
  stale: "The unit was written after this backup, so it no longer shows the unit as it is: take a new backup first.",
};
const CONFIRM_RISK = "Confirm first that you know the risk of writing the bootloader.";
// The way back to the original firmware (rl_restore.js): the page's words for how it goes on, and the next step while it is begun.
const RESTORE_AGAIN = "take a new backup into another folder, then press Write the original firmware";
// On a scope with a part of a firmware that this page did not write: an install or a way back may have stopped there.
const EITHER_AGAIN = "take a new backup into another folder, then press Install with REOWON.UPP and the bootloader file chosen, or Write the original firmware";
const EITHER_BACKUP = "Take a new backup into another folder.";
const EITHER_CHOOSE = "Choose the update file REOWON.UPP and the bootloader file in step 3, or the folder of the original backup in step 4.";
const BOOT_NOT_WHOLE = "The bootloader on the scope is not finished: do not switch the scope off.";
const RESTORE_LINK_LOST = "Check the cable, press Connect and start the loader again.";
const RESTORE_RUNNING = "The original firmware is being written: leaving now, or unplugging the scope, can leave it unable to start.";
const RESTORE_NEXT = {
  backup: "Take a new backup into another folder, then press Write the original firmware: the rest is written.",
  confirm: "Confirm the risk of writing the bootloader, then press Write the original firmware.",
  press: "Press Write the original firmware: the rest is written.",
};
// What the flash holds as it was read last (`s.flash`): a part of a firmware; then also a bootloader that may not start.
const partOnly = (s) => !!s.flash && s.flash.boot !== "unknown" && wholeFirmware(s.flash) === null;
const bootNotWhole = (s) => partOnly(s) && s.flash.boot === "none";
const wayBackNow = (s) => s.flash ? s.flash.sentence : stateNotRead();
// Why the loader does not answer on this link, for the actions that need it.
const OFFLINE = {none: NOT_CONNECTED, lost: LINK_LOST, app: START_FIRST, rescue: START_FIRST, original: START_FIRST, started: CHOOSE_AGAIN};
const unknownFlash = (s) => !!s.unit && s.unit.layout === "unknown";

function gates(s) {
  const idle = [!s.busy, BUSY];
  const online = [s.link === "connected", OFFLINE[s.link]];
  const folder = [s.folderSupported, NO_FOLDER], badLoader = s.loaderFile && s.loaderFile.fault;
  const starter = [s.link in STARTER_NEXT, s.link === "connected" ? "The loader runs already." : OFFLINE[s.link]];
  return {
    connect: [idle, [s.serialSupported, NO_SERIAL], [s.link !== "connected", "The scope is connected already."]],
    startLoader: [idle, [!badLoader, badLoader], starter, [!!s.loaderFile, "Choose the loader file first."]],
    readState: [idle, online],
    backupFolder: [idle, online, folder],
    backupDownload: [idle, online],
    loadFolder: [idle, online, folder],
    loadFiles: [idle, online],
    chooseFile: [idle], chooseUpdateFile: [idle], removeFile: [idle], setUnfreeze: [idle], setBootConfirmed: [idle],
    chooseOriginal: [idle], setRestoreConfirmed: [idle],
    restore: [idle, online, [!unknownFlash(s), UNKNOWN_FLASH], [!s.afterCommit, BOOT_UNFINISHED],
      [!!s.restore.original, "Choose the folder of the original backup first."],
      [!Object.keys(s.files).length, "Remove the files chosen in step 3 first: this step writes only the backup."],
      [s.backup === "proven", BACKUP_SENTENCE[s.backup]], [s.restore.confirmed, CONFIRM_RISK]],
    install: [idle, online, [!unknownFlash(s), UNKNOWN_FLASH], [s.backup === "proven", BACKUP_SENTENCE[s.backup]],
      [Object.keys(s.files).length > 0, "Choose the files to install first."],
      [!s.afterCommit || !!s.files.boot, BOOT_UNFINISHED], [s.unwritten !== "app" || !!s.files.app, NO_APP_CHOSEN],
      [!s.files.fpga_b || s.unfreeze, FPGA_B_SWITCH], [!s.fileProblem, s.fileProblem],
      [!s.files.boot || s.bootConfirmed, CONFIRM_RISK]],
  };
}

function allowedActions(s) { return Object.fromEntries(Object.entries(gates(s)).map(([action, pairs]) => [action, pairs.every(([ok]) => ok)])); }

// The sentence that says why `action` is blocked now, or null when it is allowed.
function blockedBy(s, action) {
  const pairs = gates(s)[action];
  if (!pairs) throw new Error(`no such action: ${action}`);
  const blocking = pairs.find(([ok]) => !ok);
  return blocking ? blocking[1] : null;
}

// What leaving the page (closing the tab, reloading) would cost, or null when nothing is at stake.
function leaveWarning(s) {
  if (s.busy === "restore") return RESTORE_RUNNING;
  if (s.restore.begun) return wayBackNow(s);
  if (s.afterCommit || (s.busy === "install" && s.files.boot)) {
    return "The bootloader is being written: leaving now, or unplugging the scope, can leave it unable to start.";
  }
  if (bootNotWhole(s)) return s.flash.sentence;
  if (s.unwritten === "app") return NO_FIRMWARE;
  if (s.busy === "install" && Object.keys(s.files).length) return "A write is running: leaving now, or unplugging the scope, leaves an area of the flash unfinished.";
  return null;
}

const BUSY_TEXT = {
  connect: "connecting", startLoader: "starting the loader", readState: "reading the state", backupFolder: "taking the backup", backupDownload: "taking the backup",
  loadFolder: "comparing the backup with the unit", loadFiles: "comparing the backup with the unit", chooseFile: "reading the file",
  chooseUpdateFile: "reading the file", install: "installing", chooseOriginal: "reading the original backup", restore: "writing the original firmware",
};

// The next thing while the way back is begun and not ended. A state that was not read may be a bootloader that is half written.
function restoreStep(s) {
  const prefix = !s.flash || s.flash.boot !== "ours" ? "The way back is not finished: do not switch the scope off." : "The way back is not finished.";
  const step = (id, text) => ({id, text: `${prefix} ${text}`});
  if (s.link in STARTER_NEXT) return step("startLoader", STARTER_NEXT[s.link]);
  if (s.link === "started") return step("connect", CHOOSE_AGAIN);
  if (s.link !== "connected") return step("connect", RESTORE_LINK_LOST);
  if (s.backup !== "proven") return step("restoreBackup", RESTORE_NEXT.backup);
  return s.restore.confirmed ? step("restore", RESTORE_NEXT.press) : step("restoreConfirm", RESTORE_NEXT.confirm);
}

// What is missing for the install once the backup is proven: {id, text}. `s.fileProblem` names what the chosen files lack.
function installStep(s) {
  const step = (id, text) => ({id, text});
  if (s.unwritten === "app" && !s.files.app) return step("chooseFiles", NO_APP_CHOSEN);
  if (!Object.keys(s.files).length) {
    if (s.unwritten) return step("chooseFiles", REST_NOT_CHOSEN);
    if (partOnly(s)) return step("chooseFiles", EITHER_CHOOSE);
    return step("chooseFiles", s.unit && s.unit.layout === "original" ? "Choose the update file and the bootloader file." : "Choose the files to install.");
  }
  if (s.files.fpga_b && !s.unfreeze) return step("switch", FPGA_B_SWITCH);
  if (s.fileProblem) return step("fixFiles", s.fileProblem);
  const press = s.batteryLow ? "press Install again" : "press Install";
  if (s.files.boot && !s.bootConfirmed) return step("confirmBoot", `Confirm the risk of writing the bootloader, then ${press}.`);
  if (s.batteryLow) return step("install", `Then ${press}.`);
  return step("install", s.unwritten ? "Press Install: the rest is written." : "Press Install: the files are written and read back.");
}

// The next thing on a scope whose loader answers: {id, text}, without the sentences that stand before it (nextStep).
function loaderStep(s) {
  const step = (id, text) => ({id, text});
  if (unknownFlash(s)) return step("unknown", UNKNOWN_FLASH);
  if (s.backup === "saved") return step("loadFiles", BACKUP_SENTENCE.saved);
  if (s.backup !== "proven") {
    if (s.afterCommit) return step("backup", "Take a new backup of the scope, or load the folder of an earlier one, then write the bootloader again.");
    if (s.batteryLow && s.backup === "stale") return step("backup", "Take a new backup into another folder, then press Install again.");
    return step("backup", s.unwritten ? NEW_BACKUP_THEN_REST : partOnly(s) ? EITHER_BACKUP : s.backup === "stale" ? BACKUP_SENTENCE.stale :
      "Take a backup of the scope, or load the folder of an earlier one.");
  }
  if (s.afterCommit && !s.files.boot) return step("chooseBoot", "Choose the bootloader file again, then write it.");
  return installStep(s);
}

// The one next thing the user does: {id, text}.
function nextStep(s) {
  const step = (id, text) => ({id, text});
  if (!s.serialSupported) return step("unsupported", NO_SERIAL);
  if (s.busy) return step("wait", `Wait: the page is ${BUSY_TEXT[s.busy]}.`);
  if (s.restore.begun) return restoreStep(s);
  if (s.afterCommit && s.link === "lost") {
    return step("connect", "The link was lost while the bootloader was being written. Do not switch the unit off. Check the cable, give the scope a minute, " +
      "then press Connect: the page then checks the bootloader.");
  }
  if (s.ended && !Object.keys(s.files).length) return step("done", s.ended);
  const keepOn = (text) => (s.afterCommit ? `${BOOT_UNFINISHED_NOW} ${text}` : bootNotWhole(s) ? `${BOOT_NOT_WHOLE} ${text}` : text);
  if (s.link in STARTER_NEXT) return step("startLoader", keepOn(STARTER_NEXT[s.link]));
  if (s.link === "started") return step("connect", keepOn(CHOOSE_AGAIN));
  if (s.link !== "connected") {
    return s.link === "lost" ? step("connect", LINK_LOST) : step("connect", "Connect the scope with the USB cable and switch it on, then press Connect.");
  }
  const {id, text} = loaderStep(s);
  return step(id, keepOn(s.batteryLow && !unknownFlash(s) ? `${CHARGE_FIRST} ${text}` : text));
}

// The areas that are not complete, as one text. The loader forgets its own list when it restarts, so what the page knows is added: a
// bootloader that was confirmed but not found equal, an app that the install still owes, the parts that the flash does not show whole. When that list
// was not read, only those are named.
function unfinishedText(s) {
  const read = !!s.unit && s.unit.unfinished !== null, areas = new Set(read ? s.unit.unfinished : []);
  if (s.afterCommit) areas.add("boot");
  if (s.unwritten === "app") areas.add("app");
  if (partOnly(s)) for (const area of wayBack.ORDER) if (s.flash[area] === "none") areas.add(area);
  const names = [...areas].map((area) => AREA_LABEL[area]).join(", ");
  if (read) return names || "nothing";
  return names ? `${names}; the other areas were not read` : "not read";
}

// The files chosen under "Single files" (those without a row of their own on the open page), as one sentence, or null.
function singleFilesLine(s) {
  const single = FILE_AREAS.filter((area) => area !== "boot" && s.files[area] && !(s.upp && s.upp.areas.includes(area)));
  return single.length ? `Install writes these single files: ${single.map((area) => `${AREA_LABEL[area]} (${s.files[area].name})`).join(", ")}.` : null;
}

// ---------------------------------------------------------------- the controller
// The failure or its cause: Session.update makes a sentence of its own for a failure after the bootloader.
const isOrCauseIs = (err, test) => [err, err && err.cause].some(test);
const isLost = (err) => isOrCauseIs(err, (e) => e instanceof LinkLost || e instanceof SessionLost || e instanceof Interrupted);
const isBatteryLow = (err) => isOrCauseIs(err, (e) => e instanceof Refused && REASONS[e.reason] === "BatteryLow");

// What the page keeps of a unit whose link is gone.
const AFTER_LINK_LOST = {link: "lost", backup: "none", unit: null, flash: null};

// What of the unit changes while it is connected, from the newest reply of the loader (HELLO or STATUS); null: it did not come.
const unitReading = (reply) => ({batteryMv: reply && reply.batteryMv, unfinished: reply && unfinishedAreas(reply.unfinished)});

function describeUnit(session) {
  const {hello} = session;
  return {version: hello.version, chipId: hex8(hello.chipId), layout: session.layout(), ...unitReading(session.reported),
    areas: Object.values(hello.areas).map((r) => ({name: AREA_NAMES[r.code], label: AREA_LABEL[AREA_NAMES[r.code]], start: r.start, length: r.length,
      unitBytes: r.unitBytes, access: session.access(AREA_NAMES[r.code])}))};
}

const installedText = (areas, then) => `Installed and read back: ${areas.map((area) => AREA_LABEL[area]).join(", ")}. ${then}`;
const RESTARTED = "The scope restarted and runs the Re:OWON firmware. You can unplug it.";
const BOOT_THERE = "The bootloader of this file was in the scope already and was not written again.";
const BOOT_THERE_ALONE = "Nothing was written, because the bootloader of this file is in the scope already.";
// The end of an install behind which the scope would start no app: `area` ("app" or "boot") is not whole, so nothing was restarted.
const NOT_RESTARTED = (area) => `The scope did not restart, because ${AREA_LABEL[area]} is not whole: ${switchOffClause(area)}. ` +
  `Next, choose ${area === "app" ? "the update file REOWON.UPP" : "the bootloader file"}, take a new backup into another folder and press Install.`;

/* Everything the page keeps, and the only way to a write: every method goes through the gates (blockedBy) in this class, sets `busy`
   before its first await and never rejects; it answers {ok: true} or {ok: false, text, blocked?}. `blocked` = refused by the gates, nothing
   was sent and the state is unchanged; otherwise the text is also in state.error. `onChange(state)` runs after every change.
   state: serialSupported, folderSupported, link (none|connected|lost; app|rescue: the open port is that program and not
   the loader; started: the loader runs, its port is not chosen yet), loaderFile ({name, length, fault: why it cannot be started, or null} or
   null), busy (null or the name of the running action), afterCommit
   (COMMIT sent, STATUS not read yet), unwritten (what an install still owes after its bootloader: null, "app" = the app and maybe more,
   "rest" = other files), batteryLow (the loader refused a write for the battery; until Install is pressed again), backup (none|saved|proven|stale), unfreeze, bootConfirmed, files {area: {name, length}}, upp ({name, areas} or null),
   unit, status, progress ({what, area, done, total}; what "loader": lines of the loader file; "loader-wait": its port is waited for), message, error ({text, now, todo}), written (the areas of the last install), ended (the
   end sentence of an install or of the way back, or null), fileProblem (what is wrong with the chosen files, as far as the unit is known, or null),
   restore (the way back: original = {name} of the chosen original backup or null, confirmed = its risk is confirmed, begun = one
   stopped behind its first request and the scope is not known to be whole since), flash (what readUnitState read last, or null: not read). */
class Controller {
  constructor({serial, clock, folderSupported, download, onChange = () => {}, date = isoDate, pin = null}) {
    this.serial = serial; this.clock = clock; this.pin = pin; this.download = download; this.onChange = onChange; this.date = date;
    this.port = this.session = this.record = this.loaderImage = null; this.sources = {};
    // bootTry: the bootloader file of the running install; `found` = null, or {alone} when the unit had that bootloader already.
    this.pendingBoot = this.bootTry = null; this.afterBefore = false;
    // The way back: the files of both backups ({files, where}).
    this.original = this.present = null;
    this.state = {serialSupported: !!serial, folderSupported: !!folderSupported, link: "none", loaderFile: null, busy: null, afterCommit: false, unwritten: null, batteryLow: false, backup: "none",
      unfreeze: false, bootConfirmed: false, files: {}, upp: null, unit: null, status: null, progress: null, message: null, error: null,
      written: [], ended: null, fileProblem: null, restore: {original: null, confirmed: false, begun: false}, flash: null};
  }

  set(patch) { Object.assign(this.state, patch); this.onChange(this.state); }

  guard(action) {
    const why = blockedBy(this.state, action);
    if (why) throw new Failure(why);
  }

  // Asks the gates, then sets busy: all before the first await, so a second click finds the page busy.
  act(action, step) {
    try { this.guard(action); } catch (err) { return Promise.resolve({ok: false, blocked: true, text: err.message}); }
    this.afterBefore = this.state.afterCommit;
    this.set({busy: action, error: null, message: null, progress: null});
    return this.finish(action, step);
  }

  async finish(action, step) {
    const after = action === "install" ? {bootConfirmed: false} : {};
    try { await step(); } catch (err) {
      const opening = ["connect", "startLoader"].includes(action) && this.state.link !== "connected";
      const lost = isLost(err) || (!opening && !(await this.readUnitAgain()));
      if (lost || opening) await this.closePort();
      if (lost) Object.assign(after, AFTER_LINK_LOST);
      else if (action === "install" && partOnly(this.state)) await ignoringErrors(() => this.readFlash());
      const told = action === "restore" && this.state.flash && wholeFirmware(this.state.flash) === "ours" ? {now: NOTHING_WRITTEN} : {};
      return action === "startLoader" && opening ? this.startFailed(err) : this.failed(err, after, told);
    }
    if (action === "install" && !(await this.readUnitAgain())) {
      await this.closePort();
      Object.assign(after, AFTER_LINK_LOST);
    }
    this.set({busy: null, ...after});
    return {ok: true};
  }

  /* The battery and the unfinished areas after a failure on an open link (the loader may have refused because of a reading that is newer
     than the one shown) and after an install. An error here is not told: the user needs the first one, or the end of the install. False: the link was lost. */
  async readUnitAgain() {
    if (!this.session) return true;                   // the app or the rescue is on the port: no loader to ask
    try { this.showStatus(await this.session.status()); } catch (err) {
      this.showStatus(null);
      return !isLost(err);
    }
    return true;
  }

  // `status`: a reply to STATUS, or null when it did not come: no battery value and no unfinished area of the loader is shown then.
  showStatus(status) { this.set({status, unit: {...this.state.unit, ...unitReading(status)}}); }

  // A change of the choice only (no unit involved): the same gates, no busy.
  change(action, step) {
    try { this.guard(action); } catch (err) { return {ok: false, blocked: true, text: err.message}; }
    step();
    return {ok: true};
  }

  // `after`: what the failed step leaves in the state; `told`: its own sentences for the error panel.
  failed(err, after = {}, told = {}) {
    const patch = {busy: null};
    if (isBatteryLow(err)) patch.batteryLow = true;
    if (isLost(err)) Object.assign(patch, AFTER_LINK_LOST);
    if (err instanceof Refused) patch.afterCommit = this.afterBefore;       // refused: this step started no write of the bootloader
    if (err instanceof FirmwareMissing) patch.unwritten = err.area === "app" ? "app" : "rest";
    const text = err instanceof Failure ? err.message : `The page met a fault it does not know (${reasonOf(err)}).`;
    if (this.session && this.session.proofCrc === null && this.state.backup === "proven") patch.backup = "none";     // a new session says HELLO with no proof
    Object.assign(this.state, patch, after);
    this.set({error: {text, now: this.unitNow(), todo: nextStep(this.state).text, ...told}});
    return {ok: false, text};
  }

  // The start of the loader writes nothing; a bootloader that may be half written keeps its own sentences.
  startFailed(err) {
    const {afterCommit, unwritten} = this.state;
    if (afterCommit) return this.failed(err, {link: "lost"});
    const todo = err instanceof StreamStopped ? SWITCH_OFF_START : START_AGAIN;    // a stream that stops needs the scope off and on first
    return this.failed(err, {link: "none"}, {now: unwritten === "app" ? NO_FIRMWARE : NOTHING_WRITTEN, todo});
  }

  // What a failure left behind, for the error panel.
  unitNow() {
    const {afterCommit, link, unwritten} = this.state;
    if (this.state.restore.begun) return wayBackNow(this.state);
    if (afterCommit) {
      return link === "connected" ? "The loader is running, but the bootloader on the unit is not the file's and may be half written. Do not switch the unit off." :
        "The loader may still be writing the bootloader, or the bootloader may be half written. Do not switch the unit off.";
    }
    if (unwritten === "app") return NO_FIRMWARE;
    if (partOnly(this.state)) return this.state.flash.sentence;
    if (link === "lost") return "The link to the scope is lost; the loader keeps what it has written so far.";
    return this.port ? "The scope is still connected and no step is running." : "The page is not connected to the scope and no step is running.";
  }

  async closePort() {
    const port = this.port;
    this.port = this.session = null;
    if (port) await port.close();
  }

  onProgress(e) {
    if (e.what === "commit-sent") {
      this.pendingBoot = this.bootTry;
      this.set({afterCommit: true, progress: {what: "commit", area: "boot", done: 0, total: 0, deadlineS: e.deadlineS}});
    } else if (e.what === "commit-confirmed") this.bootConfirmedOnUnit();
    else if (e.what === "boot-present") this.bootFoundOnUnit(e.alone);
    else this.set({progress: {what: e.what, area: e.area, done: e.done, total: e.total}});
  }

  /* The bootloader was written and is the file's. This runs at the confirmation and not at the end of the step: a step that fails right
     after it must find the state so. */
  bootConfirmedOnUnit() {
    const {length, crc} = this.pendingBoot;
    this.bootIsTheFiles(this.pendingBoot);
    this.set({backup: "stale", written: [...this.state.written, {area: "boot", offset: 0, length, crc32: crc}]});
  }

  // The unit had the bootloader of the file before the install: it is not written again. `alone`: no other file was chosen.
  bootFoundOnUnit(alone) {
    this.bootTry.found = {alone};
    this.bootIsTheFiles(this.bootTry);
  }

  // The bootloader of the unit is the file's: its warning ends and the files that are left are owed.
  bootIsTheFiles({name, length, withApp}) {
    const file = this.state.files.boot;
    if (file && file.name === name && file.length === length) this.dropFile("boot");
    this.pendingBoot = null; this.afterBefore = false;
    this.set({afterCommit: false, unit: describeUnit(this.session), files: {...this.state.files},
      unwritten: withApp ? "app" : Object.keys(this.state.files).length ? "rest" : null});
  }

  // ---- the unit
  connect() {
    return this.act("connect", async () => {
      this.set({written: [], ended: null});
      if (this.state.link in STARTER_NEXT) { await this.closePort(); this.set({link: this.state.afterCommit ? "lost" : "none"}); }
      const port = new WebSerialPort(this.serial, this.clock, this.pin);
      await port.choose();
      this.port = port;
      const program = programOn(port.port);
      if (program === "original") { await port.openStock(); this.set({link: "original"}); return; }   // sends nothing; the id tells the link
      await port.open();
      if (program === "loader") await this.greetLoader(); else this.set({link: program});
    });
  }

  // HELLO to the loader on the open port, and what its unit is.
  async greetLoader() {
    this.session = new Session(this.port.transport, this.port, (e) => this.onProgress(e), this.date);
    await this.session.connect();
    if (this.state.afterCommit && this.pendingBoot) {          // the bootloader may be half written: that is looked at before anything else
      this.set({link: "connected", unit: describeUnit(this.session)});
      this.judge();
      return this.recoverBoot();
    }
    await this.readFlash();
    this.set({link: "connected", status: this.session.reported, message: this.flashMessage()});
    this.judge();
  }

  // What the page says of the flash as it was read; null: it holds our whole firmware, or a part that an install of this page still owes.
  flashMessage() {
    if (wholeFirmware(this.state.flash) === "original") return ORIGINAL_FIRMWARE;
    return partOnly(this.state) && !this.state.unwritten ? this.state.flash.sentence : null;
  }

  // What the three parts of the flash hold, read from the scope. A scope that holds one whole firmware has no way back that is begun.
  async readFlash() {
    const {begun} = this.state.restore;
    this.set({flash: await readUnitState(this.session, begun ? RESTORE_AGAIN : EITHER_AGAIN), unit: describeUnit(this.session)});
    if (begun && wholeFirmware(this.state.flash)) this.setRestore({begun: false});
  }

  // The app or the rescue on the open port starts the chosen loader file. The browser gives the loader's new port without a click only if
  // the user has chosen it before.
  startLoader() {
    return this.act("startLoader", async () => {
      const onLine = (done, total) => this.set({progress: {what: "loader", area: null, done, total}});
      const onWait = () => this.set({progress: {what: "loader-wait", area: null, done: 0, total: 0}});
      const started = this.state.link === "original"
        ? startLoaderStock(this.port, this.loaderImage, {onLine, onWait})
        : startLoader(this.port, this.state.link, this.loaderImage, {onLine, onWait});
      if (await started) return this.greetLoader();
      await this.closePort();
      this.set({link: "started"});
    });
  }

  chooseLoaderFile(file) {
    return this.act("chooseFile", async () => {
      const image = await this.readFile(file), fault = await loaderFileFault(image, this.pin);
      this.loaderImage = image;
      this.set({loaderFile: {name: file.name, length: image.length, fault}});
    });
  }

  removeLoaderFile() { return this.change("removeFile", () => { this.loaderImage = null; this.set({loaderFile: null}); }); }

  readState() {
    return this.act("readState", async () => {
      if (this.state.afterCommit && this.pendingBoot) return this.recoverBoot();
      await this.readFlash();
      this.set({status: this.session.reported, message: this.flashMessage()});
    });
  }

  /* The link was lost after the bootloader was confirmed (or the CRC-32 of it did not equal the file's): the unit says what it holds, the
     warning stays until that is the file's. A loader that restarted says nothing is unfinished, so the CRC-32 of the bootloader decides.
     The unit is restarted only when nothing is left to write: without its app it would not start. */
  async recoverBoot() {
    const {length, crc, withApp} = this.pendingBoot;
    if (withApp || Object.keys(this.state.files).some((area) => area !== "boot")) {
      const deadline = this.port.now() + writeDeadlineS(length, this.session.hello.row("boot").unitBytes);
      await this.session.finishCommit(length, crc, deadline, null);
      if (this.state.restore.begun) await this.readFlash();
      return this.judge();
    }
    return this.untilRestarted(() => this.session.recoverBoot(length, crc));
  }

  /* `step` ends with the restart of the unit: the link and the loader's backup proof end there. A unit that did not restart (BootWritten,
     NotRestarted) has its own end sentence; one that refused to tell its state, that had the bootloader and was sent nothing else, or that
     would start no app, keeps running the loader. */
  async untilRestarted(step) {
    let text = null, missing = null;
    try { missing = (await step() || {missing: null}).missing; } catch (err) {
      if (err instanceof NotRestarted) {
        this.end(err.message);
        if (isLost(err)) { await this.closePort(); this.set(AFTER_LINK_LOST); }
        return;
      }
      if (!(err instanceof BootWritten)) throw err;
      text = err.message;
    }
    const found = this.bootTry && this.bootTry.found, last = missing ? NOT_RESTARTED(missing) : RESTARTED;
    if (found && found.alone) return this.end(BOOT_THERE_ALONE);
    this.end(text || installedText(this.state.written.map((w) => w.area), found ? `${BOOT_THERE} ${last}` : last));
    if (missing) { this.set({unwritten: missing === "app" ? "app" : null}); return this.judge(); }
    this.set({unit: null, backup: "stale"});
    await this.closePort();
    this.set({link: "none"});
  }

  // An install that ended well ends a way back that was begun, too: the unit holds what the install wrote.
  end(text) {
    this.set({ended: text, unwritten: null, flash: null, upp: Object.keys(this.state.files).length ? this.state.upp : null, restore: {...this.state.restore, begun: false}});
  }

  // ---- the backup
  backupFolder(dir) {
    return this.act("backupFolder", async () => {
      const store = new FolderStore(dir), record = await this.session.backup(store);
      this.record = record.files;
      await this.proveFrom(await store.readAll(), "the folder", record.files);
      this.set({message: "The backup is saved in the folder, read back from the disk and found equal to what the unit holds."});
    });
  }

  backupDownload() {
    return this.act("backupDownload", async () => {
      this.record = (await this.session.backup(new DownloadStore(this.download))).files;
      this.set({backup: "saved", message: "The backup files were handed to the browser for download: choose the saved files now, to compare them with the unit."});
    });
  }

  loadFolder(dir) {
    return this.act("loadFolder", async () => {
      await this.proveFrom(await new FolderStore(dir).readAll(), "the folder", null);
      this.set({message: "The backup in the folder is whole and is the backup of this unit."});
    });
  }

  loadFiles(fileList) {
    return this.act("loadFiles", async () => {
      await this.proveFrom(await readChosen(fileList), "the chosen files", this.state.backup === "saved" ? this.record : null);
      this.set({message: "The saved backup files are whole and equal to what the unit holds."});
    });
  }

  // The files are compared with their manifest, the unit and `expected`; only then is the loader shown the backup.
  async proveFrom(files, where, expected) {
    const crc = await verifyBackup(files, this.session.hello, where, expected);
    if (this.state.backup === "proven") this.set({backup: "none"});
    await this.session.prove(crc);
    this.present = {files, where: `${where} of step 2`};
    this.set({backup: "proven"});
  }

  // ---- the files to write
  async readFile(file) {
    try { return new Uint8Array(await file.arrayBuffer()); } catch (err) { throw new Failure(`The file ${file.name} cannot be read (${reasonOf(err)}).`); }
  }

  chooseFile(area, file) {
    return this.act("chooseFile", async () => {
      if (!FILE_AREAS.includes(area)) throw new Failure(`The loader does not write ${AREA_LABEL[area] || area}: it is read only.`);
      const blob = await this.readFile(file), source = sourceBytes(file.name, blob, area);
      if (this.state.upp && this.state.upp.areas.includes(area)) throw this.clash(file.name, area);
      this.keepFile(area, {name: file.name, blob}, source.data.length);
    });
  }

  chooseUpdateFile(file) {
    return this.act("chooseUpdateFile", async () => {
      const blob = await this.readFile(file);
      const areas = updateFileAreas(file.name, blob);
      const own = areas.find((area) => this.sources[area] && !this.sources[area].fromUpp);
      if (own) throw this.clash(this.sources[own].name, own, file.name);
      this.dropUpp();
      for (const area of areas) this.keepFile(area, {name: file.name, blob, fromUpp: true}, sourceBytes(file.name, blob, area).data.length);
      this.set({upp: {name: file.name, areas}});
    });
  }

  clash(name, area, uppName = this.state.upp && this.state.upp.name) {
    return new Failure(`${uppName} and the file ${name} are both given for ${AREA_LABEL[area]}: remove one of them.`);
  }

  keepFile(area, source, length) {
    this.sources[area] = source;
    this.set({files: {...this.state.files, [area]: {name: source.name, length}}, ended: null, ...(area === "boot" ? {bootConfirmed: false} : {})});
    this.judge();
  }

  dropFile(area) { delete this.sources[area]; delete this.state.files[area]; }

  dropUpp() {
    for (const area of (this.state.upp ? this.state.upp.areas : [])) this.dropFile(area);
    this.state.upp = null;
  }

  // Takes a chosen file back; a file from the update file takes the whole update file with it.
  removeFile(area) {
    return this.change("removeFile", () => {
      if (this.sources[area] && this.sources[area].fromUpp) this.dropUpp();
      this.dropFile(area);
      this.set({files: {...this.state.files}, ...(area === "boot" ? {bootConfirmed: false} : {})});
      this.judge();
    });
  }

  removeUpdateFile() {
    return this.change("removeFile", () => { this.dropUpp(); this.set({files: {...this.state.files}}); this.judge(); });
  }

  setUnfreeze(on) { return this.change("setUnfreeze", () => { this.set({unfreeze: !!on}); this.judge(); }); }

  setBootConfirmed(on) { return this.change("setBootConfirmed", () => this.set({bootConfirmed: !!on})); }

  // What is wrong with the chosen files, as far as the unit is known (its layout, its areas and its app address).
  judge() {
    let problem = null;
    if (this.session) try { this.buildPlan(); } catch (err) { problem = err instanceof Failure ? err.message : String(err); }
    this.set({fileProblem: problem});
  }

  // The chosen files, judged before anything is sent: a plan of Session.update.
  buildPlan() {
    const chosen = FILE_AREAS.filter((area) => this.sources[area]);
    return chosen.length ? this.session.planUpdate(chosen.map((area) => ({area, ...this.sources[area]})), this.state.unfreeze) : [];
  }

  // ---- the one way to write: every chosen file in one session, the bootloader first
  install() {
    return this.act("install", async () => {
      this.set({written: [], ended: null, batteryLow: false});
      const plan = this.buildPlan(), boot = plan.find((item) => item.area === "boot");
      this.bootTry = boot ? {name: this.state.files.boot.name, length: boot.data.length, crc: crc32(boot.data), withApp: plan.some((item) => item.area === "app"),
        found: null} : null;
      return this.untilRestarted(() => this.session.update(plan, this.state.unfreeze, (item) => this.areaWritten(item)));
    });
  }

  // ---- the way back to the original firmware: the three streams of rl_restore.js out of the chosen original backup
  setRestore(patch) { this.set({restore: {...this.state.restore, ...patch}}); }

  chooseOriginalFolder(dir) { return this.keepOriginal(dir.name, "the folder of the original backup", () => new FolderStore(dir).readAll()); }

  chooseOriginalFiles(fileList) { return this.keepOriginal("the chosen files", "the chosen files of the original backup", () => readChosen(fileList)); }

  keepOriginal(name, where, read) {
    return this.act("chooseOriginal", async () => {
      this.original = {files: await read(), where};
      this.setRestore({original: {name}, confirmed: false});
    });
  }

  removeOriginal() { return this.change("removeFile", () => { this.original = null; this.setRestore({original: null, confirmed: false}); }); }

  setRestoreConfirmed(on) { return this.change("setRestoreConfirmed", () => this.setRestore({confirmed: !!on})); }

  restoreOriginal() {
    return this.act("restore", async () => {
      const {original, present} = this;
      this.set({written: [], ended: null});
      try {
        await checkFiles(original.files, original.where, present.files, present.where);
        const plan = await planRestore(this.session, original.files, original.where, present.files, present.where, RESTORE_AGAIN);
        this.set({backup: "stale", flash: null});
        const text = await restore(this.session, plan).catch((err) => this.readAfterStop(err));
        this.set({ended: text, restore: {...this.state.restore, begun: false}});
      } finally { this.setRestore({confirmed: false}); }
    });
  }

  /* What a way back that stopped behind its first request has left, read from the scope. The loader refuses to read while the stream is open
     and may be busy with its last piece: a new HELLO ends the stream, within the time of the longest piece. The error of the stop goes on. */
  async readAfterStop(err) {
    this.setRestore({begun: true});
    if (!isLost(err)) {
      await ignoringErrors(async () => { await this.session.sayHello(longestPieceS(this.session.hello)); await this.readFlash(); });
      if (this.state.flash && wholeFirmware(this.state.flash) === "original") this.set({message: ORIGINAL_FIRMWARE});
    }
    throw err;
  }

  // The bootloader is recorded at its confirmation (bootConfirmedOnUnit).
  areaWritten(item) {
    const {area} = item;
    if (area === "boot") return;
    this.dropFile(area);
    this.set({written: [...this.state.written, item], files: {...this.state.files}, ...(area === "app" ? {backup: "stale"} : {})});
    if (area === "app" && this.state.unwritten) this.set({unwritten: "rest"});
  }
}

return {
  ...wire, ...session, ...pageStart,
  NO_SERIAL, browserClock, WebSerialTransport, WebSerialPort, FILE_AREAS, BACKUP_SENTENCE, gates,
  allowedActions, blockedBy, leaveWarning, BUSY_TEXT, nextStep, singleFilesLine, unfinishedText, Controller,
};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire, typeof module === "object" ? require("./rl_session.js") : RLSession,
  typeof module === "object" ? require("./rl_page_start.js") : RLPageStart, typeof module === "object" ? require("./rl_restore.js") : RLRestore);
if (typeof module === "object") module.exports = RL;
