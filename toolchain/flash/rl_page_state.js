"use strict";
/* What only the web page needs beside the drawing: the Web Serial adapter (WebSerialTransport for the bytes, WebSerialPort for
   choosing, opening and reopening), one pure function from the state of the page to the allowed actions (allowedActions) and
   the Controller. Loaded after rl_wire.js and rl_session.js; RL is all three files in one object, for the drawing code and
   the tests. */
const RL = ((wire, session) => {
const {
  USB, TOOL, AREA_NAMES, EMPTY, crc32, hex8, concat, reasonOf, Failure, LinkLost, Refused, SessionLost, Interrupted,
  BootWritten, NOT_RUNNING, parsePin,
} = wire;
const {AREA_LABEL, isoDate, Session, verifyBackup, FolderStore, DownloadStore, readChosen, isUpdateFile, sourceBytes} = session;

// ---------------------------------------------------------------- the Web Serial adapter
const NO_SERIAL = "This browser cannot use a serial port: open this page in a current desktop browser that offers Web Serial.";
const SERIAL_FILTERS = [{usbVendorId: USB.vendor, usbProductId: USB.product}];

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

  async close() {
    await this.transport.detach();
    if (this.port) await ignoringErrors(() => this.port.close());
  }

  // The unit was unplugged and plugged in again, or the loader restarted: close, find the unit among the ports the user allowed, open.
  async reopen() {
    await this.close();
    let listed = [];
    try { listed = (await this.serial.getPorts()).filter((p) => p.getInfo().usbVendorId === USB.vendor && p.getInfo().usbProductId === USB.product); } catch (err) { /* none listed */ }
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
const FILE_AREAS = TOOL.UPDATE_ORDER;
const WRITE_AREAS = FILE_AREAS.filter((area) => area !== "boot");
const BUSY = "Another step is still running: wait until it has finished.";
const NOT_CONNECTED = "The scope is not connected: connect first.";
const LINK_LOST = "The link to the scope is lost: check the cable and connect again.";
const NO_FOLDER = "This browser cannot save into a folder: take the backup as downloads and choose the saved files again.";
const FPGA_B_SWITCH = "FPGA slot B is the frozen fallback: it is written only when its switch is on.";
const BOOT_UNFINISHED = "The bootloader on the unit is not finished: write the bootloader again first, and do not switch the unit off.";
const BOOT_UNFINISHED_NOW = "The bootloader on the unit is not the file's, it may be half written: do not switch the unit off.";
const BACKUP_SENTENCE = {
  none: "Nothing is written before a backup of the unit has been read back from the disk and found equal: take a backup first, or load the folder of an earlier one.",
  saved: "The backup files are saved but not compared with the unit yet: choose the saved files again.",
  stale: "The unit was written after this backup, so it no longer shows the unit as it is: take a new backup first.",
};

function gates(s) {
  const idle = [!s.busy, BUSY];
  const bootDone = [!s.afterCommit, BOOT_UNFINISHED];
  const online = [s.link === "connected", s.link === "lost" ? LINK_LOST : NOT_CONNECTED];
  const backedUp = [s.backup === "proven", BACKUP_SENTENCE[s.backup]];
  const folder = [s.folderSupported, NO_FOLDER];
  return {
    connect: [idle, [s.serialSupported, NO_SERIAL], [s.link !== "connected", "The scope is connected already."]],
    readState: [idle, online],
    backupFolder: [idle, online, folder],
    backupDownload: [idle, online],
    loadFolder: [idle, online, folder],
    loadFiles: [idle, online],
    chooseFile: [idle], chooseUpdateFile: [idle], removeFile: [idle], setUnfreeze: [idle], setBootConfirmed: [idle],
    write: [idle, online, bootDone, backedUp, [WRITE_AREAS.some((area) => s.files[area]), "Choose the files to write first."],
      [!s.files.fpga_b || s.unfreeze, FPGA_B_SWITCH], [!s.fileProblems.write, s.fileProblems.write]],
    boot: [idle, online, backedUp, [!!s.files.boot, "Choose the bootloader file first."],
      [s.bootConfirmed, "Confirm first that you know the risk of writing the bootloader."], [!s.fileProblems.boot, s.fileProblems.boot]],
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
  if (s.afterCommit || s.busy === "boot") {
    return "The bootloader is being written: leaving now, or unplugging the scope, can leave it unable to start.";
  }
  if (s.busy === "write") return "A write is running: leaving now, or unplugging the scope, leaves an area of the flash unfinished.";
  return null;
}

const BUSY_TEXT = {
  connect: "connecting", readState: "reading the state", backupFolder: "taking the backup", backupDownload: "taking the backup",
  loadFolder: "comparing the backup with the unit", loadFiles: "comparing the backup with the unit", chooseFile: "reading the file",
  chooseUpdateFile: "reading the file", write: "writing", boot: "writing the bootloader",
};

// The one next thing the user does: {id, text}.
function nextStep(s) {
  const step = (id, text) => ({id, text});
  if (!s.serialSupported) return step("unsupported", NO_SERIAL);
  if (s.busy) return step("wait", `Wait: the page is ${BUSY_TEXT[s.busy]}.`);
  if (s.afterCommit && s.link === "lost") {
    return step("connect", "The link was lost while the bootloader was being written. Do not switch the unit off. Check the cable, give the scope a minute, " +
      "then press Connect: the page then checks the bootloader.");
  }
  if (s.written.length && !Object.keys(s.files).length) return step("done", "Everything chosen is written. You can disconnect the scope.");
  if (s.link !== "connected") {
    return s.link === "lost" ? step("connect", LINK_LOST) : step("connect", "Start the loader on the scope, connect the USB cable, then press Connect.");
  }
  if (s.afterCommit) {
    const todo = (id, text) => step(id, `${BOOT_UNFINISHED_NOW} ${text}`);
    if (s.backup === "saved") return todo("loadFiles", BACKUP_SENTENCE.saved);
    if (s.backup !== "proven") return todo("backup", "Take a new backup of the scope, or load the folder of an earlier one, then write the bootloader again.");
    if (!s.files.boot) return todo("chooseBoot", "Choose the bootloader file again, then write it.");
    if (s.fileProblems.boot) return todo("fixFiles", s.fileProblems.boot);
    return todo(s.bootConfirmed ? "boot" : "confirmBoot", s.bootConfirmed ? "Press Write bootloader." :
      "Confirm the risk of writing the bootloader, then press Write bootloader.");
  }
  if (s.backup === "saved") return step("loadFiles", BACKUP_SENTENCE.saved);
  if (s.backup === "none" || s.backup === "stale") {
    return step("backup", s.backup === "stale" ? BACKUP_SENTENCE.stale : "Take a backup of the scope, or load the folder of an earlier one.");
  }
  const chosen = WRITE_AREAS.some((area) => s.files[area]);
  if (!chosen && !s.files.boot) {
    return step("chooseFiles", "Choose the files to write.");
  }
  if (s.files.fpga_b && !s.unfreeze) return step("switch", FPGA_B_SWITCH);
  if (s.fileProblems.write) return step("fixFiles", s.fileProblems.write);
  if (chosen) return step("write", "Press Write: the files are written and read back.");
  if (s.fileProblems.boot) return step("fixFiles", s.fileProblems.boot);
  return s.bootConfirmed ? step("boot", "Press Write bootloader.") : step("confirmBoot", "Confirm the risk of writing the bootloader, then press Write bootloader.");
}

// ---------------------------------------------------------------- the controller
const isLost = (err) => err instanceof LinkLost || err instanceof SessionLost || err instanceof Interrupted;

function describeUnit(hello) {
  return {version: hello.version, batteryMv: hello.batteryMv, chipId: hex8(hello.chipId), unfinished: hello.unfinishedNames(),
    areas: Object.values(hello.areas).map((r) => ({name: AREA_NAMES[r.code], label: AREA_LABEL[AREA_NAMES[r.code]], start: r.start, length: r.length,
      unitBytes: r.unitBytes, access: r.access}))};
}

const writtenText = (done) => `Written, read back and found equal: ${done.map((w) => `${AREA_LABEL[w.area]} (${w.length} bytes)`).join(", ")}.`;

/* Everything the page keeps, and the only way to a write: every method goes through the gates (blockedBy) in this class, sets `busy`
   before its first await and never rejects; it answers {ok: true} or {ok: false, text, blocked?}. `blocked` = refused by the gates, nothing
   was sent and the state is unchanged; otherwise the text is also in state.error. `onChange(state)` runs after every change.
   state: serialSupported, folderSupported, link (none|connected|lost), busy (null or the name of the running action), afterCommit
   (COMMIT sent, STATUS not read yet), backup (none|saved|proven|stale), unfreeze, bootConfirmed, files {area: {name, length}}, upp
   ({name, areas} or null), unit, status, progress ({what, area, done, total}), message, error ({text, now, todo}), written,
   fileProblems ({write, boot}: what is wrong with the chosen files, as far as the unit is known). */
class Controller {
  constructor({serial, clock, folderSupported, download, onChange = () => {}, date = isoDate, pin = null}) {
    this.serial = serial; this.clock = clock; this.pin = pin; this.download = download; this.onChange = onChange; this.date = date;
    this.port = this.session = this.record = null; this.sources = {};
    this.pendingBoot = this.bootTry = null; this.afterBefore = false;
    this.state = {serialSupported: !!serial, folderSupported: !!folderSupported, link: "none", busy: null, afterCommit: false, backup: "none",
      unfreeze: false, bootConfirmed: false, files: {}, upp: null, unit: null, status: null, progress: null, message: null, error: null,
      written: [], fileProblems: {write: null, boot: null}};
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
    this.set({busy: action, error: null, message: null});
    return this.finish(action, step);
  }

  async finish(action, step) {
    const after = action === "boot" ? {bootConfirmed: false} : {};
    try { await step(); } catch (err) {
      if (isLost(err) || this.state.link !== "connected") await this.closePort();
      return this.failed(err, after);
    }
    this.set({busy: null, ...after});
    return {ok: true};
  }

  // A change of the choice only (no unit involved): the same gates, no busy.
  change(action, step) {
    try { this.guard(action); } catch (err) { return {ok: false, blocked: true, text: err.message}; }
    step();
    return {ok: true};
  }

  failed(err, after = {}) {
    const patch = {busy: null, ...after};
    if (isLost(err)) Object.assign(patch, {link: "lost", backup: "none", unit: null});
    if (err instanceof Refused) patch.afterCommit = this.afterBefore;       // refused: this step started no write of the bootloader
    const text = err instanceof Failure ? err.message : `The page met a fault it does not know (${reasonOf(err)}).`;
    if (this.session && this.session.proofCrc === null && this.state.backup === "proven") patch.backup = "none";     // a new session says HELLO with no proof
    Object.assign(this.state, patch);
    const now = this.state.afterCommit ? (this.state.link === "lost" ? "The loader may still be writing the bootloader, or the bootloader may be half written. Do not switch the unit off." :
      "The loader is running, but the bootloader on the unit is not the file's and may be half written. Do not switch the unit off.") :
      this.state.link === "lost" ? "The link to the scope is lost; the loader keeps what it has written so far." :
        "The scope is still connected and no step is running.";
    this.set({error: {text, now, todo: nextStep(this.state).text}});
    return {ok: false, text};
  }

  async closePort() {
    const port = this.port;
    this.port = this.session = null;
    if (port) await port.close();
  }

  onProgress(e) {
    if (e.what === "commit-sent") this.pendingBoot = this.bootTry;
    if (e.what === "commit-sent") this.set({afterCommit: true, progress: {what: "commit", area: "boot", done: 0, total: 0, deadlineS: e.deadlineS}});
    else if (e.what === "commit-confirmed") this.set({afterCommit: false});
    else this.set({progress: {what: e.what, area: e.area, done: e.done, total: e.total}});
  }

  // ---- the unit
  connect() {
    return this.act("connect", async () => {
      this.set({written: []});
      const port = new WebSerialPort(this.serial, this.clock, this.pin);
      await port.choose();
      this.port = port;
      await port.open();
      this.session = new Session(port.transport, port, (e) => this.onProgress(e), this.date);
      const hello = await this.session.connect();
      if (this.state.afterCommit && this.pendingBoot) {          // the bootloader may be half written: that is looked at before anything else
        this.set({link: "connected", unit: describeUnit(hello)});
        this.judge();
        return this.recoverBoot();
      }
      const status = await this.session.status();
      this.set({link: "connected", unit: describeUnit(hello), status});
      this.judge();
    });
  }

  readState() {
    return this.act("readState", async () => {
      if (this.state.afterCommit && this.pendingBoot) return this.recoverBoot();
      const status = await this.session.status();
      this.set({status});
    });
  }

  /* The link was lost after the bootloader was confirmed (or the CRC-32 of it did not equal the file's): the unit says what it holds, the
     warning stays until that is the file's. A loader that restarted says nothing is unfinished, so the CRC-32 of the bootloader decides. */
  async recoverBoot() {
    const pending = this.pendingBoot;
    let text;
    try { text = await this.session.recoverBoot(pending.length, pending.crc); } catch (err) {
      if (!(err instanceof BootWritten)) throw err;
      text = err.message;
    }
    await this.bootWritten(text, pending);
  }

  // The bootloader of the unit is the file's and the unit was restarted: the link ends here.
  async bootWritten(text, pending) {
    const file = this.state.files.boot;
    if (file && file.name === pending.name && file.length === pending.length) { delete this.sources.boot; delete this.state.files.boot; }
    this.pendingBoot = null;
    this.set({files: {...this.state.files}, afterCommit: false, backup: "stale", written: [{area: "boot", length: pending.length, crc32: pending.crc}],
      message: text, unit: null});
    await this.closePort();
    this.set({link: "none"});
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
      if (!isUpdateFile(blob)) throw new Failure(`${file.name} is no update file (REOWON.UPP).`);
      const areas = ["app"];
      sourceBytes(file.name, blob, "app");
      try { sourceBytes(file.name, blob, "fpga_a"); areas.push("fpga_a"); } catch (err) { /* an app only */ }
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
    this.set({files: {...this.state.files, [area]: {name: source.name, length}}, ...(area === "boot" ? {bootConfirmed: false} : {})});
    this.judge();
  }

  dropUpp() {
    for (const area of (this.state.upp ? this.state.upp.areas : [])) { delete this.sources[area]; delete this.state.files[area]; }
    this.state.upp = null;
  }

  removeFile(area) {
    return this.change("removeFile", () => {
      if (this.sources[area] && this.sources[area].fromUpp) this.dropUpp();
      delete this.sources[area]; delete this.state.files[area];
      this.set({files: {...this.state.files}, ...(area === "boot" ? {bootConfirmed: false} : {})});
      this.judge();
    });
  }

  setUnfreeze(on) { return this.change("setUnfreeze", () => { this.set({unfreeze: !!on}); this.judge(); }); }

  setBootConfirmed(on) { return this.change("setBootConfirmed", () => this.set({bootConfirmed: !!on})); }

  // What is wrong with the chosen files, as far as the unit is known (its areas and its app address).
  judge() {
    const problems = {write: null, boot: null};
    if (this.session) {
      const first = (check) => { try { check(); return null; } catch (err) { return err instanceof Failure ? err.message : String(err); } };
      problems.write = first(() => this.buildPlan());
      problems.boot = first(() => this.buildBootPlan());
    }
    this.set({fileProblems: problems});
  }

  // Every file against the unit, before anything is sent: [{area, data}] in the order of the update.
  buildPlan() {
    const appStart = this.session.hello.row("app").start, plan = [];
    for (const area of WRITE_AREAS) {
      const source = this.sources[area];
      if (!source) continue;
      const {data, loadAddress} = sourceBytes(source.name, source.blob, area);
      if (loadAddress !== null && loadAddress !== appStart) {
        throw new Failure(`${source.name} is linked for the address 0x${hex8(loadAddress)}, but the app area of the loader starts at 0x${hex8(appStart)}.`);
      }
      this.session.checkWritable(area, data, 0, this.state.unfreeze);
      plan.push({area, data});
    }
    return plan;
  }

  buildBootPlan() {
    const source = this.sources.boot;
    if (!source) return null;
    const data = sourceBytes(source.name, source.blob, "boot").data;
    this.session.checkBootImage(data);
    return data;
  }

  // ---- the writes
  write() {
    return this.act("write", async () => {
      const plan = this.buildPlan(), written = [];
      for (const {area, data} of plan) {
        written.push(await this.session.writeArea(area, data, 0, this.state.unfreeze));
        delete this.sources[area]; delete this.state.files[area];
        this.set({written: [...written], files: {...this.state.files}, ...(area === "app" ? {backup: "stale"} : {})});
      }
      if (this.state.upp && !this.state.upp.areas.some((area) => this.sources[area])) this.set({upp: null});
      this.set({message: writtenText(written)});
      this.judge();
    });
  }

  boot() {
    return this.act("boot", async () => {
      const image = this.buildBootPlan();
      this.bootTry = {name: this.state.files.boot.name, length: image.length, crc: crc32(image)};
      let text;
      try { text = await this.session.bootImage(image); } catch (err) {
        if (!(err instanceof BootWritten)) throw err;
        text = err.message;
      }
      await this.bootWritten(text, this.bootTry);
    });
  }
}

return {
  ...wire, ...session,
  NO_SERIAL, browserClock, WebSerialTransport, WebSerialPort, FILE_AREAS, WRITE_AREAS, BACKUP_SENTENCE, gates,
  allowedActions, blockedBy, leaveWarning, BUSY_TEXT, nextStep, Controller,
};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire, typeof module === "object" ? require("./rl_session.js") : RLSession);
if (typeof module === "object") module.exports = RL;
