// Cases of the page tests: the start of the loader from our app and from the rescue, on the fake console of rl_start_fake.mjs; the loader that
// then answers is the engine of the loader. Run by ramloader_page_test.mjs.
import assert from "node:assert/strict";
import RL from "./rl_page_state.js";
import RLStart from "./rl_start.js";
import {makeImage, uncheckedImage} from "./rl_start_fake.mjs";
import {PAGE_PIN, unit, newUnit, bootPage, controllerOn, fileOf, sha256, ok, blockedWith, test, same, html} from "./ramloader_page_harness.mjs";

const {STARTERS, RESCUE_REFUSALS} = RLStart;
const NEXT = {
  app: "The scope runs the Re:OWON firmware. Choose the loader file, then press Start the loader.",
  rescue: "The scope is in rescue mode. Choose the loader file, then press Start the loader.",
};
const CHOOSE_AGAIN = "The loader runs. Press Connect once more and choose the scope again: it is a new port now.";

// A page whose pin names `image`, connected to the port of `starter`. `lines`: the lines it said it sent; `waits`: the times it said it waits.
async function starterPage(starter, {image = makeImage(), ...faults} = {}) {
  const rig = await newUnit(), lines = new Set(), waits = [], console = rig.startsFrom(starter, faults);
  const c = controllerOn(rig, {pin: JSON.stringify({...JSON.parse(PAGE_PIN), sha256: sha256(image)}),
    onChange: ({progress}) => { if (progress && progress.what === "loader") lines.add(`${progress.done} of ${progress.total}`);
      if (progress && progress.what === "loader-wait") waits.push(rig.clock.now()); }});
  ok(await rig.run(c.connect()));
  assert.equal(c.state.link, starter.name);
  assert.equal(RL.nextStep(c.state).text, NEXT[starter.name]);
  blockedWith(await c.startLoader(), "Choose the loader file first.");
  return {rig, c, console, image, lines, waits};
}

test("start: a loader port that the browser lists says HELLO with no further click, from the app and from the rescue", async () => {
  for (const starter of Object.values(STARTERS)) {
    const {rig, c, console, image, lines} = await starterPage(starter);
    rig.serial.known = true;                                  // the user chose the loader's port at an earlier visit
    ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
    ok(await rig.run(c.startLoader()));
    same(Uint8Array.from(console.fake.staged), image);
    same([...lines], ["1 of 3", "2 of 3", "3 of 3"]);
    assert.equal(c.state.link, "connected");
    assert.equal(c.state.unit.chipId, RL.hex8(c.session.hello.chipId));
    assert.equal(rig.serial.requests.length, 1);
    blockedWith(await c.startLoader(), "The loader runs already.");
  }
});

test("start: a loader port that the browser lists 1 s after the old one vanished says HELLO with no further click", async () => {
  for (const starter of Object.values(STARTERS)) {
    const {rig, c, console, image, waits} = await starterPage(starter);
    Object.assign(rig.serial, {known: true, listedAfterS: 1});
    ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
    ok(await rig.run(c.startLoader()));
    assert.deepEqual([c.state.link, rig.serial.requests.length], ["connected", 1]);
    const waited = rig.clock.now() - console.lostAt;
    assert.ok(waits[0] - console.lostAt < 0.1 && waited >= 1 && waited < 1.5, `HELLO after ${waited} s`);
  }
});

test("start: a loader port that the browser never lists asks for a second Connect after 3 s", async () => {
  for (const starter of Object.values(STARTERS)) {
    const {rig, c, console, image, waits} = await starterPage(starter);
    ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
    ok(await rig.run(c.startLoader()));
    const waited = rig.clock.now() - console.lostAt;
    assert.ok(waits[0] - console.lostAt < 0.1 && waited >= 3 && waited < 3.5, `the sentence after ${waited} s`);
    assert.equal(c.state.link, "started");
    assert.equal(RL.nextStep(c.state).text, CHOOSE_AGAIN);
    ok(await rig.run(c.connect()));
    assert.deepEqual([c.state.link, rig.serial.requests.length], ["connected", 2]);
  }
});

test("start: a file with a bad header and the file of another release are refused by their sentence, nothing is sent", async () => {
  const {rig, c, console, image} = await starterPage(STARTERS.app);
  ok(await c.chooseLoaderFile(fileOf("other.bin", makeImage(332))));
  assert.equal(c.state.loaderFile.fault, "This loader file is not the one of this page: take the loader file of the same release.");
  blockedWith(await rig.run(c.startLoader()), c.state.loaderFile.fault);
  let fault = null;
  try { RLStart.checked(uncheckedImage()); } catch (err) { fault = err.message; }
  ok(await c.chooseLoaderFile(fileOf("bad.bin", uncheckedImage())));
  assert.ok(fault && c.state.loaderFile.fault === fault);
  assert.equal(RL.blockedBy(c.state, "startLoader"), fault);
  same(console.fake.sent, []);
  ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
  assert.equal(RL.allowedActions(c.state).startLoader, true);
  ok(c.removeLoaderFile());
  assert.equal(c.state.loaderFile, null);
});

test("start: an error answer of RAMLOADGO shows its sentence, the flash is untouched and the start can be tried again", async () => {
  for (const [starter, go, text] of [[STARTERS.app, "ERR RAMLOADGO header", "ERR RAMLOADGO header"], [STARTERS.rescue, "ERR header", RESCUE_REFUSALS["ERR header"]]]) {
    const {rig, c, image} = await starterPage(starter, {go});
    ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
    assert.equal((await rig.run(c.startLoader())).ok, false);
    same(c.state.error, {text, now: "Nothing was written to the flash.", todo: "Press Connect and start the loader again."});
    assert.deepEqual([c.state.link, c.state.busy, c.port], ["none", null, null]);
    ok(await rig.run(c.connect()));
    assert.equal(c.state.link, starter.name);
  }
});

test("start: a start that fails, or a Connect that is cancelled, after an unfinished bootloader write keeps the sentences that say do not switch off", async () => {
  const HALF = "The loader may still be writing the bootloader, or the bootloader may be half written. Do not switch the unit off.";
  for (const starter of Object.values(STARTERS)) {
    const {rig, c} = await bootPage(5000, 23), image = makeImage();
    await unit.fault("reply_lost_of", {kind: "COMMIT"});
    await unit.fault("reopen_fails", {value: true});
    assert.equal((await rig.run(c.install())).ok, false);
    assert.deepEqual([c.state.link, c.state.afterCommit], ["lost", true]);
    const step = RL.nextStep(c.state).text;
    assert.ok(step.includes("Do not switch the unit off."));
    rig.startsFrom(starter, {go: "ERR header"});
    c.pin = JSON.stringify({...JSON.parse(PAGE_PIN), sha256: sha256(image)});
    ok(await rig.run(c.connect()));
    ok(await c.chooseLoaderFile(fileOf("loader.bin", image)));
    const failed = await rig.run(c.startLoader());
    same(c.state.error, {text: failed.text, now: HALF, todo: step});
    assert.ok(RL.leaveWarning(c.state).includes("unable to start"));
    ok(await rig.run(c.connect()));
    assert.equal(c.state.link, starter.name);
    rig.serial.offered = false;
    assert.equal((await rig.run(c.connect())).ok, false);
    same([c.state.error.now, c.state.error.todo, RL.nextStep(c.state).text], [HALF, step, step]);
  }
});

test("sentences: the card Connect and the progress of the start", () => {
  for (const sentence of ["Connect the scope with the USB cable and switch it on. Press Connect and choose the scope in the list of the browser.",
    "Scope with the original firmware", "Start the loader with the command line tool first, then press Connect.",
    "Sending the loader to the scope: ${p.done} of ${p.total} lines.",
    "The loader is sent. The page waits until it runs on the scope."]) assert.equal(html.split(sentence).length, 2, sentence);
});
