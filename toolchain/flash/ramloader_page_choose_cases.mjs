// Cases of the page tests: the user chooses files: the update file, single files, what is refused and why.
// Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {unhex, blob} from "./ramloader_page_rig.mjs";
import {plain, test, same, UPP_GOOD, fileOf, unreadable, controllerOn, ok, blockedWith, connectedPage, provenPage, asked, unit, MemDir,
  newUnit, ORACLE} from "./ramloader_page_harness.mjs";

test("controller: an update file brings its app and its image, a file of its own for the same area is refused (both given), either order", async () => {
  const {rig, c} = await connectedPage(), upp = UPP_GOOD(), own = fileOf("own.bin", blob(500, 52));
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.deepEqual(c.state.upp, {name: "REOWON.UPP", areas: ["app", "fpga_a"]});
  assert.deepEqual(Object.keys(c.state.files), ["app", "fpga_a"]);
  const refused = await rig.run(c.chooseFile("app", own));
  assert.equal(refused.ok, false);
  for (const word of ["REOWON.UPP", "own.bin", "both given for the app"]) assert.ok(refused.text.includes(word), refused.text);
  plain(refused.text);
  assert.ok(c.state.error.text === refused.text);
  assert.equal((await rig.run(c.chooseFile("fpga_a", own))).ok, false);
  ok(await c.chooseFile("drive", own));
  ok(c.removeFile("app"));
  assert.deepEqual([c.state.upp, c.state.files.drive.name], [null, "own.bin"]);
  assert.deepEqual(Object.keys(c.state.files), ["drive"]);
  ok(await c.chooseFile("app", own));
  const second = await rig.run(c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.equal(second.ok, false);
  assert.ok(second.text.includes("both given for the app"));
  assert.equal(c.state.files.app.name, "own.bin");
  ok(c.removeFile("app"));
  const empty = await rig.run(c.chooseUpdateFile(fileOf("empty.upp", unhex(ORACLE.upp_cases.find((x) => x.name === "empty fpga").hex))));
  assert.ok(empty.text.includes("empty.upp is no good update file (one of its images is empty)") && plain(empty.text), empty.text);
  assert.equal(c.state.upp, null);
});

test("controller: an unreadable file, a file that is no update file, a damaged update file and a read-only area are refused with one sentence and nothing chosen", async () => {
  const {rig, c} = await connectedPage();
  let r = await rig.run(c.chooseFile("app", unreadable("gone.bin")));
  assert.equal(r.ok, false);
  assert.ok(r.text.includes("gone.bin cannot be read") && r.text.includes("could not be read"), r.text);
  plain(r.text);
  assert.equal(c.state.busy, null);
  r = await rig.run(c.chooseUpdateFile(unreadable("gone.upp")));
  assert.ok(r.text.includes("gone.upp cannot be read"));
  r = await rig.run(c.chooseUpdateFile(fileOf("plain.bin", blob(100, 53))));
  assert.ok(r.text.includes("plain.bin is no update file"), r.text);
  const damaged = Uint8Array.from(UPP_GOOD()); damaged[damaged.length - 1] ^= 1;
  r = await rig.run(c.chooseUpdateFile(fileOf("bad.upp", damaged)));
  assert.ok(r.text.includes("no good update file (the checksum of an image is wrong)") && plain(r.text));
  r = await rig.run(c.chooseFile("app", fileOf("bad.upp", damaged)));
  assert.ok(r.text.includes("no good update file"));
  r = await rig.run(c.chooseFile("internal", fileOf("i.bin", blob(10))));
  assert.ok(r.text.includes("the internal flash") && r.text.includes("read only") && plain(r.text));
  r = await rig.run(c.chooseFile("boot", fileOf("REOWON.UPP", UPP_GOOD())));
  assert.ok(r.text.includes("nothing for the bootloader"), r.text);
  assert.deepEqual([c.state.files, c.state.upp], [{}, null]);
});

test("controller: an app linked for another address is judged when the unit is known, before any proof, and blocks the write", async () => {
  const rig = await newUnit(), c = controllerOn(rig), upp = Uint8Array.from(UPP_GOOD());
  new DataView(upp.buffer).setUint32(64, 0x08010000, true);
  new DataView(upp.buffer).setUint32(RL.UPP.FIELDS, RL.crc32(upp.subarray(0, RL.UPP.FIELDS)), true);
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", upp)));
  assert.equal(c.state.fileProblem, null, "the unit is not known yet");
  ok(await rig.run(c.connect()));
  const start = c.session.hello.row("app").start;
  assert.ok(start !== 0x08010000);
  const problem = c.state.fileProblem;
  for (const word of ["REOWON.UPP is linked for the address 0x08010000", `starts at 0x${RL.hex8(start)}`]) assert.ok(problem.includes(word), problem);
  plain(problem);
  assert.equal(RL.nextStep(c.state).id, "backup");
  assert.equal((await unit.query("executed")).PROOF, undefined, "said before the loader was shown a backup");
  ok(await rig.run(c.backupFolder(new MemDir())));
  assert.equal(RL.nextStep(c.state).id, "fixFiles");
  const before = await asked(rig);
  blockedWith(await c.install(), "linked for the address");
  assert.deepEqual(await asked(rig), before);
  ok(c.removeFile("app"));
  assert.equal(c.state.fileProblem, null);
  const fits = Uint8Array.from(UPP_GOOD());
  assert.equal(RL.sourceBytes("REOWON.UPP", fits, "app").loadAddress, start);
  ok(await c.chooseUpdateFile(fileOf("REOWON.UPP", fits)));
  assert.equal(c.state.fileProblem, null);
  assert.equal(RL.nextStep(c.state).id, "install");
});

test("controller: files that do not fit or are empty are judged at choosing, the plan is checked before the first byte is sent", async () => {
  const {rig, c} = await provenPage();
  await c.chooseFile("app", fileOf("big.bin", new Uint8Array(c.session.hello.row("app").length + 1)));
  assert.ok(c.state.fileProblem.includes("do not fit the app"), c.state.fileProblem);
  await c.chooseFile("drive", fileOf("d.bin", blob(100, 54)));
  const before = await asked(rig);
  blockedWith(await c.install(), "do not fit the app");
  assert.deepEqual(await asked(rig), before);
  ok(c.removeFile("app"));
  await c.chooseFile("app", fileOf("empty.bin", new Uint8Array(0)));
  assert.ok(c.state.fileProblem.includes("is empty"));
  assert.equal((await unit.query("programmed")).length, 0);
  ok(c.removeFile("app"));
  assert.equal(c.state.fileProblem, null);
  assert.deepEqual(c.buildPlan().map((p) => p.area), ["drive"]);
});
