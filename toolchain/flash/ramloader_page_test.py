#!/usr/bin/env python3
"""The Web Serial page of the RAM loader (ramloader.html) under node: its own script, taken out of the HTML, runs against the model
(ramloader_model.py serve) through a fake navigator.serial, a virtual clock and a fake backup folder (ramloader_page_test.mjs).
This wrapper holds what only Python can say: the constants of ramloader_wire.py and ramloader.py, deadline samples and REOWON.UPP files
built by toolchain/package (the oracle, written to a fresh temporary file for the node run). Without node the test FAILS (it never skips).
Reads: ramloader.html, the modules named. Writes: a temporary oracle file. Opens no port. Run: python3 -I toolchain/flash/ramloader_page_test.py
(cwd hds307s/)."""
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
import package as packer  # noqa: E402
import ramloader as R  # noqa: E402
import ramloader_header as H  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_pin as P  # noqa: E402
import ramloader_wire as W  # noqa: E402
from ramloader_pin_test import DAMAGED  # noqa: E402     both parsers refuse the same lines

COMMIT = "0123456789abcdef0123456789abcdef01234567"
NODE_SECONDS = 120


def blob(n, seed):
    return random.Random(seed).randbytes(n)


def upp_case(name, data):
    """A file and what `packer.parse` says of it: the fields, or the text of its refusal."""
    try:
        package = packer.parse(data)
    except ValueError as err:
        return {"name": name, "hex": data.hex(), "error": str(err)}
    fpga = None if package.fpga is None else {"length": len(package.fpga.image), "crc": zlib.crc32(package.fpga.image),
                                              "image_id": package.fpga.image_id, "map_rev": package.fpga.map_rev}
    return {"name": name, "hex": data.hex(), "commit": package.commit, "load_address": package.load_address, "app_length": len(package.app),
            "app_crc": zlib.crc32(package.app), "fpga": fpga}


def upp_cases():
    app, image = blob(3000, 21), blob(70000, 22)
    good = packer.build(app, COMMIT, 0x08006000, packer.Fpga(image, 0x1234, 3))
    only = packer.build(app, COMMIT, 0x08006000)
    bad_image = bytearray(good)
    bad_image[-1] ^= 1
    bad_header = bytearray(good)
    bad_header[40] ^= 1
    return [upp_case("app and fpga", good), upp_case("app only", only), upp_case("last byte changed", bytes(bad_image)),
            upp_case("header changed", bytes(bad_header)), upp_case("cut short", good[:50]), upp_case("longer", good + b"\0"),
            upp_case("other version", good[:8] + struct.pack("<I", 2) + good[12:])]


def oracle():
    """Every constant the page repeats, from its owner (ramloader_wire.py, ramloader.py, package.py), and samples of the functions."""
    wire = {name: getattr(W, name) for name in ("HEADER_LEN", "MAX_PAYLOAD", "CRC_LEN", "PROTOCOL", "REPLY_FLAG", "ERROR_KIND", "IDLE_S", "TICK_S",
                                                 "SILENCE_S", "PIECE_BYTES", "CHUNK_HEADER", "READ_BYTES", "UNFREEZE")}
    deadline = {name: getattr(W, name) for name in ("BASE_S", "SCAN_BYTES_PER_S", "UNIT_TRY_S", "UNIT_TRY_S_PER_64K", "UNIT_TRIES")}
    reply_samples = [[length, unit, W.reply_deadline_s(length, unit)]
                     for length in (0, 1000, 80000, 524288, 8388608) for unit in (0, 2048, 4096, 65536)]
    write_samples = [[length, unit, W.write_deadline_s(length, unit)] for length, unit in ((5000, 2048), (2048, 2048), (150000, 65536),
                                                                                           (500000, 65536), (24576, 2048))]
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
        "reply_samples": reply_samples, "write_samples": write_samples, "resend": resend, "upp_cases": upp_cases(),
        "image": {"fields": list(W.LoaderImage._fields), "limits": {"HEADER_LEN": H.LEN, "MAX_LEN": H.MAX_LEN},
                  "model": M.MODEL_IMAGE._asdict(), "pin": M.MODEL_PIN, "damaged": DAMAGED},
        "commit": COMMIT, "boot_write_s": M.BOOT_WRITE_S,
    }


def page_for_the_model(directory):
    """The page with the pin of the model's image, as ramloader_pin.py would write it: the cases run the page as it is after a pin."""
    with open(os.path.join(HERE, "ramloader.html")) as f:
        page = P.page_with_pin(f.read(), M.MODEL_PIN)
    path = os.path.join(directory, "ramloader.html")
    with open(path, "w") as f:
        f.write(page)
    return path


def main():
    node = shutil.which("node")
    if node is None:
        print("FAIL: node is not installed; ramloader_page_test.py runs the page's script under node and never skips")
        return 1
    with tempfile.TemporaryDirectory() as tmp:
        path = os.path.join(tmp, "oracle.json")
        with open(path, "w") as f:
            json.dump(oracle(), f)
        run = subprocess.run([node, os.path.join(HERE, "ramloader_page_test.mjs"), page_for_the_model(tmp), path,
                              os.path.join(HERE, "ramloader_model.py")], timeout=NODE_SECONDS, check=False)
    return run.returncode


if __name__ == "__main__":
    sys.exit(main())
