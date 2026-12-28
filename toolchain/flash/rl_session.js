"use strict";
/* The session with the RAM loader: Hello, Session (read, backup, write, bootloader), the check of a stored backup, the two
   stores of the page and the reader of an update file. Loaded after rl_wire.js, in the same two ways. */
const RLSession = ((wire) => {
const {
  WIRE, AREAS, ACCESS, REASONS, DEADLINE, TOOL, AREA_NAMES, EMPTY, crc32, hex8, toHex, sha256Hex, concat, pack, view,
  reasonOf, Failure, LinkLost, Refused, SessionLost, Interrupted, BootWritten, replyDeadlineS, writeDeadlineS,
  UNKNOWN_AFTER_COMMIT, RUN_AGAIN, Link,
} = wire;

// ---------------------------------------------------------------- the session
const AREA_LABEL = {
  internal: "the internal flash", boot: "the bootloader", app: "the app", status: "the status page", cal: "the calibration data",
  opt: "the option bytes", drive: "the drive", fpga_a: "FPGA slot A", gap: "the gap between the FPGA slots", fpga_b: "FPGA slot B",
};
const HELLO_HEAD = 18, ROW_BYTES = 14;
const NO_VERSION = "The loader's reply is not readable: this program and the loader differ in version.";

class Hello {
  constructor(payload) {
    if (payload.length < HELLO_HEAD) throw new Failure(NO_VERSION);
    const v = view(payload);
    this.protocol = v.getUint8(0); this.version = v.getUint16(1, true); this.batteryMv = v.getUint16(3, true);
    this.chipId = v.getUint32(5, true); this.jedecDrive = payload.slice(9, 12); this.jedecFpga = payload.slice(12, 15);
    this.unfinished = v.getUint16(15, true);
    const count = v.getUint8(17);
    if (payload.length < HELLO_HEAD + count * ROW_BYTES) throw new Failure(NO_VERSION);
    if (this.protocol !== WIRE.PROTOCOL) throw new Failure(`The loader speaks protocol ${this.protocol}, this program protocol ${WIRE.PROTOCOL}.`);
    this.areas = {};
    for (let i = 0; i < count; i++) {
      const at = HELLO_HEAD + i * ROW_BYTES;
      this.areas[v.getUint8(at)] = {code: v.getUint8(at), access: v.getUint8(at + 1), start: v.getUint32(at + 2, true),
        length: v.getUint32(at + 6, true), unitBytes: v.getUint32(at + 10, true)};
    }
  }

  row(name) {
    const row = this.areas[AREAS[name]];
    if (row === undefined) throw new Failure(`The loader's table has no area ${AREA_LABEL[name]}.`);
    return row;
  }

  unfinishedNames() { return Object.entries(AREAS).filter(([, code]) => this.unfinished >> code & 1).map(([name]) => name); }
}

function isoDate() { return new Date().toISOString().slice(0, 19) + "+00:00"; }

/* One connection: HELLO done, requests one at a time. `progress({what, area, done, total})` tells how far a long step is. */
class Session {
  constructor(transport, host, progress = () => {}, date = isoDate) {
    this.transport = transport; this.host = host; this.link = new Link(transport, host); this.progress = progress; this.date = date;
    this.hello = null; this.proofCrc = null; this.at = [0, 0];
  }

  async connect() {
    this.hello = new Hello(await this.link.ask("HELLO", Uint8Array.of(WIRE.PROTOCOL), replyDeadlineS()));
    return this.hello;
  }

  ask(kindName, payload = EMPTY, size = {}) { return this.link.ask(kindName, payload, replyDeadlineS(size.length || 0, size.unitBytes || 0)); }

  // Open the port again, say HELLO, and present the backup proof again (the loader starts a session at HELLO).
  async reconnect() {
    await this.host.sleep(TOOL.RECONNECT_PAUSE_S);
    await this.host.reopen();
    this.link.reconnect();
    await this.connect();
    if (this.proofCrc === null) return;
    try { await this.prove(this.proofCrc); } catch (err) {
      if (!(err instanceof Refused) || REASONS[err.reason] !== "CrcMismatch") throw err;
      throw new Failure("The link was lost and the internal flash has changed since the backup (this step wrote it), so the loader no longer " +
        "takes the backup as proof. Take a new backup into another folder, then start the step again.");
    }
  }

  // Run `step`; a lost link or session is picked up again (reconnect, HELLO, backup proof) and `step` run from its start.
  async resumable(step, what) {
    for (let attempt = 0; ; attempt++) {
      try { return await step(); } catch (err) {
        if (!(err instanceof LinkLost || err instanceof SessionLost)) throw err;
        if (attempt === TOOL.RECONNECTS || !(await this.reconnected())) {
          const [done, total] = this.at;
          throw new Interrupted(`The link to the loader was lost while ${what} at ${done} of ${total} bytes. ${err.message} ` +
            "Start the same step again: the loader keeps what it has and writes only what is missing.");
        }
      }
    }
  }

  // The page's recovery after a lost link: HELLO is done; the same checks as after the confirmation, for the bootloader `crc` of `length` bytes.
  recoverBoot(length, crc) {
    return this.finishCommit(length, crc, this.host.now() + writeDeadlineS(length, this.hello.row("boot").unitBytes), null);
  }

  async reconnected() {
    try { await this.reconnect(); return true; } catch (err) {
      if (err instanceof LinkLost || err instanceof SessionLost) return false;
      throw err;
    }
  }

  // ---- single commands
  async crc(area, offset, length) {
    return view(await this.ask("CRC", pack("BII", AREAS[area], offset, length), {length})).getUint32(0, true);
  }

  async read(area, offset, length) {
    const data = await this.ask("READ", pack("BII", AREAS[area], offset, length));
    if (data.length !== length) throw new Failure(`The loader answered a read of ${length} bytes with ${data.length}.`);
    return data;
  }

  async prove(crc) {
    await this.ask("PROOF", pack("I", crc), {length: this.hello.row("internal").length});
    this.proofCrc = crc;
  }

  async status(deadlineS = null) {
    const payload = deadlineS === null ? await this.ask("STATUS") : await this.link.ask("STATUS", EMPTY, deadlineS);
    if (payload.length !== 10) throw new Failure(NO_VERSION);
    const v = view(payload);
    return {phase: v.getUint8(0), area: AREA_NAMES[v.getUint8(1)] || null, nextOffset: v.getUint32(2, true), batteryMv: v.getUint16(6, true),
      unfinished: v.getUint16(8, true)};
  }

  async readAll(area, label) {
    const row = this.hello.row(area), out = new Uint8Array(row.length);
    for (let got = 0; got < row.length;) {
      const piece = await this.read(area, got, Math.min(WIRE.READ_BYTES, row.length - got));
      out.set(piece, got); got += piece.length;
      this.progress({what: "read", area: label, done: got, total: row.length});
    }
    return out;
  }

  // CHECK, WRITE or BOOT of `data` into the area bytes [start, start + data.length), piece by piece.
  async stream(command, area, flags, start, data) {
    const row = this.hello.row(area), total = data.length, crc = crc32(data);
    let offset = 0, resyncs = 0;
    for (;;) {
      const piece = data.subarray(offset, offset + WIRE.PIECE_BYTES), end = offset + piece.length;
      const mayErase = command === "WRITE" ? row.unitBytes : 0;       // any WRITE piece may carry an erase (replyDeadlineS)
      const payload = concat(pack("BBIIII", AREAS[area], flags, start, offset, total, crc), piece);
      let reply;
      try { reply = await this.ask(command, payload, {length: end === total ? total : 0, unitBytes: mayErase}); } catch (err) {
        if (!(err instanceof Refused) || REASONS[err.reason] !== "BadOffset" || resyncs >= 3 || !(err.detail < total)) throw err;
        resyncs += 1; offset = err.detail;
        continue;
      }
      if (reply.length !== 5) throw new Failure(NO_VERSION);
      const nextOffset = view(reply).getUint32(0, true), stage = reply[4];
      if (nextOffset !== end || stage !== (end === total ? 1 : 0)) {
        throw new Failure(`The loader answered at offset ${offset} with next offset ${nextOffset}, stage ${stage}: it is out of step, start again.`);
      }
      offset = end; this.at = [offset, total];
      this.progress({what: command.toLowerCase(), area, done: offset, total});
      if (stage) return crc;
    }
  }

  // ---- backup: every file of BACKUP_FILES, then manifest.json last. `store` keeps the files (see FolderStore, DownloadStore).
  async backup(store) {
    if (await store.hasManifest()) throw new Failure("This folder already holds a backup (it has a manifest.json): choose another folder.");
    const files = {};
    for (const [name, areas] of TOOL.BACKUP_FILES) files[name] = await this.backupFile(store, name, areas);
    const h = this.hello;
    const areaTable = {};
    for (const r of Object.values(h.areas)) areaTable[AREA_NAMES[r.code]] = {start: r.start, length: r.length, unit_bytes: r.unitBytes, access: r.access};
    const record = {chip_id: hex8(h.chipId), jedec_drive: toHex(h.jedecDrive), jedec_fpga: toHex(h.jedecFpga), loader_version: h.version,
      protocol: h.protocol, date: this.date(), files, areas: areaTable};
    await store.put("manifest.json", new TextEncoder().encode(JSON.stringify(record, null, 2)));
    return record;
  }

  // The loader's CRC of a second read of each area must equal the CRC of the stored bytes; one difference leaves no manifest.
  async backupFile(store, name, areas) {
    const rows = areas.map((a) => this.hello.row(a));
    for (let i = 1; i < rows.length; i++) {
      if (rows[i - 1].start + rows[i - 1].length !== rows[i].start) {
        throw new Failure(`The loader's areas ${areas.map((a) => AREA_LABEL[a]).join(", ")} are not one piece: ${name} cannot be backed up as one file.`);
      }
    }
    const data = concat(...(await sequence(areas.map((area) => () => this.readAll(area, name)))));
    const stored = (await store.put(name, data)) || data;
    const parts = [];
    let at = 0;
    for (const [i, area] of areas.entries()) {
      const mine = crc32(stored.subarray(at, at + rows[i].length)), theirs = await this.crc(area, 0, rows[i].length);
      if (mine !== theirs) {
        throw new Failure(`The backup of ${name} is not trusted: the loader's second read of ${AREA_LABEL[area]} gives CRC-32 ${hex8(theirs)}, ` +
          `the stored bytes give ${hex8(mine)}. No manifest was written; take the backup again.`);
      }
      parts.push({area, offset: at, length: rows[i].length, crc32: hex8(mine)});
      at += rows[i].length;
    }
    return {length: stored.length, crc32: hex8(crc32(stored)), sha256: await sha256Hex(stored), parts};
  }

  // ---- write and boot
  // What is refused before the loader is asked for anything; returns the flags of the WRITE requests.
  checkWritable(area, data, offset = 0, unfreeze = false) {
    const row = this.hello.row(area), label = AREA_LABEL[area];
    if (row.access === ACCESS.READ_ONLY || area === "internal") throw new Failure(`The loader does not write ${label}: it is read only.`);
    if (row.access === ACCESS.UNITS_FLAG && !unfreeze) throw new Failure(`${label} is the frozen fallback: it is written only when its switch is on.`);
    if (!data.length) throw new Failure(`The file for ${label} is empty.`);
    if (offset < 0 || offset + data.length > row.length) throw new Failure(`${data.length} bytes at offset ${offset} do not fit ${label} (${row.length} bytes).`);
    return unfreeze && area === "fpga_b" ? WIRE.UNFREEZE : 0;
  }

  async writeArea(area, data, offset = 0, unfreeze = false) {
    const flags = this.checkWritable(area, data, offset, unfreeze), label = AREA_LABEL[area];
    const crc = await this.resumable(async () => {
      await this.link.requirePinnedImage();        // before the CHECK: no long check of data that is then not written
      await this.stream("CHECK", area, flags, offset, data);
      return this.stream("WRITE", area, flags, offset, data);
    }, `writing ${label}`);
    return {area, offset, length: data.length, crc32: crc};
  }

  checkBootImage(image) {
    const row = this.hello.row("boot");
    if (!image.length || image.length > row.length) throw new Failure(`The bootloader image of ${image.length} bytes is empty or does not fit the area of ${row.length} bytes.`);
    return row;
  }

  async bootImage(image) {
    const row = this.checkBootImage(image), crc = crc32(image);
    await this.resumable(() => this.stream("BOOT", "boot", 0, 0, image), "sending the bootloader");
    return this.commitBoot(image.length, crc);
  }

  /* The confirmation in ONE session, never resumed or repeated in a new one (from its first byte on the loader may write the bootloader
     for seconds with no host, and may be cut, restart or lose the reply meanwhile). A refusal of it is a refusal: the loader did not take
     it. A lost link or session from its first byte on goes one way: open the port again and HELLO WITHOUT the backup proof, within the
     deadline of the write, then the checks of `afterCommit`. */
  async commitBoot(length, crc) {
    const deadline = this.host.now() + writeDeadlineS(length, this.hello.row("boot").unitBytes);
    this.progress({what: "commit-sent", deadlineS: deadline - this.host.now()});
    let lost = null;
    try { await this.ask("COMMIT", pack("II", length, crc)); } catch (err) {
      if (!(err instanceof LinkLost || err instanceof SessionLost)) throw err;
      lost = err;
    }
    return this.finishCommit(length, crc, deadline, lost);
  }

  /* The loop after the confirmation (also the page's recovery when the link was lost: the new session has said HELLO already, `lost`
     is null then). A loader that restarted reports nothing unfinished, so the CRC-32 of the bootloader against the file is the only
     sign of a half written bootloader. */
  async finishCommit(length, crc, deadline, lost) {
    for (let attempt = 0; attempt < 2; attempt++) {
      try {
        if (lost !== null) { await this.helloAfterCommit(deadline, lost); lost = null; }
        return await this.afterCommit(length, crc);
      } catch (err) {
        if (err instanceof LinkLost || err instanceof SessionLost) lost = err;
        else if (err instanceof Refused) throw new Interrupted(UNKNOWN_AFTER_COMMIT(reasonOf(err)));
        else throw err;
      }
    }
    throw new Interrupted(UNKNOWN_AFTER_COMMIT(reasonOf(lost)));
  }

  // The port again and HELLO with no proof (a proof would be refused: the write changed the internal flash), again and again until `deadline`.
  async helloAfterCommit(deadline, cause) {
    for (;;) {
      await this.host.sleep(TOOL.RECONNECT_PAUSE_S);
      try {
        await this.host.reopen();
        this.link.reconnect();
        this.hello = new Hello(await this.link.ask("HELLO", Uint8Array.of(WIRE.PROTOCOL), Math.max(DEADLINE.BASE_S, deadline - this.host.now())));
        this.proofCrc = null;
        return;
      } catch (err) {
        if (err instanceof LinkLost || err instanceof SessionLost) cause = err;
        else if (err instanceof Failure) throw new Interrupted(UNKNOWN_AFTER_COMMIT(reasonOf(err)));
        else throw err;
      }
      if (this.host.now() >= deadline) throw new Interrupted(UNKNOWN_AFTER_COMMIT(reasonOf(cause)));
    }
  }

  /* The loader answers the confirmation, writes with no host, and is alive again; it does not restart by itself. Wait up to the deadline
     of the write for its state, compare the CRC-32 of the bootloader with the file's, then restart it. Every sentence of a failure here
     says: do not restart or switch the unit off (the bootloader may be half written). */
  async afterCommit(length, crc) {
    const row = this.hello.row("boot");
    const status = await this.status(writeDeadlineS(length, row.unitBytes));
    if (status.unfinished >> AREAS.boot & 1) {
      throw new Failure("The loader reports the bootloader unfinished after the confirmation (the flash did not take it). It is still running: " +
        `do not restart the unit or switch it off, ${RUN_AGAIN}.`);
    }
    const got = await this.crc("boot", 0, length);
    if (got !== crc) {
      throw new Failure(`After the confirmation the loader's CRC-32 of the bootloader is ${hex8(got)}, not ${hex8(crc)}: the bootloader may be half ` +
        `written or not written at all, so do not restart the unit or switch it off, ${RUN_AGAIN}.`);
    }
    this.progress({what: "commit-confirmed"});
    try { await this.ask("RESET"); } catch (err) {
      if (err instanceof LinkLost) { /* the reply is sent before the restart, but a cut link at the restart is what a restart looks like */ }
      else if (err instanceof SessionLost) throw err;            // `finishCommit` says HELLO once more and comes back here
      else if (err instanceof Refused) {
        throw new BootWritten(`The bootloader is written and its CRC-32 ${hex8(crc)} is confirmed, but the loader did not restart the unit ` +
          `(${reasonOf(err)}): switch it off and on.`);
      } else throw err;
    }
    return `The bootloader is written and its CRC-32 ${hex8(crc)} is confirmed; the unit was restarted.`;
  }
}

async function sequence(steps) {
  const out = [];
  for (const step of steps) out.push(await step());
  return out;
}

// ---------------------------------------------------------------- backup files from the disk
const NO_BACKUP_FILES = (where) => `No finished backup in ${where} (manifest.json or a file is missing or unreadable): take a backup first, ` +
  "or choose the files of an earlier one.";

async function describeFile(data) { return {length: data.length, crc32: hex8(crc32(data)), sha256: await sha256Hex(data)}; }

function sameFile(got, want) { return got.length === want.length && got.crc32 === want.crc32 && got.sha256 === want.sha256; }

/* `files`: name -> bytes READ FROM THE DISK. Checks them against manifest.json (length, CRC-32, SHA-256), against `expected` (the
   record of a backup taken in this session, when there is one), and the manifest against this unit; returns the CRC-32 of the
   internal flash file, which is what the loader is shown as proof. */
async function verifyBackup(files, hello, where, expected = null) {
  let manifest;
  try {
    manifest = JSON.parse(new TextDecoder("utf-8", {fatal: true}).decode(files["manifest.json"]));
    if (!manifest || typeof manifest !== "object" || !manifest.files) throw new TypeError("no files");
  } catch (err) { throw new Failure(NO_BACKUP_FILES(where)); }
  const crcs = {};
  for (const [name] of TOOL.BACKUP_FILES) {
    const data = files[name], want = manifest.files[name];
    if (!data || !want) throw new Failure(NO_BACKUP_FILES(where));
    const got = await describeFile(data);
    if (!sameFile(got, want)) throw new Failure(`The backup in ${where} is damaged: ${name} differs from its manifest. Take a new backup.`);
    if (expected && !sameFile(got, expected[name])) throw new Failure(`The saved file ${name} is not the one just read from the unit: save the backup again.`);
    crcs[name] = crc32(data);
  }
  if (manifest.chip_id !== hex8(hello.chipId) || manifest.jedec_drive !== toHex(hello.jedecDrive) || manifest.jedec_fpga !== toHex(hello.jedecFpga)) {
    throw new Failure(`The backup in ${where} is of another unit: its chip and flash ids differ from this one's.`);
  }
  if (manifest.files["internal.bin"].length !== hello.row("internal").length) {
    throw new Failure(`The backup in ${where} has another internal flash size than the loader reports.`);
  }
  return crcs["internal.bin"];
}

const BACKUP_NAMES = ["manifest.json", ...TOOL.BACKUP_FILES.map(([name]) => name)];

// A backup folder (a directory handle of the browser): files are written, then read back from the disk.
class FolderStore {
  constructor(dir) { this.dir = dir; }

  async hasManifest() {
    try { await this.dir.getFileHandle("manifest.json"); return true; } catch (err) {
      if (err && err.name === "NotFoundError") return false;
      throw err;
    }
  }

  // Writes the file, then returns what the disk holds of it.
  async put(name, data) {
    const handle = await this.dir.getFileHandle(name, {create: true});
    const out = await handle.createWritable();
    await out.write(data);
    await out.close();
    return this.readOne(name);
  }

  async readOne(name) {
    const file = await (await this.dir.getFileHandle(name)).getFile();
    return new Uint8Array(await file.arrayBuffer());
  }

  async readAll() {
    const files = {};
    for (const name of BACKUP_NAMES) {
      try { files[name] = await this.readOne(name); } catch (err) { if (!err || err.name !== "NotFoundError") throw err; }
    }
    return files;
  }
}

// Without a folder: the files are handed to the browser as downloads; the user chooses the saved files again (readChosen).
class DownloadStore {
  constructor(download) { this.download = download; }

  async hasManifest() { return false; }

  async put(name, data) { this.download(name, data); return null; }
}

// The files the user chose again: name -> bytes read from the disk.
async function readChosen(fileList) {
  const files = {};
  for (const file of fileList) if (BACKUP_NAMES.includes(file.name)) files[file.name] = new Uint8Array(await file.arrayBuffer());
  return files;
}

// ---------------------------------------------------------------- REOWON.UPP (the reader of toolchain/package/package.py)
const UPP = {FIELDS: 56, HEADER: 60, VERSION: 1};

function parseUpdateFile(blob) {
  if (blob.length < UPP.HEADER) throw new Error("shorter than a header");
  const v = view(blob);
  const magic = new TextDecoder().decode(blob.subarray(0, 8));
  if (magic !== TOOL.PACKAGE_MAGIC || v.getUint32(8, true) !== UPP.VERSION) throw new Error(`no update file of version ${UPP.VERSION}`);
  if (v.getUint32(UPP.FIELDS, true) !== crc32(blob.subarray(0, UPP.FIELDS))) throw new Error("header CRC");
  const head = {commit: toHex(blob.subarray(12, 32)), loadAddress: v.getUint32(32, true), appLength: v.getUint32(36, true),
    appCrc: v.getUint32(40, true), fpgaLength: v.getUint32(44, true), fpgaCrc: v.getUint32(48, true), imageId: v.getUint16(52, true),
    mapRev: v.getUint16(54, true)};
  if (blob.length !== UPP.HEADER + head.appLength + head.fpgaLength) throw new Error("file length");
  const app = blob.slice(UPP.HEADER, UPP.HEADER + head.appLength), image = blob.slice(UPP.HEADER + head.appLength);
  if (crc32(app) !== head.appCrc || crc32(image) !== head.fpgaCrc) throw new Error("image CRC");
  return {commit: head.commit, loadAddress: head.loadAddress, app, fpga: head.fpgaLength ? {image, imageId: head.imageId, mapRev: head.mapRev} : null};
}

function isUpdateFile(blob) { return new TextDecoder().decode(blob.subarray(0, 8)) === TOOL.PACKAGE_MAGIC; }

// The reasons of parseUpdateFile are those of package.py (the test compares them); the user is told them without the word CRC.
const UPP_WHY = {"header CRC": "the checksum of its header is wrong", "image CRC": "the checksum of an image is wrong"};

/* The bytes for `area` out of the file `name`: a REOWON.UPP gives its app or its FPGA image, any other file is the image itself. */
function sourceBytes(name, blob, area) {
  if (!isUpdateFile(blob)) return {data: blob, loadAddress: null};
  let pack;
  try { pack = parseUpdateFile(blob); } catch (err) { throw new Failure(`${name} is no good update file (${UPP_WHY[err.message] || err.message}).`); }
  if (area === "app") return {data: pack.app, loadAddress: pack.loadAddress};
  if (area === "fpga_a" && pack.fpga) return {data: pack.fpga.image, loadAddress: null};
  throw new Failure(`${name} holds ${pack.fpga ? "an app and an FPGA image" : "an app only"}: it has nothing for ${AREA_LABEL[area]}.`);
}

return {
  AREA_LABEL, HELLO_HEAD, ROW_BYTES, Hello, isoDate, Session, verifyBackup, FolderStore, DownloadStore, readChosen,
  UPP, parseUpdateFile, isUpdateFile, sourceBytes,
};
})(typeof module === "object" ? require("./rl_wire.js") : RLWire);
if (typeof module === "object") module.exports = RLSession;
