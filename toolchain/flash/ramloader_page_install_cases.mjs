// Cases of the page tests: the user presses Install: the bootloader, the order, a cut, the first install, the end sentences.
// Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {hex, blob, appBlob, bootBlob, fpgaBlob} from "./ramloader_page_rig.mjs";
import {plain, test, same, PIECE, bytesOf, UPP_GOOD, fileOf, controllerOn, ok, blockedWith, connectedPage, provenPage, asked, COMMIT_WORDS, bootPage,
  kindsSent, RESTARTED, NO_FIRMWARE, REST_LEFT, originalUnit, unit, MemDir} from "./ramloader_page_harness.mjs";

test("controller: no bootloader write without its confirmation; the confirmation is used up by one try", async () => {
  const {rig, c} = await provenPage(), image = bootBlob(4000, 42);
  ok(await c.chooseFile("boot", fileOf("boot.bin", image)));
  const before = await asked(rig);
  blockedWith(await c.install(), "risk of writing the bootloader");
  assert.deepEqual(await asked(rig), before);
  ok(c.setBootConfirmed(true));
  assert.equal(c.state.bootConfirmed, true);
  ok(c.removeFile("boot"));
  assert.equal(c.state.bootConfirmed, false);
  ok(await c.chooseFile("boot", fileOf("boot.bin", image)));
  assert.equal(c.state.bootConfirmed, false, "a new file needs a new confirmation");
  ok(c.setBootConfirmed(true));
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("boot", 0, 4000), hex(image));
  assert.equal((await unit.query("executed")).COMMIT, 1);
  assert.deepEqual([c.state.bootConfirmed, c.state.backup, c.state.link, c.state.afterCommit, c.state.files], [false, "stale", "none", false, {}]);
  assert.equal(c.state.written[0].area, "boot");
  assert.equal(c.state.ended, `Installed and read back: the bootloader. ${RESTARTED}`);
  assert.ok([...c.watch.warnings].every((w) => w.includes("bootloader")) && c.watch.warnings.size === 1);
  same(c.watch.commit, [false, true, false]);
  assert.equal(RL.nextStep(c.state).id, "done");
});

test("controller: a bootloader write that leaves the loader unfinished keeps the link and says so; silence after COMMIT keeps the warning", async () => {
  const {rig, c} = await provenPage(), image = bootBlob(5000, 43);
  await c.chooseFile("boot", fileOf("boot.bin", image)); c.setBootConfirmed(true);
  await unit.call({op: "model", set: {commit_fault: true}});
  const failed = await rig.run(c.install());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("unfinished") && failed.text.includes("do not restart"));
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.bootConfirmed, c.state.backup], ["connected", true, false, "proven"]);
  assert.ok(c.state.files.boot, "the file stays chosen for the second try");
  assert.equal(RL.nextStep(c.state).id, "confirmBoot");
  await unit.call({op: "model", set: {commit_fault: false}});
  c.setBootConfirmed(true);
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  const second = await provenPage();
  await second.c.chooseFile("boot", fileOf("boot.bin", image)); second.c.setBootConfirmed(true);
  await unit.call({op: "model", set: {hang_after_commit: true}});
  const silent = await second.rig.run(second.c.install());
  assert.equal(silent.ok, false);
  assert.ok(silent.text.includes("not known"));
  assert.deepEqual([second.c.state.link, second.c.state.afterCommit, second.c.state.backup], ["lost", true, "none"]);
  assert.ok(RL.leaveWarning(second.c.state).includes("unable to start"));
  assert.ok(second.c.state.error.now.includes("still be writing the bootloader"));
  assert.equal(RL.nextStep(second.c.state).id, "connect");
});

test("controller boot: the confirmation reply is lost, the loader writes and lives: HELLO without a proof, the checks, the restart; COMMIT once (tool: test_commit_reply_lost_loader_writes_and_lives)", async () => {
  const {rig, c, image} = await bootPage(5000, 21);
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  const t0 = rig.clock.t;
  const done = ok(await rig.run(c.install()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.equal(c.state.ended, `Installed and read back: the bootloader. ${RESTARTED}`);
  assert.equal(c.state.written[0].crc32, RL.crc32(image));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.PROOF, executed.HELLO, executed.RESET], [1, 1, 2, 1]);
  assert.ok(rig.clock.t - t0 >= 4.0, "the page waited for the write of the loader");
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.backup], ["none", false, "stale"]);
  same(c.watch.commit, [false, true, false]);
  assert.ok(done);
});

test("controller boot: the link is cut at the confirmation before the loader took it: no second confirmation in a new session, one way back (Connect), the warning stays (tool: test_commit_cut_before_the_loader_took_it)", async () => {
  const {rig, c, image} = await bootPage(5000, 22);
  const before = await bytesOf("boot", 0, 5000);
  await unit.fault("cut_at_request_of", {kind: "COMMIT"});
  const failed = await rig.run(c.install());
  assert.equal(failed.ok, false);
  plain(failed.text);
  for (const word of COMMIT_WORDS) assert.ok(failed.text.includes(word), `${word} in ${failed.text}`);
  let executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT || 0, executed.RESET || 0, executed.PROOF], [0, 0, 1], "no second COMMIT, no proof in the new session");
  assert.equal(await bytesOf("boot", 0, 5000), before);
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.backup], ["connected", true, "none"], "the new session has no proof");
  assert.ok(c.state.error.now.includes("Do not switch the unit off"));
  assert.ok(RL.leaveWarning(c.state).includes("unable to start"));
  await unit.fault("no_kind_faults");
  // reading the state again: the CRC-32 of the bootloader is compared with the file before anything else; the warning stays until it is equal
  const again = await rig.run(c.readState());
  assert.equal(again.ok, false);
  for (const word of COMMIT_WORDS) assert.ok(again.text.includes(word), `${word} in ${again.text}`);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["connected", true]);
  executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT || 0, executed.RESET || 0], [0, 0]);
  const step = RL.nextStep(c.state);
  assert.equal(step.id, "backup");
  assert.ok(step.text.includes("not the file's") && step.text.includes("write the bootloader again"), step.text);
  assert.ok(c.state.files.boot, "the file is still chosen");
  blockedWith(await c.install(), "Nothing is written before a backup");
  assert.ok(RL.leaveWarning(c.state));
  // the next step is the one named: a new backup, the confirmation, the bootloader again
  const dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(RL.nextStep(c.state).id, "confirmBoot");
  ok(c.removeFile("boot")); ok(await c.chooseFile("drive", fileOf("d.bin", blob(100, 27))));
  blockedWith(await c.install(), "not finished");                       // nothing else is written before the bootloader is whole
  assert.equal(RL.nextStep(c.state).id, "chooseBoot");
  ok(c.removeFile("drive")); ok(await c.chooseFile("boot", fileOf("boot.bin", image)));
  ok(c.setBootConfirmed(true));
  assert.equal(RL.nextStep(c.state).id, "install");
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.equal((await unit.query("executed")).COMMIT, 1);
  assert.deepEqual([c.state.afterCommit, c.state.link], [false, "none"]);
});

test("controller boot: the loader restarts in the write: unfinished is 0, only the CRC-32 of the bootloader tells; no restart, COMMIT once, no proof in the new session (tool: test_commit_loader_restarts_during_the_write)", async () => {
  const {rig, c, image} = await bootPage(5000, 23);
  await unit.call({op: "model", set: {restart_in_commit: true}});
  const failed = await rig.run(c.install());
  assert.equal(failed.ok, false);
  plain(failed.text);
  for (const word of [...COMMIT_WORDS, "half written"]) assert.ok(failed.text.includes(word), `${word} in ${failed.text}`);
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.RESET || 0, executed.PROOF], [1, 0, 1]);
  assert.deepEqual(await unit.query("unfinished"), []);
  assert.equal(c.state.unit.unfinished.length, 0, "the loader says nothing is unfinished");
  assert.deepEqual([c.state.link, c.state.afterCommit], ["connected", true]);
  assert.notEqual(await bytesOf("boot", 0, 5000), hex(image));
  assert.ok(c.state.error.now.includes("not the file's"));
  assert.equal(RL.nextStep(c.state).id, "backup");
  // reading the state does not forget it
  await rig.run(c.readState());
  assert.equal(c.state.afterCommit, true);
  assert.ok(RL.leaveWarning(c.state));
  // press Connect on a lost link: the same check, the same answer
  c.state.link = "lost"; await c.closePort();
  const again = await rig.run(c.connect());
  assert.equal(again.ok, false);
  assert.ok(again.text.includes("half written") && c.state.afterCommit && c.state.link === "connected");
});

test("controller boot: no answer on the way back, then Connect finds the bootloader written: the CRC-32 equals the file's, the unit is restarted, the warning ends there", async () => {
  const {rig, c, image} = await bootPage(5000, 26);
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  await unit.fault("reopen_fails", {value: true});
  const failed = await rig.run(c.install());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("not known") && failed.text.includes("Do not restart the unit or switch it off"), failed.text);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["lost", true]);
  assert.equal(RL.nextStep(c.state).id, "connect");
  await unit.fault("reopen_fails", {value: false});
  await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.COMMIT, executed.RESET], [1, 1]);
  assert.deepEqual([c.state.afterCommit, c.state.link, c.state.files], [false, "none", {}]);
  assert.equal(c.state.ended, `Installed and read back: the bootloader. ${RESTARTED}`);
  assert.equal(c.state.written[0].area, "boot");
  assert.equal(RL.nextStep(c.state).id, "done");
});

test("controller boot: a refused restart after the CRC-32 was confirmed says the bootloader IS written (tool: test_commit_then_reset_refused_is_written)", async () => {
  const {rig, c, image} = await bootPage(5000, 25);
  const ask = RL.Session.prototype.ask;
  RL.Session.prototype.ask = function (kind, ...rest) { return kind === "RESET" ? Promise.reject(new RL.Refused(2, RL.KINDS.RESET, 0)) : ask.call(this, kind, ...rest); };
  try { ok(await rig.run(c.install())); } finally { RL.Session.prototype.ask = ask; }
  assert.ok(c.state.ended.includes("is confirmed") && c.state.ended.includes("switch it off and on") && !c.state.ended.includes("not known"));
  assert.equal(await bytesOf("boot", 0, 5000), hex(image));
  assert.deepEqual([c.state.afterCommit, c.state.link], [false, "none"]);
});

test("controller write: every WRITE piece may erase for the time of one erase unit, no lost link, no second connect (tool: test_every_write_piece_may_erase_for_a_set_time)", async () => {
  const {rig, c} = await provenPage(), image = fpgaBlob(70000, 24);
  await unit.call({op: "model", set: {first_erase_s: 20.0}});
  assert.ok(RL.replyDeadlineS(0, 65536) > 20.0 && 20.0 > RL.replyDeadlineS());
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", image)));
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("fpga_a", 0, 70000), hex(image));
  const executed = await unit.query("executed");
  assert.deepEqual([executed.HELLO, executed.PROOF], [1, 1]);
  assert.equal(c.state.ended, `Installed and read back: FPGA slot A. ${RESTARTED}`);
});

test("controller: slot B only with its switch, and one slot-B file blocks the whole write", async () => {
  const {rig, c} = await provenPage(), slotB = fpgaBlob(20000, 44), app = appBlob(3000, 45);
  await c.chooseFile("fpga_b", fileOf("b.bin", slotB)); await c.chooseFile("app", fileOf("app.bin", app));
  const before = await asked(rig);
  blockedWith(await c.install(), "frozen fallback", "switch");
  assert.deepEqual(await asked(rig), before);
  ok(c.setUnfreeze(true));
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("fpga_b", 0, 20000), hex(slotB));
  assert.equal(await bytesOf("app", 0, 3000), hex(app));
  assert.deepEqual(c.state.written.map((w) => w.area), ["app", "fpga_b"]);
});

// The scope restarted behind an install and the user started the loader on it again: connected, with `dir` as the backup.
async function loaderOnAgain(rig, c, dir = new MemDir()) {
  assert.equal(c.state.link, "none");
  await unit.call({op: "restart"});
  rig.serial.replug();
  ok(await rig.run(c.connect()));
  ok(await rig.run(c.backupFolder(dir)));
}

test("controller: a double click sends once, a blocked action sends nothing", async () => {
  const {rig, c} = await provenPage(), image = fpgaBlob(150000, 46);
  await c.chooseFile("fpga_a", fileOf("a.bin", image));
  const first = c.install();
  assert.equal(c.state.busy, "install", "busy is set before the first await");
  const second = c.install(), third = c.backupFolder(new MemDir()), fourth = c.chooseFile("app", fileOf("app.bin", blob(10)));
  for (const click of [await second, await third, await fourth]) blockedWith(click, "still running");
  assert.equal(c.state.error, null);
  ok(await rig.run(first));
  assert.equal(c.state.busy, null);
  assert.equal((await unit.query("executed")).PROOF, 1);
  same(await unit.query("programmed"), [["fpga_a", 65536], ["fpga_a", 131072], ["fpga_a", 0]]);
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  assert.ok(c.watch.warnings.size === 1 && [...c.watch.warnings][0].includes("unfinished"));
  await loaderOnAgain(rig, c);
  const idle = await asked(rig);
  blockedWith(await c.install(), "Choose the files to install first");
  const cold = controllerOn(rig), sentBefore = rig.written.length;
  for (const call of [() => cold.readState(), () => cold.backupFolder(new MemDir()), () => cold.backupDownload(), () => cold.install()]) {
    blockedWith(await call(), "not connected");
  }
  assert.equal(rig.written.length, sentBefore);
  assert.deepEqual(await asked(rig), idle);
});

test("controller: after the restart a new backup is asked for; the old one is no proof behind an app write, behind a drive write it is", async () => {
  const {rig, c, dir: first} = await provenPage();
  const connectAgain = async () => { await unit.call({op: "restart"}); rig.serial.replug(); ok(await rig.run(c.connect())); };
  ok(await c.chooseFile("drive", fileOf("d.bin", blob(5000, 47))));
  ok(await rig.run(c.install()));
  assert.deepEqual([c.state.backup, c.state.link], ["stale", "none"]);
  await connectAgain();
  assert.equal(RL.nextStep(c.state).id, "backup");
  ok(await rig.run(c.loadFolder(first)));
  assert.equal(c.state.backup, "proven");
  await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(70000, 48))); await c.chooseFile("app", fileOf("app.bin", appBlob(3000, 49)));
  ok(await rig.run(c.install()));
  assert.deepEqual([c.state.backup, c.state.link], ["stale", "none"]);
  assert.deepEqual(c.state.written.map((w) => w.area), ["app", "fpga_a"]);
  assert.deepEqual(c.state.files, {});
  assert.equal(c.state.ended, `Installed and read back: the app, FPGA slot A. ${RESTARTED}`);
  await connectAgain();
  assert.equal((await rig.run(c.loadFolder(first))).ok, false);
  await c.chooseFile("drive", fileOf("d.bin", blob(100, 50)));
  blockedWith(await c.install(), "no longer shows the unit");
  assert.equal(RL.nextStep(c.state).id, "backup");
  const dir = new MemDir();
  ok(await rig.run(c.backupFolder(dir)));
  assert.equal(c.state.backup, "proven");
  ok(await rig.run(c.install()));
});

test("controller: a lost link takes the backup proof away; the same step goes on after a new proof", async () => {
  const {rig, c, dir} = await provenPage(), image = fpgaBlob(150000, 51);
  await c.chooseFile("fpga_a", fileOf("a.bin", image));
  await unit.fault("cut_in_write", {offset: 70 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  const failed = await rig.run(c.install());
  assert.equal(failed.ok, false);
  assert.ok(failed.text.includes("link to the loader was lost") && failed.text.includes("same step again"));
  assert.deepEqual([c.state.link, c.state.backup, c.state.busy, c.state.unit], ["lost", "none", null, null]);
  assert.ok(c.state.files.fpga_a, "the file stays chosen");
  assert.ok(c.state.error.now.includes("link to the scope is lost") && c.state.error.todo.includes("link to the scope is lost"));
  const before = await asked(rig);
  blockedWith(await c.install(), "link to the scope is lost");
  assert.deepEqual(await asked(rig), before);
  await unit.fault("no_hook"); await unit.fault("reopen_fails", {value: false});
  ok(await rig.run(c.connect()));
  same(c.state.unit.unfinished, ["fpga_a"]);
  assert.equal(c.state.backup, "none");
  blockedWith(await c.install(), "Nothing is written before a backup");
  ok(await rig.run(c.loadFolder(dir)));
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("fpga_a", 0, image.length), hex(image));
  same(await unit.query("unfinished"), []);
  await loaderOnAgain(rig, c);
  assert.equal(RL.unfinishedText(c.state), "nothing");
});

// Every file of an install, chosen in another order than it is written; the images by area.
async function chooseAll(c) {
  const images = {app: appBlob(3000, 55), drive: blob(5000, 56), fpga_a: fpgaBlob(70000, 57), fpga_b: fpgaBlob(20000, 58), boot: bootBlob(4000, 59)};
  for (const area of ["app", "drive", "fpga_b", "fpga_a", "boot"]) ok(await c.chooseFile(area, fileOf(`${area}.bin`, images[area])));
  ok(c.setUnfreeze(true)); ok(c.setBootConfirmed(true));
  return images;
}

// The areas in the order they are written, the frames that write and the bytes in the flash of an install of every file. `sign` = the page that
// the loader programs with its sign before the bootloader (ramloader/README.md).
async function installsAllInOrder(rig, c, images, sign = []) {
  const all = ["boot", "app", "fpga_b", "fpga_a", "drive"], text = "the bootloader, the app, FPGA slot B, FPGA slot A, the drive";
  same(RL.INSTALL_ORDER, all);
  assert.deepEqual(c.buildPlan().map((p) => p.area), all);
  ok(await rig.run(c.install()));
  const programmed = await unit.query("programmed"), boot = programmed.findIndex(([area]) => area === "boot");
  same(programmed.slice(0, boot), sign);
  assert.deepEqual([...new Set(programmed.slice(boot).map(([area]) => area))], all);
  assert.deepEqual(c.state.written.map((w) => w.area), all);
  const executed = await unit.query("executed"), sent = kindsSent(rig);
  assert.deepEqual([executed.PROOF, executed.COMMIT, executed.RESET], [1, 1, 1]);
  assert.ok(sent.lastIndexOf("BOOT") < sent.indexOf("COMMIT") && sent.indexOf("COMMIT") < sent.indexOf("WRITE"), "the bootloader is whole before the next area");
  same([sent.indexOf("RESET"), sent.at(-1)], [sent.length - 1, "RESET"]);
  assert.deepEqual(c.state.files, {});
  for (const area of all) assert.equal(await bytesOf(area, 0, images[area].length), hex(images[area]), area);
  assert.equal(c.state.ended, `Installed and read back: ${text}. ${RESTARTED}`);
}

test("install: the order is the session's whatever the order of choosing, the bootloader first and the restart last", async () => {
  const {rig, c} = await provenPage();
  await installsAllInOrder(rig, c, await chooseAll(c));
});

// ---- Install: the first install on the original flash, the way on after a cut behind the bootloader

async function firstInstallPage(change) {
  const rig = await originalUnit(change), c = controllerOn(rig), app = appBlob(30000, 91), boot = bootBlob(9000, 92);
  ok(await rig.run(c.connect()));
  return {rig, c, app, boot};
}

test("install: the first install on the original flash writes the bootloader and the update file in one go and restarts the scope", async () => {
  const {rig, c, boot} = await firstInstallPage(), upp = UPP_GOOD();
  assert.equal(c.state.message, "This scope has the original firmware. The first install writes the bootloader and the firmware together.");
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  blockedWith(await c.install(), "missing now: the bootloader");
  ok(await c.chooseFile("boot", fileOf("boot.bin", boot)));
  blockedWith(await c.install(), "risk of writing the bootloader");
  ok(c.setBootConfirmed(true));
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).text, `Installed and read back: the bootloader, the app, FPGA slot A. ${RESTARTED}`);
  assert.equal(await bytesOf("boot", 0, boot.length), hex(boot));
  for (const area of ["app", "fpga_a"]) {
    const {data} = RL.sourceBytes("REOWON.UPP", upp, area);
    assert.equal(await bytesOf(area, 0, data.length), hex(data), area);
  }
  assert.equal(kindsSent(rig).at(-1), "RESET");
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.files, c.state.upp], ["none", null, {}, null]);
});

test("install: the first install with every file writes in the same order on the original flash, the restart last", async () => {
  const {rig, c} = await firstInstallPage();
  ok(await rig.run(c.backupFolder(new MemDir())));
  await installsAllInOrder(rig, c, await chooseAll(c), [["app", 0x0800C000 - c.session.hello.row("app").start]]);
});

test("install: the update file alone on a scope with our firmware ends with the restart", async () => {
  const {rig, c} = await provenPage(), upp = UPP_GOOD();
  assert.equal(c.state.unit.layout, "ours");
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.equal(RL.nextStep(c.state).id, "install");
  ok(await rig.run(c.install()));
  same(RL.nextStep(c.state), {id: "done", text: `Installed and read back: the app, FPGA slot A. ${RESTARTED}`});
  for (const area of ["app", "fpga_a"]) {
    const {data} = RL.sourceBytes("REOWON.UPP", upp, area);
    assert.equal(await bytesOf(area, 0, data.length), hex(data), area);
  }
  assert.ok(!kindsSent(rig).some((kind) => ["BOOT", "COMMIT"].includes(kind)));
  assert.deepEqual([kindsSent(rig).at(-1), kindsSent(rig).filter((kind) => kind === "RESET").length], ["RESET", 1]);
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.files, c.state.upp], ["none", null, {}, null]);
});

test("install: a flash that the loader does not know gets a backup and no install", async () => {
  const {rig, c, app} = await firstInstallPage((internal) => { internal[0x4000] ^= 1; });
  same(RL.nextStep(c.state), {id: "unknown", text: RL.UNKNOWN_FLASH});
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app));
  assert.equal((await c.install()).text, RL.UNKNOWN_FLASH);
});

test("install: a cut behind the bootloader keeps the warning, a new backup and Install write the rest and restart the scope", async () => {
  const {rig, c, app, boot} = await firstInstallPage();
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  await unit.fault("cut_in_write", {offset: 2 * PIECE});
  await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(c.install())).ok, false);
  assert.ok(!kindsSent(rig).includes("RESET"));
  assert.deepEqual([c.state.link, c.state.unwritten, Object.keys(c.state.files)], ["lost", "app", ["app"]]);
  assert.equal(RL.leaveWarning(c.state), NO_FIRMWARE);
  await unit.fault("no_hook"); await unit.fault("reopen_fails", {value: false});
  ok(await rig.run(c.connect()));
  assert.equal(RL.nextStep(c.state).text, REST_LEFT);
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).text, `Installed and read back: the app. ${RESTARTED}`);
  assert.equal(await bytesOf("app", 0, app.length), hex(app));
  assert.equal(RL.leaveWarning(c.state), null);
  assert.equal(kindsSent(rig).at(-1), "RESET");
});

test("install: the link is lost at the confirmation: Connect finds the bootloader written and restarts nothing while the app is missing", async () => {
  const {rig, c, app, boot} = await firstInstallPage();
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  await unit.fault("reply_lost_of", {kind: "COMMIT"});
  await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(c.install())).ok, false);
  assert.deepEqual([c.state.link, c.state.afterCommit], ["lost", true]);
  await unit.fault("reopen_fails", {value: false}); await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.unwritten], ["connected", false, "app"]);
  assert.ok(!kindsSent(rig).includes("RESET"));
  assert.equal(RL.nextStep(c.state).text, REST_LEFT);
});

test("sentences: other bytes in the page of the start code, and no port chosen", async () => {
  const {rig, c, app, boot} = await firstInstallPage((internal) => { internal[0xC010] = 0x55; });
  ok(await rig.run(c.backupFolder(new MemDir())));
  await c.chooseFile("app", fileOf("app.bin", app)); await c.chooseFile("boot", fileOf("boot.bin", boot));
  ok(c.setBootConfirmed(true));
  const programmed = await unit.query("programmed");
  assert.equal((await rig.run(c.install())).text, "The page of the flash at 0x0800c000 holds data the installer does not know, and the first install " +
    "needs that page: nothing was written, the scope keeps its original firmware.");
  same(await unit.query("programmed"), programmed);
  assert.deepEqual([c.state.link, c.state.afterCommit, c.state.unwritten], ["connected", false, null]);
  assert.ok(!RL.NOT_RUNNING.includes("not running") && plain(RL.NOT_RUNNING).startsWith("No port was chosen"));
  assert.ok(RL.refusalSentence(14, RL.KINDS.COMMIT, 0).includes("not ready"));
});

// ---- Install with the bootloader that the scope has already

const BOOT_THERE = "The bootloader of this file was in the scope already and was not written again.";
const NOTHING_TO_WRITE = "Nothing was written, because the bootloader of this file is in the scope already.";

// A first install of `files` {area: bytes} whose link is cut at the first WRITE at or behind offset `cutAt`, after its bootloader; then a page opened anew, connected
// and with a new backup. `since()` = the requests that this page sent, by kind (the counts of the unit begin anew at its restart).
async function pageAfterCut(files, cutAt) {
  const {rig, c: first} = await firstInstallPage();
  ok(await rig.run(first.backupFolder(new MemDir())));
  await chooseThese(first, files);
  await unit.fault("cut_in_write", {offset: cutAt});
  await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(first.install())).ok, false);
  assert.deepEqual([first.state.link, first.state.afterCommit], ["lost", false]);
  await unit.fault("no_hook"); await unit.fault("reopen_fails", {value: false});
  const sent = rig.written.length, c = controllerOn(rig);
  ok(await rig.run(c.connect()));
  ok(await rig.run(c.backupFolder(new MemDir())));
  const since = () => {
    const kinds = kindsSent(rig).slice(sent);
    return Object.fromEntries(["BOOT", "COMMIT", "WRITE", "RESET"].map((kind) => [kind, kinds.filter((k) => k === kind).length]));
  };
  return {rig, c, since};
}

async function chooseThese(c, files) {
  for (const [area, bytes] of Object.entries(files)) ok(await c.chooseFile(area, fileOf(`${area}.bin`, bytes)));
  if (files.boot) ok(c.setBootConfirmed(true));
}

test("install: the same files after a cut behind the bootloader write all but the bootloader and end as a whole install", async () => {
  const files = {boot: bootBlob(9000, 92), app: appBlob(30000, 91), fpga_a: fpgaBlob(20000, 93)};
  const {rig, c, since} = await pageAfterCut(files, 2 * PIECE);
  await chooseThese(c, files);
  ok(await rig.run(c.install()));
  same(RL.nextStep(c.state), {id: "done", text: `Installed and read back: the app, FPGA slot A. ${BOOT_THERE} ${RESTARTED}`});
  for (const [area, bytes] of Object.entries(files)) assert.equal(await bytesOf(area, 0, bytes.length), hex(bytes), area);
  const {BOOT, COMMIT, WRITE, RESET} = since();
  assert.deepEqual([BOOT, COMMIT, WRITE > 0, RESET], [0, 0, true, 1]);
  assert.deepEqual(c.state.written.map((w) => w.area), ["app", "fpga_a"]);
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.afterCommit, c.state.backup, c.state.files, c.state.bootConfirmed],
    ["none", null, false, "stale", {}, false]);
});

test("install: the bootloader of the scope with FPGA slot A alone ends without a proven backup, the loader is gone", async () => {
  const boot = bootBlob(9000, 92), app = appBlob(30000, 91), fpga = fpgaBlob(20000, 93);
  const {rig, c, since} = await pageAfterCut({boot, app}, 2 * PIECE);
  await chooseThese(c, {app});
  ok(await rig.run(c.install()));
  await loaderOnAgain(rig, c);
  await chooseThese(c, {boot, fpga_a: fpga});
  ok(await rig.run(c.install()));
  assert.equal(c.state.ended, `Installed and read back: FPGA slot A. ${BOOT_THERE} ${RESTARTED}`);
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.backup, since().BOOT], ["none", null, "stale", 0]);
});

test("install: the bootloader of the scope as the only file, firmware whole: nothing is written or restarted, the link stays", async () => {
  const boot = bootBlob(9000, 92), app = appBlob(30000, 91), fpga = fpgaBlob(20000, 93);
  const {rig, c, since} = await pageAfterCut({boot, app}, 2 * PIECE);
  await chooseThese(c, {app, fpga_a: fpga});
  ok(await rig.run(c.install()));
  await loaderOnAgain(rig, c);
  await chooseThese(c, {boot});
  const before = since(), programmed = await unit.query("programmed");
  ok(await rig.run(c.install()));
  same(RL.nextStep(c.state), {id: "done", text: NOTHING_TO_WRITE});
  assert.deepEqual(since(), before);
  same(await unit.query("programmed"), programmed);
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.afterCommit, c.state.backup, c.state.files, c.state.written, c.state.error],
    ["connected", null, false, "proven", {}, [], null]);
  assert.ok(c.state.unit && RL.leaveWarning(c.state) === null);
});

test("install: the bootloader of the scope as the only file, firmware not whole: the missing file is named, the link stays", async () => {
  const boot = bootBlob(9000, 92), app = appBlob(30000, 91), fpga = fpgaBlob(40 * PIECE, 93);
  for (const [files, cutAt, area, unwritten, starts] of [[{boot, app}, 2 * PIECE, "the app", "app",
      "our bootloader, which finds no app and waits in rescue mode"],
    [{boot, app, fpga_a: fpga}, Math.ceil(app.length / PIECE + 1) * PIECE, "FPGA slot A", "rest",
      "our firmware, without an image in FPGA slot A"]]) {
    const {rig, c, since} = await pageAfterCut(files, cutAt);
    await chooseThese(c, {boot});
    const failed = await rig.run(c.install());
    assert.equal(failed.ok, false);
    assert.equal(c.state.error.text, `This bootloader is in the unit already, so nothing was written, but ${area} is not whole: the scope may be ` +
      `switched off (it then starts ${starts}). Write REOWON.UPP.`);
    const step = RL.nextStep(c.state);
    assert.equal(step.id, "chooseFiles");
    assert.ok(step.text.includes("choose the update file REOWON.UPP"), step.text);
    assert.equal(c.state.error.todo, step.text);
    assert.ok(RL.unfinishedText(c.state).includes(area), RL.unfinishedText(c.state));
    assert.deepEqual(since(), {BOOT: 0, COMMIT: 0, WRITE: 0, RESET: 0});
    assert.deepEqual([c.state.link, c.state.unwritten, c.state.afterCommit, c.state.backup, c.state.files, c.state.ended],
      ["connected", unwritten, false, "proven", {}, null]);
    ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", UPP_GOOD())));
    assert.equal(RL.nextStep(c.state).id, "install");
    ok(await rig.run(c.install()));
    assert.deepEqual([c.state.unwritten, c.state.link, c.state.ended], [null, "none", `Installed and read back: the app, FPGA slot A. ${RESTARTED}`]);
  }
});

test("install: FPGA slot A alone on a scope without an app: written, not restarted, the update file is asked for and then installed", async () => {
  const {rig, c, since} = await pageAfterCut({boot: bootBlob(9000, 92), app: appBlob(30000, 91)}, 2 * PIECE);
  await chooseThese(c, {fpga_a: fpgaBlob(20000, 93)});
  ok(await rig.run(c.install()));
  const ended = "Installed and read back: FPGA slot A. The scope did not restart, because the app is not whole: the scope may be switched off (it then " +
    "starts our bootloader, which finds no app and waits in rescue mode). Next, choose the update file REOWON.UPP, take a new backup into another " +
    "folder and press Install.";
  same(RL.nextStep(c.state), {id: "chooseFiles", text: ended});
  assert.deepEqual([c.state.link, c.state.unwritten, c.state.error, RL.leaveWarning(c.state)], ["connected", "app", null, NO_FIRMWARE]);
  assert.equal(since().RESET, 0);
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", UPP_GOOD())));
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).text, `Installed and read back: the app, FPGA slot A. ${RESTARTED}`);
  assert.equal(since().RESET, 1);
});

// ---- the battery value beside an error

const TOO_LOW = "The battery is too low to write flash: charge the unit and start again.";
const setBattery = (mv) => unit.call({op: "unit", set: {battery_mv: mv}});
const statusRequests = (rig) => kindsSent(rig).filter((kind) => kind === "STATUS").length;

// A page with a proven backup whose install is about to be refused: the battery fell after Connect.
async function pageWithLowBattery() {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(70000, 94))));
  assert.equal(c.state.unit.batteryMv, 4000);
  await setBattery(3000);
  return {rig, c};
}

test("battery: it falls after Connect, the install is refused: the page holds the new value beside the sentence", async () => {
  const {rig, c} = await pageWithLowBattery();
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  assert.deepEqual([c.state.unit.batteryMv, c.state.error.text, c.state.link, c.state.backup, c.state.busy], [3000, TOO_LOW, "connected", "proven", null]);
  same(await unit.query("programmed"), []);
  await setBattery(3600);
  ok(await rig.run(c.readState()));
  assert.equal(c.state.unit.batteryMv, 3600);
  ok(await rig.run(c.install()));
});

test("battery: a loader without a usable reading does not say that the battery is too low", async () => {
  const {rig, c} = await pageWithLowBattery();
  for (const reading of ["none", 0]) {
    await setBattery(reading);
    assert.equal((await rig.run(c.install())).text, "The loader got no usable reading of the battery and refused to write flash: try again. If it refuses " +
      "again, and only when no message says to leave the scope on, switch it off, check that the battery is in place, and start the loader again.", `reading ${reading}`);
  }
  same(await unit.query("programmed"), []);
  await setBattery(1);
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
});

test("battery: it falls in the middle of an install: the next file is refused and the page holds the new value", async () => {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(150000, 95)))); ok(await c.chooseFile("drive", fileOf("d.bin", blob(5000, 96))));
  await unit.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: 3000});
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  assert.deepEqual(c.state.written.map((w) => w.area), ["fpga_a"]);
  assert.deepEqual([c.state.unit.batteryMv, c.state.error.text, c.state.link], [3000, TOO_LOW, "connected"]);
});

test("battery: any failed action on an open link reads it again; an action that the gates block sends nothing", async () => {
  const {rig, c} = await connectedPage();
  await setBattery(3100);
  assert.equal((await rig.run(c.loadFolder(new MemDir()))).ok, false);
  assert.ok(c.state.error.text.includes("No finished backup"), c.state.error.text);
  assert.equal(c.state.unit.batteryMv, 3100);
  const sent = rig.written.length;
  blockedWith(await c.install(), "Nothing is written before a backup");
  assert.equal(rig.written.length, sent);
});

test("battery: a STATUS that the loader refuses keeps the first sentence and the link, no value is left", async () => {
  const {rig, c} = await pageWithLowBattery();
  c.session.status = () => c.session.ask("STATUS", Uint8Array.of(1));           // a payload that STATUS does not have
  const before = statusRequests(rig);
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  assert.ok(statusRequests(rig) > before);
  assert.deepEqual([c.state.unit.batteryMv, c.state.error.text, c.state.link, c.state.backup, c.state.busy], [null, TOO_LOW, "connected", "proven", null]);
});

test("battery: a STATUS without an answer keeps the first sentence; the link is lost, Connect goes on", async () => {
  const {rig, c} = await pageWithLowBattery();
  await unit.fault("reply_lost_of", {kind: "STATUS"});
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  assert.deepEqual([c.state.unit, c.state.error.text, c.state.link, c.state.backup, c.state.busy], [null, TOO_LOW, "lost", "none", null]);
  assert.equal(c.state.error.todo, RL.nextStep(c.state).text);
  await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.equal(c.state.unit.batteryMv, 3000);
});

test("battery: a lost link sends nothing more", async () => {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(150000, 97))));
  const before = statusRequests(rig);
  await unit.fault("cut_in_write", {offset: 70 * PIECE}); await unit.fault("reopen_fails", {value: true});
  assert.equal((await rig.run(c.install())).ok, false);
  assert.deepEqual([c.state.link, c.state.unit, statusRequests(rig)], ["lost", null, before]);
});

test("battery: a bootloader that is in the scope already does not bring back the value of Connect", async () => {
  const boot = bootBlob(9000, 92), app = appBlob(30000, 91), fpga = fpgaBlob(20000, 93);
  const {rig, c} = await pageAfterCut({boot, app}, 2 * PIECE);
  await chooseThese(c, {app, fpga_a: fpga});
  ok(await rig.run(c.install()));
  await loaderOnAgain(rig, c);
  await setBattery(3000);
  await chooseThese(c, {drive: blob(5000, 98)});
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  ok(c.removeFile("drive"));
  await chooseThese(c, {boot});
  ok(await rig.run(c.install()));
  assert.deepEqual([c.state.ended, c.state.unit.batteryMv], [NOTHING_TO_WRITE, 3000]);
});

// ---- the row "Unfinished" after an action

const SLOT_A = "FPGA slot A";

// A page whose install of FPGA slot A was refused in the middle of its WRITE: a piece arrived damaged.
async function pageWithHalfSlotA() {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(150000, 99))));
  assert.equal(RL.unfinishedText(c.state), "nothing");
  await unit.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  assert.ok((await rig.run(c.install())).text.includes("CRC-32"));
  same(await unit.query("unfinished"), ["fpga_a"]);
  return {rig, c};
}

test("unfinished: a write refused in the middle names its area at once; Read state keeps it, the install that goes well ends it", async () => {
  const {rig, c} = await pageWithHalfSlotA();
  assert.deepEqual([RL.unfinishedText(c.state), c.state.link, c.state.backup], [SLOT_A, "connected", "proven"]);
  ok(await rig.run(c.readState()));
  assert.equal(RL.unfinishedText(c.state), SLOT_A);
  ok(await rig.run(c.install()));
  same(await unit.query("unfinished"), []);
  assert.deepEqual([c.state.link, c.state.ended], ["none", `Installed and read back: ${SLOT_A}. ${RESTARTED}`]);
  await loaderOnAgain(rig, c);
  assert.equal(RL.unfinishedText(c.state), "nothing");
});

test("unfinished: Read state shows what the loader says now", async () => {
  const {rig, c} = await pageWithHalfSlotA();
  c.showStatus({...c.state.status, unfinished: 0});                             // the page is behind the unit
  assert.equal(RL.unfinishedText(c.state), "nothing");
  ok(await rig.run(c.readState()));
  assert.equal(RL.unfinishedText(c.state), SLOT_A);
});

test("unfinished: a STATUS that the loader refuses leaves no claim, after a refused write and after an install that went well", async () => {
  const {rig, c} = await provenPage(), status = c.session.status;
  const refuse = () => { c.session.status = () => c.session.ask("STATUS", Uint8Array.of(1)); };      // a payload that STATUS does not have
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(150000, 99))));
  await unit.fault("stream_glitch", {command: "WRITE", offset: 70 * PIECE, mask: 1});
  refuse();
  assert.ok((await rig.run(c.install())).text.includes("CRC-32"));
  assert.deepEqual([RL.unfinishedText(c.state), c.state.link], ["not read", "connected"]);
  c.session.status = status;
  ok(await rig.run(c.readState()));
  assert.equal(RL.unfinishedText(c.state), SLOT_A);
  refuse();
  ok(await rig.run(c.install()));
  assert.deepEqual([RL.unfinishedText(c.state), c.state.link, c.state.error], ["not read", "connected", null]);
});

test("unfinished: a STATUS without an answer behind the last file: written but not restarted, switch off and on, the link is lost", async () => {
  const {rig, c} = await provenPage();
  ok(await c.chooseFile("fpga_a", fileOf("a.bin", fpgaBlob(70000, 99))));
  await unit.fault("reply_lost_of", {kind: "STATUS"});
  ok(await rig.run(c.install()));
  const ended = "Every file is written, but the scope did not restart: the link to the loader was lost. Switch the scope off and on again.";
  assert.deepEqual([c.state.ended, c.state.link, c.state.unit, c.state.backup, c.state.error, c.state.busy], [ended, "lost", null, "none", null, null]);
  same(RL.nextStep(c.state), {id: "done", text: ended});
  await unit.fault("no_kind_faults");
  ok(await rig.run(c.connect()));
  assert.equal(RL.unfinishedText(c.state), "nothing");
});

// ---- the next step after a refusal for the battery

const CHARGE = "The loader refused to write because the battery was too low: leave the scope connected until it is charged.";
const BOOT_OWED = "The bootloader on the unit is not the file's, it may be half written: do not switch the unit off.";
const nextText = (c) => RL.nextStep(c.state).text;

test("battery low: the next step is to charge the connected scope, then Install; the sentence goes when Install is pressed again", async () => {
  const {rig, c} = await pageWithLowBattery();
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  same(RL.nextStep(c.state), {id: "install", text: `${CHARGE} Then press Install again.`});
  assert.equal(c.state.error.todo, nextText(c));
  assert.equal(RL.blockedBy(c.state, "install"), null);
  ok(await rig.run(c.readState()));
  assert.ok(nextText(c).startsWith(CHARGE), "another action does not end it");
  await setBattery(4000);
  await unit.fault("stream_glitch", {command: "CHECK", offset: 0, mask: 1});
  const again = c.install();
  assert.equal(c.state.batteryLow, false, "gone at the press, not at the end");
  assert.ok((await rig.run(again)).text.includes("CRC-32"));
  assert.equal(nextText(c), "Press Install: the files are written and read back.", "another refusal says nothing about the battery");
  ok(await rig.run(c.install()));
  assert.equal(RL.nextStep(c.state).id, "done");
});

test("battery low: a bootloader that is owed keeps its warning in front", async () => {
  const {rig, c, image} = await bootPage(5000, 44);
  await unit.call({op: "model", set: {commit_fault: true}});
  assert.equal((await rig.run(c.install())).ok, false);
  await unit.call({op: "model", set: {commit_fault: false}});
  await setBattery(3000);
  ok(c.setBootConfirmed(true));
  assert.equal((await rig.run(c.install())).text, TOO_LOW);
  assert.deepEqual([c.state.afterCommit, c.state.link], [true, "connected"]);
  assert.equal(nextText(c), `${BOOT_OWED} ${CHARGE} Confirm the risk of writing the bootloader, then press Install again.`);
  await setBattery(4000);
  ok(c.setBootConfirmed(true));
  ok(await rig.run(c.install()));
  assert.equal(await bytesOf("boot", 0, image.length), hex(image));
});

test("battery low: the refusal behind a written bootloader counts too", async () => {
  const {rig, c} = await provenPage();
  await chooseThese(c, {boot: bootBlob(9000, 92), app: appBlob(150000, 91), drive: blob(5000, 98)});
  await unit.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: 3000});
  assert.equal((await rig.run(c.install())).text, "The bootloader is written and confirmed, but the next step failed: the battery is too low to " +
    "write flash. Not every file is written yet: the scope may be switched off. Charge the unit, then take a new backup into another folder and " +
    "write the files that are left.");
  assert.deepEqual([c.state.written.map((w) => w.area), c.state.unwritten, c.state.afterCommit], [["boot", "app"], "rest", false]);
  assert.equal(nextText(c), `${CHARGE} Take a new backup into another folder, then press Install again.`);
});

test("battery without a reading behind a written bootloader: one instruction, the new backup; nothing says to charge, to try again or to start the loader", async () => {
  const {rig, c} = await provenPage();
  await chooseThese(c, {boot: bootBlob(9000, 92), app: appBlob(150000, 91), drive: blob(5000, 98)});
  await unit.fault("battery_drop_in_write", {offset: 70 * PIECE, mv: "none"});
  const {text} = await rig.run(c.install());
  assert.equal(text, "The bootloader is written and confirmed, but the next step failed: the loader got no usable reading of the battery. Not every " +
    "file is written yet: the scope may be switched off. Take a new backup into another folder and write the files that are left.");
  same(c.state.error, {text, now: c.state.error.now, todo: REST_LEFT});
  assert.deepEqual([nextText(c), c.state.batteryLow, c.state.unwritten, c.state.backup, c.state.link], [REST_LEFT, false, "rest", "stale", "connected"]);
  await unit.fault("no_hook"); await setBattery(4000);
  ok(await rig.run(c.backupFolder(new MemDir())));
  ok(await rig.run(c.install()));
  assert.equal(nextText(c), `Installed and read back: the drive. ${RESTARTED}`);
});
