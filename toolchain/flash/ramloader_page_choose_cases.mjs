// Cases of the page tests: the user chooses files: the release file, the files of the drive and FPGA slot B, what is refused and why.
// Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import {blob, fpgaBlob} from "./ramloader_page_rig.mjs";
import {plain, test, same, UPP_GOOD, fileOf, unreadable, ok, connectedPage, provenPage, asked, LOADER,
  RELEASE, releaseFile} from "./ramloader_page_harness.mjs";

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
