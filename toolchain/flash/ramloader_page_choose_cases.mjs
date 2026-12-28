// Cases of the page tests: the user chooses files: the release file, the files of the drive and FPGA slot B, what is refused and why.
// Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {makeImage} from "./rl_start_fake.mjs";
import {unhex, blob, appBlob, fpgaBlob} from "./ramloader_page_rig.mjs";
import {plain, test, same, UPP_GOOD, fileOf, unreadable, controllerOn, ok, blockedWith, connectedPage, provenPage, asked, unit, MemDir,
  newUnit, ORACLE,
  LOADER, RELEASE, releaseBytes, releaseFile} from "./ramloader_page_harness.mjs";

const PARTS = ["app", "boot", "fpga_a"];
const chosen = (c) => [c.state.release && c.state.release.name, Object.keys(c.state.files).sort(), !!c.loaderImage];

test("controller: the release file gives the loader and the three parts that Install writes; files of their own are only for the drive and FPGA slot B", async () => {
  const {rig, c} = await connectedPage(), upp = UPP_GOOD(), own = fileOf("own.bin", fpgaBlob(500, 52));
  ok(await c.chooseRelease(fileOf(RELEASE, upp)));
  assert.deepEqual(chosen(c), [RELEASE, PARTS, true]);
  same(c.state.release, {name: RELEASE, length: upp.length});
  assert.deepEqual(c.loaderImage, LOADER);
  for (const area of ["loader", "app", "boot", "fpga_a", "internal"]) {
    const refused = await c.chooseFile(area, own);
    assert.equal(refused.ok, false);
    assert.ok(plain(refused.text).startsWith("The page takes no file of its own for "), refused.text);
    assert.equal(c.state.error.text, refused.text);
  }
  assert.deepEqual(chosen(c), [RELEASE, PARTS, true]);
  ok(await c.chooseFile("drive", own)); ok(await c.chooseFile("fpga_b", own));
  assert.deepEqual(Object.keys(c.state.files).sort(), ["app", "boot", "drive", "fpga_a", "fpga_b"]);
  ok(c.removeRelease());
  assert.deepEqual(chosen(c), [null, ["drive", "fpga_b"], false]);
  assert.equal(rig.opens, 1);
});

test("controller: a file that is no release file, is of an old version, cut, damaged, unreadable or has another loader is refused at choosing with the reason of the tool, nothing is sent", async () => {
  const {rig, c} = await connectedPage(), upp = (name) => unhex(ORACLE.upp_cases.find((x) => x.name === name).hex), sent = await asked(rig);
  const NO_FILE = "is no update file (REOWON.UPP) for this program", NOT_GOOD = "is no good update file";
  const cases = [["plain.bin", blob(100, 53), NO_FILE], ["short.upp", new Uint8Array(0), NO_FILE], ["other loader.upp", releaseBytes({loader: makeImage(332)}), RL.WRONG_LOADER_FILE],
    ["old.upp", upp("other version"), `${NOT_GOOD} (no update file of version 2)`], ["cut.upp", upp("cut short"), `${NOT_GOOD} (shorter than a header)`],
    ["longer.upp", upp("longer"), `${NOT_GOOD} (file length)`], ["cut later.upp", UPP_GOOD().slice(0, -5), `${NOT_GOOD} (file length)`],
    ["damaged.upp", upp("last byte changed"), `${NOT_GOOD} (the checksum of an image is wrong)`], ["header.upp", upp("header changed"), `${NOT_GOOD} (the checksum of its header is wrong)`],
    ["empty.upp", upp("empty fpga"), `${NOT_GOOD} (one of its images is empty)`]];
  const refusals = async (left) => {
    for (const [name, bytes, why] of cases) {
      const r = await c.chooseRelease(fileOf(name, bytes));
      assert.deepEqual([r.ok, r.blocked], [false, undefined]);
      assert.ok(plain(r.text).includes(why) && (why === RL.WRONG_LOADER_FILE || r.text.startsWith(name)), r.text);
      assert.deepEqual([c.state.error.text, c.state.busy], [r.text, null]);
      assert.deepEqual(chosen(c), left);
    }
    const gone = await c.chooseRelease(unreadable("gone.upp"));
    assert.ok(plain(gone.text).includes("gone.upp cannot be read") && gone.text.includes("could not be read"), gone.text);
    assert.deepEqual(chosen(c), left);
  };
  await refusals([null, [], false]);
  ok(await c.chooseRelease(releaseFile()));
  await refusals([RELEASE, PARTS, true]);                                     // the good file that was chosen before stays
  assert.deepEqual(await asked(rig), sent);
});

test("controller: a file for the drive or FPGA slot B that cannot be read or is a release file is refused with one sentence and nothing chosen", async () => {
  const {rig, c} = await connectedPage(), sent = await asked(rig);
  for (const [area, words] of [["drive", "nothing for the drive"], ["fpga_b", "nothing for FPGA slot B"]]) {
    let r = await c.chooseFile(area, unreadable("gone.bin"));
    assert.ok(!r.ok && plain(r.text).includes("gone.bin cannot be read") && r.text.includes("could not be read"), r.text);
    r = await c.chooseFile(area, releaseFile());
    assert.ok(!r.ok && plain(r.text).includes(words), r.text);
    const damaged = Uint8Array.from(UPP_GOOD()); damaged[damaged.length - 1] ^= 1;
    r = await c.chooseFile(area, fileOf("bad.upp", damaged));
    assert.ok(!r.ok && plain(r.text).includes("no good update file"), r.text);
  }
  assert.deepEqual([c.state.files, c.state.busy], [{}, null]);
  assert.deepEqual(await asked(rig), sent);
});

test("controller: an app linked for another address is judged when the unit is known, before any proof, and blocks the write", async () => {
  const rig = await newUnit(), c = controllerOn(rig), upp = Uint8Array.from(UPP_GOOD());
  new DataView(upp.buffer).setUint32(64, 0x08010000, true);
  new DataView(upp.buffer).setUint32(RL.UPP.FIELDS, RL.crc32(upp.subarray(0, RL.UPP.FIELDS)), true);
  ok(await c.chooseRelease(fileOf(RELEASE, upp)));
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
  ok(c.removeRelease());
  assert.equal(c.state.fileProblem, null);
  const fits = Uint8Array.from(UPP_GOOD());
  assert.equal(RL.sourceBytes("REOWON.UPP", fits, "app").loadAddress, start);
  ok(await c.chooseRelease(fileOf(RELEASE, fits)));
  assert.equal(c.state.fileProblem, null);
  assert.equal(RL.nextStep(c.state).id, "confirmBoot");
});

test("controller: files that do not fit or are empty are judged at choosing, the plan is checked before the first byte is sent", async () => {
  const {rig, c} = await provenPage();
  ok(await c.chooseRelease(releaseFile({app: appBlob(c.session.hello.row("app").length + 1, 53)})));
  assert.ok(c.state.fileProblem.includes("do not fit the app"), c.state.fileProblem);
  ok(await c.chooseFile("drive", fileOf("d.bin", blob(100, 54))));
  const before = await asked(rig);
  ok(c.setBootConfirmed(true));
  blockedWith(await rig.run(c.install()), "do not fit the app");
  assert.deepEqual(await asked(rig), before);
  ok(c.removeRelease());
  assert.equal(c.state.fileProblem, null);
  ok(await c.chooseFile("drive", fileOf("empty.bin", new Uint8Array(0))));
  assert.ok(c.state.fileProblem.includes("is empty"));
  assert.equal((await unit.query("programmed")).length, 0);
  ok(await c.chooseFile("drive", fileOf("d.bin", blob(100, 54))));
  assert.equal(c.state.fileProblem, null);
  assert.deepEqual(c.buildPlan().map((p) => p.area), ["drive"]);
});

test("controller: every choice of the release file, the drive and FPGA slot B: a plan with a bootloader has the app too", async () => {
  const {c} = await provenPage(), own = {drive: fileOf("d.bin", blob(100, 54)), fpga_b: fileOf("b.bin", fpgaBlob(20000, 58))};
  ok(c.setUnfreeze(true));
  for (const release of [false, true]) for (const single of [[], ["drive"], ["fpga_b"], ["drive", "fpga_b"]]) {
    if (release) ok(await c.chooseRelease(releaseFile()));
    for (const area of single) ok(await c.chooseFile(area, own[area]));
    assert.equal(c.state.fileProblem, null);
    assert.deepEqual(c.buildPlan().map((p) => p.area).sort(), [...(release ? PARTS : []), ...single].sort());
    ok(c.removeRelease());
    assert.deepEqual(c.buildPlan().map((p) => p.area).sort(), [...single].sort(), "the bootloader goes with the app");
    for (const area of single) ok(c.removeFile(area));
  }
});
