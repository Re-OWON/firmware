// Cases of the page tests: the session writes: WRITE, BOOT with COMMIT, the update file, cuts, the stream of the pieces.
// Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {unhex, hex, blob, appBlob, bootBlob, fpgaBlob} from "./ramloader_page_rig.mjs";
import {plain, raises, DATE, sessionOn, provenSession, fresh, test, same, UNIT64K, PIECE, bytesOf, UPP_GOOD, webProven, unit, DirectPort,
  MemDir, newUnit, originalUnit, DRIVE, SLOT_A, ORACLE} from "./ramloader_page_harness.mjs";

// ---- writes (DONE 1: re-write, app cut, unfreeze, guards, wrong CRC, low battery, cut at half)
test("write: a re-write programs nothing, the FPGA tail stays 0xFF, a part of the drive keeps the rest, bad arguments write nothing", async () => {
  const {session} = await provenSession(await fresh());
  const gapBefore = await bytesOf("fpga_b", 0, 4096), driveBefore = await bytesOf("drive", 0, DRIVE);
  const image = fpgaBlob(70000);
  same(await session.writeArea("fpga_a", image), {area: "fpga_a", offset: 0, length: 70000, crc32: RL.crc32(image)});
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 0]]);      // the header comes last
  same(await unit.query("erased"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, 70000), hex(image));
  assert.equal(await bytesOf("fpga_a", 70000, 2 * UNIT64K - 70000), "ff".repeat(2 * UNIT64K - 70000));
  assert.equal(await bytesOf("fpga_b", 0, 4096), gapBefore);
  same(await unit.query("unfinished"), []);
  const writes = (await unit.query("executed")).WRITE;
  await session.writeArea("fpga_a", image);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 0]]);      // the header comes last
  assert.ok((await unit.query("executed")).WRITE > writes);
  const part = blob(5000, 6);
  await session.writeArea("drive", part, 4096);
  same((await unit.query("programmed")).slice(2), [["drive", 4096], ["drive", 8192]]);
  assert.equal(await bytesOf("drive", 4096, 5000), hex(part));
  assert.equal(await bytesOf("drive", 0, 4096), driveBefore.slice(0, 2 * 4096));
  assert.equal(await bytesOf("drive", 9096, DRIVE - 9096), driveBefore.slice(2 * 9096));
  await raises(RL.Failure, () => session.writeArea("drive", part, DRIVE - 10), "do not fit");
  await raises(RL.Failure, () => session.writeArea("drive", new Uint8Array(0)), "empty");
  await raises(RL.Failure, () => session.writeArea("cal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("internal", part), "read only");
  await raises(RL.Failure, () => session.writeArea("fpga_b", part), "switch");
  assert.equal((await unit.query("programmed")).length, 4);
});

test("write: a cut in an app write is answered by the new-backup sentence (the write changed what the proof is about)", async () => {
  const {session} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 3 * PIECE});
  const err = await raises(RL.Failure, () => session.writeArea("app", appBlob(9000, 41)), "internal flash", "changed since the backup", "new backup");
  assert.ok(!(err instanceof RL.Refused) && !(err instanceof RL.Interrupted));
  assert.equal(await unit.query("reopened"), 1);
  same(await unit.query("programmed"), [["app", 0]]);
});

test("write: FPGA slot B only with its switch", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(30000, 8);
  await session.writeArea("fpga_b", image, 0, true);
  assert.equal(await bytesOf("fpga_b", 0, 30000), hex(image));
  same(await unit.query("programmed"), [["fpga_b", 0]]);
  assert.equal(await bytesOf("fpga_b", 30000, UNIT64K - 30000), "ff".repeat(UNIT64K - 30000));
});

test("write guards: no folder, no manifest, another unit, another state, a damaged file: one sentence and no WRITE", async () => {
  const port = await fresh(), session = await sessionOn(port), dir = new MemDir();
  const before = await bytesOf("drive", 0, DRIVE) + await bytesOf("fpga_a", 0, SLOT_A);
  const check = (files, s = session) => RL.verifyBackup(files, s.hello, "the folder");
  await raises(RL.Failure, () => check({}), "No finished backup");
  await raises(RL.Failure, async () => check(await new RL.FolderStore(dir).readAll()), "No finished backup");
  await session.backup(new RL.FolderStore(dir));
  const files = await new RL.FolderStore(dir).readAll();
  await unit.call({op: "new"});
  await unit.call({op: "unit", set: {chip_id: 0x11111111}});
  await raises(RL.Failure, async () => check(files, await sessionOn(new DirectPort())), "another scope");
  assert.equal((await unit.query("executed")).PROOF, undefined);
  await unit.call({op: "new"});
  await unit.call({op: "unit", poke: [{memory: "internal", offset: 100, xor: 1}]});
  const changed = await sessionOn(new DirectPort());
  await raises(RL.Refused, async () => changed.prove(await check(files, changed)), "another state");
  await fresh();
  const flashed = await sessionOn(new DirectPort());
  for (const name of ["internal.bin", "drive.bin", "fpga.bin", "option.bin"]) {
    const damaged = {...files, [name]: Uint8Array.from(files[name])};
    damaged[name][7] ^= 1;
    await raises(RL.Failure, () => check(damaged, flashed), "damaged", name);
  }
  assert.equal((await unit.query("executed")).PROOF, undefined);
  // a page that skipped its own guards meets the guard of the loader: no WRITE before PROOF
  const image = blob(3000);
  await raises(RL.Refused, async () => { await flashed.stream("CHECK", "drive", 0, 0, image); await flashed.stream("WRITE", "drive", 0, 0, image); }, "backup");
  assert.equal((await unit.query("executed")).WRITE, 1);
  same(await unit.query("erased"), []);
  assert.equal(await bytesOf("drive", 0, DRIVE) + await bytesOf("fpga_a", 0, SLOT_A), before);
});

test("write: a damaged piece is a CRC sentence (nothing written in CHECK, area unfinished in WRITE), a second run repairs it, a wrong proof is refused", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(150000, 9);
  await unit.fault("stream_glitch", {command: "CHECK", offset: 0, mask: 1});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32", "damaged");
  assert.equal((await unit.query("executed")).WRITE, undefined);
  same(await unit.query("erased"), []);
  await unit.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  const err = await raises(RL.Refused, () => session.writeArea("fpga_a", image), "CRC-32");
  assert.equal(RL.REASONS[err.reason], "CrcMismatch");
  same(await unit.query("unfinished"), ["fpga_a"]);
  await session.connect();
  same(session.hello.unfinishedNames(), ["fpga_a"]);
  await session.prove(session.proofCrc);
  await session.writeArea("fpga_a", image);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
  const done = await unit.query("programmed");
  assert.ok(done.filter(([area, offset]) => area === "fpga_a" && offset === 0).length <= 2 && new Set(done.map(String)).size === 3);
  await raises(RL.Refused, () => session.prove(1234), "not the one of the stored backup");
  assert.equal((await unit.query("executed")).PROOF, 3);
  await session.writeArea("fpga_a", fpgaBlob(150000, 17));              // the proof before the wrong one still holds
  assert.equal((await unit.query("executed")).PROOF, 3);
});

test("write: low battery is refused before an erase; the loader reads it where a WRITE opens, so a drop during one stops the next", async () => {
  const {session} = await provenSession(await fresh());
  const image = fpgaBlob(150000, 10);
  await unit.call({op: "unit", set: {battery_mv: 3000}});
  await raises(RL.Refused, () => session.writeArea("fpga_a", image), "battery");
  same(await unit.query("erased"), []);
  assert.equal((await session.status()).batteryMv, 3000);
  await unit.call({op: "unit", set: {battery_mv: 4000}});
  await unit.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: 3000});
  await session.writeArea("fpga_a", image);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  const erased = await unit.query("erased");
  await raises(RL.Refused, () => session.writeArea("fpga_a", fpgaBlob(150000, 16)), "battery");
  same(await unit.query("erased"), erased);
});

test("write: a link cut at half of a WRITE is picked up in the run: reopen, HELLO, proof again, only the missing units", async () => {
  const {session} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  const image = fpgaBlob(150000, 11);
  await session.writeArea("fpga_a", image);
  assert.equal(await unit.query("reopened"), 1);
  const executed = await unit.query("executed");
  assert.equal(executed.HELLO, 2); assert.equal(executed.PROOF, 2);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

test("write: a port that does not come back ends in one sentence; the second run (new port, HELLO shows the unfinished area) writes the rest", async () => {
  const {session, dir, record} = await provenSession(await fresh());
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  const image = fpgaBlob(150000, 12);
  const err = await raises(RL.Interrupted, () => session.writeArea("fpga_a", image), "link to the loader was lost", "writing FPGA slot A", "same step again");
  assert.ok(err.message.includes(" of 150000 bytes"));
  assert.equal(await unit.query("reopened"), 0);
  // the cut is in the second block: the first one is programmed, but for the 64 bytes of its header, which the loader writes last
  same(await unit.query("programmed"), [["fpga_a", 0], ["fpga_a", UNIT64K]]);
  assert.equal(await bytesOf("fpga_a", 0, 64), "ff".repeat(64));
  same(await unit.query("unfinished"), ["fpga_a"]);
  await unit.fault("no_hook");
  await unit.fault("reopen_fails", {value: false});
  await unit.call({op: "new_port"});
  const second = await sessionOn(new DirectPort());
  same(second.hello.unfinishedNames(), ["fpga_a"]);
  await second.prove(await RL.verifyBackup(await new RL.FolderStore(dir).readAll(), second.hello, "the folder", record.files));
  await second.writeArea("fpga_a", image);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  same(await unit.query("unfinished"), []);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

// ---- boot (DONE 1: boot + COMMIT, refusals, silence after COMMIT)
const BOOT_COUNTS = (executed, before) => ["COMMIT", "STATUS", "CRC", "RESET"].map((k) => (executed[k] || 0) - (before[k] || 0));

test("boot: COMMIT, the loader writes alone, STATUS at the deadline of the write, CRC of the boot area, RESET", async () => {
  const events = [];
  const {session, port} = await provenSession(await fresh(), new MemDir(), (e) => events.push(e));
  const image = bootBlob(5000, 13), before = await unit.query("executed"), t0 = port.now();
  await session.bootImage(image);
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(port.now() - t0 >= ORACLE.boot_write_s);
  same(BOOT_COUNTS(await unit.query("executed"), before), [1, 1, 1, 0]);
  same(await session.endUpdate(), {end: "restarted", missing: null});
  assert.equal((await unit.query("executed")).RESET, 1);
  assert.equal(await unit.query("gone"), true);
  assert.ok(session.commitDeadline() > ORACLE.boot_write_s && ORACLE.boot_write_s > RL.replyDeadlineS());
  const sent = events.findIndex((e) => e.what === "commit-sent"), confirmed = events.findIndex((e) => e.what === "commit-confirmed");
  assert.ok(sent >= 0 && confirmed > sent && events[sent].deadlineS === session.commitDeadline());
});

test("boot: the time for the write behind COMMIT is the one of the whole area for a file of any length, longer over the original bootloader, and the tool's", async () => {
  const [[, , , ours], [, , , original]] = ORACLE.commit_samples;
  same([ours, original], [170.5, 255.5]);
  for (const [start, want] of [[newUnit, ours], [originalUnit, original]]) {
    for (const length of [12024, 22320]) {
      await start();
      const events = [], {session} = await provenSession(new DirectPort(), new MemDir(), (e) => events.push(e));
      await session.bootImage(bootBlob(length, 16));
      same(events.filter((e) => e.what === "commit-sent"), [{what: "commit-sent", deadlineS: want}], `${length} bytes`);
    }
  }
});

test("boot: no proof, an image that does not fit, a flash fault after COMMIT (no restart, second try), a CRC that differs (no restart)", async () => {
  const image = bootBlob(5000, 14);
  await fresh();
  const bare = await sessionOn(new DirectPort()), bootBefore = await bytesOf("boot", 0, 5000);
  await raises(RL.Refused, () => bare.bootImage(image), "not ready");
  assert.equal(await bytesOf("boot", 0, 5000), bootBefore);
  await raises(RL.Failure, async () => bare.bootImage(blob(0x6001)), "does not fit");
  await raises(RL.Failure, async () => bare.bootImage(new Uint8Array(0)), "does not fit");
  const {session} = await provenSession(await fresh());
  await unit.call({op: "model", set: {commit_fault: true}});
  await raises(RL.Failure, () => session.bootImage(image), "unfinished", "do not restart");
  assert.equal((await unit.query("executed")).RESET, undefined);
  assert.equal(await unit.query("gone"), false);
  same(await unit.query("unfinished"), ["boot"]);
  await unit.call({op: "model", set: {commit_fault: false}});
  await session.bootImage(image);
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  same(await unit.query("unfinished"), []);
  const {session: second} = await provenSession(await fresh());
  const crc = second.crc.bind(second);
  second.crc = async (...args) => ((await crc(...args)) ^ 1) >>> 0;
  await raises(RL.Failure, () => second.bootImage(image), "CRC-32 of the bootloader", "do not restart");
  assert.equal((await unit.query("executed")).RESET, undefined);
});

test("boot: silence after COMMIT is one sentence that says the state is not known, after the deadline of the write, no RESET", async () => {
  const {session, port} = await provenSession(await fresh());
  await unit.call({op: "model", set: {hang_after_commit: true}});
  const err = await raises(RL.Interrupted, () => session.bootImage(bootBlob(5000, 15)), "not known", "did not answer");
  assert.ok(!(err instanceof RL.LinkLost));
  const executed = await unit.query("executed");
  assert.equal(executed.COMMIT, 1); assert.equal(executed.RESET, undefined);
  assert.ok(port.now() >= session.commitDeadline());
});

test("update file: its app and its FPGA image are written, nothing for the other areas; the app is linked for the address of the loader's app area", async () => {
  const {session} = await provenSession(await fresh());
  const file = UPP_GOOD(), app = RL.sourceBytes("REOWON.UPP", file, "app"), fpga = RL.sourceBytes("REOWON.UPP", file, "fpga_a");
  assert.equal(app.loadAddress, session.hello.row("app").start);
  await session.writeArea("app", app.data);
  assert.equal(await bytesOf("app", 0, app.data.length), hex(app.data));
  same(await unit.query("programmed"), [["app", 0], ["app", 2048], ["app", 0x76800]]);      // the record comes last
  await session.writeArea("fpga_a", fpga.data);
  assert.equal(await bytesOf("fpga_a", 0, fpga.data.length), hex(fpga.data));
  for (const [area, words] of [["boot", "the bootloader"], ["drive", "the drive"], ["fpga_b", "FPGA slot B"]]) {
    assert.throws(() => RL.sourceBytes("REOWON.UPP", file, area), (e) => e instanceof RL.Failure && plain(e.message).includes(`nothing for ${words}`), area);
  }
  const broken = Uint8Array.from(file); broken[broken.length - 1] ^= 1;
  assert.throws(() => RL.sourceBytes("REOWON.UPP", broken, "app"), (e) => e instanceof RL.Failure && e.message.includes("no good update file"));
});

test("update: one proof carries the writes of every area in the order of the tool, the bootloader last", async () => {
  const {session} = await provenSession(await fresh());
  const images = {fpga_b: fpgaBlob(20000, 20000), fpga_a: fpgaBlob(70000, 70000), drive: blob(5000, 5000), app: appBlob(3000, 3000), boot: bootBlob(4000, 4000)};
  for (const area of RL.TOOL.UPDATE_ORDER) {
    if (area === "boot") await session.bootImage(images.boot);
    else await session.writeArea(area, images[area], 0, area === "fpga_b");
  }
  assert.deepEqual([...new Set((await unit.query("programmed")).map(([area]) => area))], ["fpga_b", "fpga_a", "drive", "app", "boot"]);
  assert.equal((await unit.query("executed")).PROOF, 1);
  assert.equal(await bytesOf("boot", 0, 4000), hex(images.boot));
  assert.equal(await bytesOf("app", 0, 3000), hex(images.app));
});

test("rig: a normal write over the streams, with progress", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = fpgaBlob(150000, 31);
  same(await rig.run(session.writeArea("fpga_a", image)), {area: "fpga_a", offset: 0, length: image.length, crc32: RL.crc32(image)});
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  const writes = events.filter((e) => e.what === "write");
  assert.ok(writes.length >= 150 && writes[writes.length - 1].done === image.length && writes[writes.length - 1].total === image.length);
  assert.equal(rig.opens, 1);
});

test("rig: a cut in a WRITE, the page reopens the port by getPorts() and writes the missing units", async () => {
  const rig = await newUnit();
  const {session} = await webProven(rig);
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  rig.serial.replug();
  const image = fpgaBlob(150000, 32), t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.equal(await unit.query("reopened"), 1);
  assert.equal(rig.opens, 2);
  assert.ok(rig.clock.now() - t0 >= RL.DEADLINE.BASE_S + RL.TOOL.RECONNECT_PAUSE_S);
  assert.equal(session.host.port, rig.serial.port);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
});

test("rig: boot with COMMIT over the streams, the wait for the loader's write is the clock of the page", async () => {
  const rig = await newUnit(), events = [];
  const {session} = await webProven(rig, (e) => events.push(e));
  const image = bootBlob(5000, 33), t0 = rig.clock.now();
  await rig.run(session.bootImage(image));
  assert.ok(rig.clock.now() - t0 >= ORACLE.boot_write_s);
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(events.some((e) => e.what === "commit-confirmed"));
  same(await rig.run(session.endUpdate()), {end: "restarted", missing: null});
  assert.equal(await unit.query("gone"), true);
});

test("rig: the cable pulled in a WRITE (a stream error): a lost link at once, the same port object is opened again", async () => {
  const rig = await newUnit(), plug = {pulled: false};
  const {session} = await webProven(rig, (e) => {
    if (e.what === "write" && e.done >= 70 * PIECE && !plug.pulled) { plug.pulled = true; rig.serial.port.unplug(); }
  });
  const image = fpgaBlob(150000, 34), port = rig.serial.port, t0 = rig.clock.now();
  await rig.run(session.writeArea("fpga_a", image));
  assert.ok(plug.pulled && rig.serial.port === port && rig.opens === 2);
  assert.ok(rig.clock.now() - t0 < RL.DEADLINE.BASE_S + 2 * RL.TOOL.RECONNECT_PAUSE_S + 20);
  same(await unit.query("programmed"), [["fpga_a", UNIT64K], ["fpga_a", 2 * UNIT64K], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
});

// ---- Session.stream: a BadOffset of the loader moves the stream to the offset the loader expects (ramloader.py Session.stream)
// A loader that keeps one stream of one request kind. Its rules are those of LoaderModel.piece (ramloader_model.py): `expected` is the length of what
// it holds, an offset that is neither expected nor 0 is refused with BadOffset(expected), offset 0 starts the stream again; its replies
// are pack("<IB", held, finished) (LoaderModel.piece) and the refusal frame is ERROR_KIND with (reason, request kind, detail).
class StreamLoader {
  constructor(total) { this.held = []; this.total = total; this.requests = []; this.script = {}; this.t = 0; this.out = []; this.reader = new RL.FrameReader(); }
  now() { return this.t; }
  async sleep(seconds) { this.t += seconds; }
  async send(bytes) {
    for (const frame of this.reader.feed(bytes)) this.answer(frame);
  }
  async receive(ms) { const data = this.out.splice(0).flatMap((f) => [...f]); if (!data.length) this.t += ms / 1000; return Uint8Array.from(data); }
  reply(frame, payload) { this.out.push(RL.encode(frame.kind | RL.WIRE.REPLY_FLAG, frame.seq, payload)); }
  refuse(frame, reason, detail) {
    const payload = new Uint8Array(6), v = new DataView(payload.buffer);
    v.setUint8(0, Object.keys(RL.REASONS).find((k) => RL.REASONS[k] === reason)); v.setUint8(1, frame.kind); v.setUint32(2, detail, true);
    this.out.push(RL.encode(RL.WIRE.ERROR_KIND, frame.seq, payload));
  }
  answer(frame) {
    const v = new DataView(frame.payload.buffer, frame.payload.byteOffset), offset = v.getUint32(6, true), piece = frame.payload.subarray(18);
    this.requests.push(offset);
    const hook = this.script[this.requests.length];
    if (hook) hook(this);
    if (offset !== this.held.length && offset !== 0) return this.refuse(frame, "BadOffset", this.held.length);
    if (offset === 0) this.held = [];
    this.held.push(...piece);
    const payload = new Uint8Array(5);
    new DataView(payload.buffer).setUint32(0, this.held.length, true);
    payload[4] = this.held.length === this.total ? 1 : 0;
    this.reply(frame, payload);
  }
}

async function streamThrough(script, size = 5 * PIECE + 100) {
  const data = blob(size, 60), loader = new StreamLoader(size), events = [];
  loader.script = script(data);
  const session = new RL.Session(loader, loader, (e) => events.push(e.done), DATE);
  session.hello = {row: () => ({unitBytes: 4096})};
  const crc = await session.stream("CHECK", "app", 0, 0, data);
  return {crc, loader, events, data};
}

test("stream: the loader expects an earlier offset (it lost a piece): the page goes back to it, and in the end no byte is skipped or repeated", async () => {
  const {crc, loader, events, data} = await streamThrough(() => ({3: (l) => { l.held = l.held.slice(0, PIECE); }}));
  assert.equal(crc, RL.crc32(data));
  same(loader.requests, [0, PIECE, 2 * PIECE, PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE]);
  same(events, [PIECE, 2 * PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE, data.length]);
  assert.equal(hex(Uint8Array.from(loader.held)), hex(data));
});

test("stream: the loader is ahead of the page (it took a piece whose reply was lost): the page goes on at the loader's offset, the stream stays whole", async () => {
  const {crc, loader, events, data} = await streamThrough((all) => ({2: (l) => { l.held.push(...all.subarray(PIECE, 2 * PIECE)); }}));
  assert.equal(crc, RL.crc32(data));
  same(loader.requests, [0, PIECE, 2 * PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE]);
  same(events, [PIECE, 3 * PIECE, 4 * PIECE, 5 * PIECE, data.length]);
  assert.equal(hex(Uint8Array.from(loader.held)), hex(data));
});

test("stream: a loader that keeps asking for another offset ends after three resyncs; an offset outside the data is not followed", async () => {
  const size = 3 * PIECE, stubbornLoader = new StreamLoader(size), session = new RL.Session(stubbornLoader, stubbornLoader, () => {}, DATE);
  session.hello = {row: () => ({unitBytes: 4096})};
  const stubborn = session.host;
  let tries = 0;
  stubborn.answer = function (frame) { tries++; this.refuse(frame, "BadOffset", PIECE); };
  const err = await raises(RL.Refused, () => session.stream("CHECK", "app", 0, 0, blob(size, 61)), "expected the next piece of data at offset");
  assert.equal(RL.REASONS[err.reason], "BadOffset");
  assert.equal(tries, 4, "the first request and three resyncs");
  const outsideLoader = new StreamLoader(size), outside = new RL.Session(outsideLoader, outsideLoader, () => {}, DATE);
  outside.hello = session.hello;
  outside.host.answer = function (frame) { this.refuse(frame, "BadOffset", size); };
  await raises(RL.Refused, () => outside.stream("CHECK", "app", 0, 0, blob(size, 62)), `offset ${size}`);
  assert.equal(outside.host.requests.length, 0);
});
