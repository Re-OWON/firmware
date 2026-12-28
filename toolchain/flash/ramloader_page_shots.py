#!/usr/bin/env python3
"""Screenshots of the drawing of ramloader.html: nine states of the page (first view, connected without backup, backup proven, writing, link
lost during a write, bootloader confirmation, after an error, the end of an install without and with the
bootloader), each at 1400 and 400 px, light and dark (ramloader_page_shots.mjs, headless
Chrome from file://; a console error fails the run). Reads: ramloader.html, the oracle of ramloader_page_test.py. Writes the PNG files into
the directory given, HTML copies and chip files into a temporary directory and the build of ramloader-host in ramloader/target. Opens no serial port.
Run: python3 -I toolchain/flash/ramloader_page_shots.py OUTDIR"""
import json
import os
import shutil
import subprocess
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import ramloader_page_test as T  # noqa: E402


def main():
    node, chrome = shutil.which("node"), shutil.which("google-chrome") or shutil.which("chromium")
    if node is None or chrome is None or len(sys.argv) != 2:
        print("usage: ramloader_page_shots.py OUTDIR (needs node and google-chrome)")
        return 1
    program = T.build_program()
    pin = T.loader_pin(program)
    with tempfile.TemporaryDirectory() as tmp:
        oracle = os.path.join(tmp, "oracle.json")
        with open(oracle, "w") as f:
            json.dump(T.oracle(pin), f)
        run = subprocess.run([node, os.path.join(HERE, "ramloader_page_shots.mjs"), T.page_for_the_program(tmp, pin), oracle,
                              program, os.path.join(tmp, "chips"), os.path.abspath(sys.argv[1]), os.path.join(tmp, "html"), chrome],
                             timeout=170, check=False)
    return run.returncode


if __name__ == "__main__":
    sys.exit(main())
