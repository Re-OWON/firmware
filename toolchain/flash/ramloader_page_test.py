#!/usr/bin/env python3
"""The Web Serial page of the RAM loader (ramloader.html) under node: its core (the files that its script tags name) runs against the
engine of the loader (the program ramloader-host, built here) through a fake navigator.serial, a virtual clock and a fake backup folder
(ramloader_page_test.mjs, ramloader_page_harness.mjs and the ramloader_page_*_cases.mjs).
This wrapper holds what only Python can say: the constants of ramloader_wire.py and ramloader.py, deadline samples and REOWON.UPP files
built by toolchain/package (the oracle, written to a fresh temporary file for the node run). Without node the test FAILS (it never skips).
Reads: ramloader.html and its core files, the modules named. Writes: a temporary directory (oracle, page, chip files) and the build of
ramloader-host in ramloader/target. Opens no port. Exit: 0 PASS, 1 FAIL, 97 refused on a machine that is not the build host (heavy_guard.py).
Run: python3 -I toolchain/flash/ramloader_page_test.py (cwd hds307s/)."""
import json
import os
import random
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.join(HERE, "..", "package"))
sys.path.insert(0, os.path.join(HERE, "..", "bitstream"))
import flashmap  # noqa: E402
from heavy_guard import heavy_guard  # noqa: E402
import update_file as packer  # noqa: E402
import ramloader as R  # noqa: E402
import ramloader_header as H  # noqa: E402
import ramloader_pin as P  # noqa: E402
import ramloader_wire as W  # noqa: E402
from update_file_test import PARTS, without_part  # noqa: E402
from ramloader_pin_test import DAMAGED  # noqa: E402     both parsers refuse the same lines

COMMIT = "0123456789abcdef0123456789abcdef01234567"
NODE_SECONDS = 240           # about 4 times the run of all cases on a PC with other work (50 to 80 s), so only a run that hangs reaches it
STOP_SECONDS = 10            # for a run told to stop: it names its open cases at once
APP_ADDRESS = 0x08006000
BOOT_WRITE_S = 4.0           # the write of the bootloader after COMMIT on the clock of the rig (a stand-in: not measured)
RAMLOADER = os.path.join(HERE, "..", "..", "ramloader")
TARGET = "x86_64-unknown-linux-gnu"


def build_program():
    """The path of ramloader-host, built from the sources of this checkout."""
    cargo = os.path.expanduser("~/.cargo/bin/cargo")
    subprocess.run([cargo, "build", "--release", "--quiet", "-p", "ramloader-host", "--target", TARGET], cwd=RAMLOADER, check=True)
    return os.path.abspath(os.path.join(RAMLOADER, "target", TARGET, "release", "ramloader-host"))


def loader_pin(program):
    """The pin of the image the program names, by its own --info."""
    return json.loads(subprocess.run([program, "--info"], stdout=subprocess.PIPE, check=True).stdout)["pin"]


def made_up_app(n, seed):
    """An app of the form the loader asks for: its vectors are the end of the RAM and an address in the app."""
    return struct.pack("<II", 0x20010000, APP_ADDRESS + 0x101) + random.Random(seed).randbytes(n - 8)


def made_up_fpga(n, seed):
    """An FPGA image of the form the loader asks for: the preamble and the words before the first frame."""
    data = bytearray(random.Random(seed).randbytes(n))
    data[0x20:0x24], data[0x38:0x40] = b"\xCC\x55\xAA\x33", b"\xC3\x00\x00\x06\x00\x00\x00\x01"
    return bytes(data)


def upp_case(name, data):
    """A file and what `packer.parse` says of it: the fields, or the text of its refusal."""
    try:
        package = packer.parse(data)
    except ValueError as err:
        return {"name": name, "hex": data.hex(), "error": str(err)}
    return {"name": name, "hex": data.hex(), "commit": package.commit, "load_address": package.load_address,
            "parts": [{"length": len(part), "crc": zlib.crc32(part)} for part in (package.loader, package.bootloader, package.app, package.fpga.image)],
            "image_id": package.fpga.image_id, "map_rev": package.fpga.map_rev}


def upp_cases():
    app, image = made_up_app(3000, 21), made_up_fpga(70000, 22)
    loader, bootloader = random.Random(23).randbytes(900), random.Random(24).randbytes(1100)
    good = packer.build(packer.Package(COMMIT, APP_ADDRESS, loader, bootloader, app, packer.Fpga(image, 0x1234, 3)))
    bad_image = bytearray(good)
    bad_image[-1] ^= 1
    bad_header = bytearray(good)
    bad_header[40] ^= 1
    return [upp_case("app and fpga", good), upp_case("last byte changed", bytes(bad_image)),
            upp_case("header changed", bytes(bad_header)), upp_case("cut short", good[:50]), upp_case("longer", good + b"\0"),
            upp_case("other version", good[:8] + struct.pack("<I", 1) + good[12:]),
            *(upp_case("empty " + name, without_part(good, i)) for i, name in enumerate(PARTS))]


def oracle(pin):
    """Every constant the page repeats, from its owner (ramloader_wire.py, ramloader.py, update_file.py), and samples of the functions."""
    wire = {name: getattr(W, name) for name in ("HEADER_LEN", "MAX_PAYLOAD", "CRC_LEN", "PROTOCOL", "REPLY_FLAG", "ERROR_KIND", "IDLE_S", "TICK_S",
                                                 "SILENCE_S", "PIECE_BYTES", "CHUNK_HEADER", "READ_BYTES", "UNFREEZE")}
    deadline = {name: getattr(W, name) for name in ("BASE_S", "SCAN_BYTES_PER_S", "UNIT_TRY_S", "UNIT_TRY_S_PER_64K", "UNIT_TRIES",
                                                     "COMMIT_REPLY_S", "COMMIT_MORE_PAGES", "SIGN_S")}
    reply_samples = [[length, unit, W.reply_deadline_s(length, unit)]
                     for length in (0, 1000, 80000, 524288, 8388608) for unit in (0, 2048, 4096, 65536)]
    commit_samples = [[length, unit, original, W.commit_deadline_s(R.Row(W.AREAS["boot"], W.ACCESS_WHOLE, 0, length, unit), original)]
                      for length, unit in ((flashmap.APP_BASE - flashmap.FLASH_BASE, 2048), (131072, 65536)) for original in (False, True)]
    gen, resend = W.resend_times(), []
    for _ in range(10):
        resend.append(next(gen))
    return {
        "sync": list(W.SYNC), "wire": wire, "kinds": W.KINDS, "write_kinds": list(W.WRITE_KINDS), "areas": W.AREAS, "deadline": deadline,
        "access": {"READ_ONLY": W.ACCESS_READ_ONLY, "WHOLE": W.ACCESS_WHOLE, "UNITS": W.ACCESS_UNITS, "UNITS_FLAG": W.ACCESS_UNITS_FLAG},
        "reasons": {str(code): name for code, name in W.REASONS.items()},
        "usb": {"vendor": R.USB_ID[0], "product": R.USB_ID[1]},
        "tool": {"RECONNECTS": R.RECONNECTS, "RECONNECT_PAUSE_S": R.RECONNECT_PAUSE_S, "BAUD": R.BAUD,
                 "PACKAGE_MAGIC": R.PACKAGE_MAGIC.decode(), "UPDATE_ORDER": list(R.UPDATE_ORDER),
                 "BACKUP_FILES": [[name, list(areas)] for name, areas in R.BACKUP_FILES]},
        "hello": {"head": R.HELLO_HEAD.size, "row": R.ROW.size},
        "upp": {"fields": packer.FIELDS.size, "header": packer.HEADER, "version": packer.VERSION},
        "reply_samples": reply_samples, "commit_samples": commit_samples, "resend": resend, "upp_cases": upp_cases(),
        "image": {"fields": list(W.LoaderImage._fields), "limits": {"HEADER_LEN": H.LEN, "MAX_LEN": H.MAX_LEN},
                  "numbers": P.parse(json.dumps(pin))._asdict(), "pin": json.dumps(pin),
                  "damaged": DAMAGED, "changed_crc": "%08x" % (int(pin["read_only_crc"], 16) ^ 0xFFFFFFFF)},
        "commit": COMMIT, "boot_write_s": BOOT_WRITE_S, "original_app_at": flashmap.ORIGINAL_APP_BASE - flashmap.FLASH_BASE,
    }


def page_for_the_program(directory, pin):
    """The page with the pin of the program's image, as ramloader_pin.py would write it: the cases run the page as it is after a pin."""
    with open(os.path.join(HERE, "ramloader.html")) as f:
        page = P.page_with_pin(f.read(), json.dumps(pin))
    path = os.path.join(directory, "ramloader.html")
    with open(path, "w") as f:
        f.write(page)
    return path


def run_node(command, **options):
    """subprocess.run of a run of the cases. After NODE_SECONDS it is told to stop: it names the cases that had not ended, and its return code is 1."""
    with subprocess.Popen(command, **options) as run:
        try:
            out, _ = run.communicate(timeout=NODE_SECONDS)
        except subprocess.TimeoutExpired:
            print(f"\nFAIL: stopped after {NODE_SECONDS} s", flush=True)
            run.terminate()
            try:
                out, _ = run.communicate(timeout=STOP_SECONDS)
            except subprocess.TimeoutExpired:
                run.kill()
                out, _ = run.communicate()
        return subprocess.CompletedProcess(command, run.returncode, out)


def main():
    heavy_guard("ramloader_page_test.py", "gf.sh wt -- python3 -I toolchain/flash/ramloader_page_test.py")
    node = shutil.which("node")
    if node is None:
        print("FAIL: node is not installed; ramloader_page_test.py runs the page's core under node and never skips")
        return 1
    program = build_program()
    pin = loader_pin(program)
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "oracle.json")
        with open(path, "w") as f:
            json.dump(oracle(pin), f)
        run = run_node([node, os.path.join(HERE, "ramloader_page_test.mjs"), page_for_the_program(tmp, pin), path, program, os.path.join(tmp, "chips")])
    return run.returncode


if __name__ == "__main__":
    sys.exit(main())
