#!/usr/bin/env python3
"""Test of stock_stream.js and its Node.js driver launch.mjs, without a scope. A made-up program (no loader build) stands in.
  sequence  under node, on a recording transport: every packet waits for the one before, a silent scope gets nothing but *IDN?, a failing
            last packet is normal, an earlier one ends the run
  driver    launch.mjs --dry; and on a pseudo terminal with the real serial driver (only when `npm install` was run here, else it says so):
            the bytes that arrive = the packets of the library
Opens no serial port of the PC. Run: python3 -I toolchain/ramlaunch/launch_test.py (cwd hds307s/)."""
import os, pty, subprocess, sys, tempfile, threading, time, tty

HERE = os.path.dirname(os.path.abspath(__file__))
SEQUENCE = r"""
const assert = require("node:assert/strict"), S = require(process.argv[1] + "/stock_stream.js"), fs = require("node:fs");
const program = new Uint8Array(fs.readFileSync(process.argv[2])), enc = (t) => new TextEncoder().encode(t);
function rig({reply = "OWON,X\n", failAt = 0} = {}) {
  const r = {packets: [], busy: false, overlap: 0};
  r.send = async (b) => {
    if (r.busy) r.overlap++;
    r.busy = true; await new Promise((ok) => setImmediate(ok)); r.busy = false;
    r.packets.push(Buffer.from(b)); if (r.packets.length === failAt) throw new Error("gone");
  };
  r.receive = async () => enc(reply);
  return r;
}
(async () => {
  const ok = rig(), end = await S.launch(ok, program), total = end.total;
  assert.deepEqual([end.sent, end.last, ok.overlap, ok.packets.length], [total, "sent", 0, total]);
  assert.ok(ok.packets.every((p) => p.length >= 1 && p.length <= 64));
  assert.ok(ok.packets.at(-1).equals(Buffer.from(S.START)));
  fs.writeFileSync(process.argv[3], Buffer.concat(ok.packets));
  const silent = rig({reply: ""});
  await assert.rejects(S.launch(silent, program), /did not answer/); assert.equal(silent.packets.length, 1);
  assert.equal((await S.launch(rig({failAt: total}), program)).last, "gone");
  await assert.rejects(S.launch(rig({failAt: total - 1}), program), /gone/);
})().catch((e) => { console.error(e); process.exit(1); });
"""


def driver(*args):
    run = subprocess.run(["node", os.path.join(HERE, "launch.mjs"), *args], capture_output=True, text=True, timeout=60)
    return run.returncode, run.stdout + run.stderr


def main():
    with tempfile.TemporaryDirectory() as d:
        program, expected = os.path.join(d, "program.bin"), os.path.join(d, "expected.bin")
        with open(program, "wb") as f:
            f.write(bytes((7 * i + 1) & 0xFF for i in range(9108)))
        subprocess.run(["node", "-e", SEQUENCE, HERE, program, expected], check=True, timeout=60)
        code, text = driver(program, "--dry")
        assert code == 0 and "VERDICT send PASS" in text, text
        assert driver()[0] == 2, "no file must be refused"
        if not os.path.isdir(os.path.join(HERE, "node_modules")):
            print("launch_test: sequence and dry run passed; pseudo terminal NOT RUN (no npm install here)")
            return
        master, slave = pty.openpty()
        tty.setraw(slave)
        got = bytearray()

        def scope():
            while True:
                try:
                    data = os.read(master, 4096)
                except OSError:
                    return
                if not got and data.startswith(b"*IDN?"):
                    os.write(master, b"OWON,PTY\n")
                got.extend(data)
        threading.Thread(target=scope, daemon=True).start()
        code, text = driver(program, "--port", os.ttyname(slave), "--no-usb-check")
        time.sleep(0.2)
        with open(expected, "rb") as f:
            want = f.read()
        assert code == 0 and bytes(got) == want, "%s\n%d of %d bytes" % (text, len(got), len(want))
        print("launch_test: sequence, dry run and pseudo terminal passed (%d bytes)" % len(want))


if __name__ == "__main__":
    if sys.argv[1:]:
        sys.exit("launch_test.py takes no argument")
    main()
