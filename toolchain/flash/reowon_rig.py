"""What the tests of the command line tool (reowon.mjs) share: a copy of the tool beside a ramloader.pin of its own, a release file whose
loader that pin names, and the Python model of the loader on a pseudo terminal. A library; it writes only into the directories it is
given, into one temporary directory per process and into one per terminal."""
import atexit
import contextlib
import functools
import hashlib
import os
import re
import shutil
import sys
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path[:0] = [HERE, os.path.join(os.path.dirname(HERE), "package")]
import ramloader_header as H  # noqa: E402
import ramloader_header_test as HT  # noqa: E402
import ramloader_model as M  # noqa: E402
import ramloader_pin as P  # noqa: E402
import ramloader_wire as W  # noqa: E402
import update_file  # noqa: E402
from loader_on_pty import PtyPort  # noqa: E402
from ramloader_test import make_upp  # noqa: E402


TOOL_FILE = re.compile(r"(rl_|reowon).*\.m?js")


def loader_image(length=1000):
    return H.fill(HT.make_image(length=length))


LOADER = loader_image()


def pin_of(loader, image=M.MODEL_IMAGE):
    """The pin line of the release with `loader`; `image`: the loader that runs, here the one the model names in its IMAGE reply."""
    return P.pin_text(hashlib.sha256(loader).hexdigest(), image)


def tool_copy(directory, pin, change=None):
    """The files of the tool in a new directory below `directory`, with the text `pin` as ramloader.pin (None: no such file); gives the path
    of reowon.mjs. `change`: (file, text that stands in it once, text instead of it)."""
    top = tempfile.mkdtemp(prefix="tool.", dir=directory)
    core = os.path.join(top, "flash")
    os.mkdir(core)
    for beside in ("ramlaunch", "node_modules"):
        os.symlink(os.path.join(os.path.dirname(HERE), beside), os.path.join(top, beside))
    for name in os.listdir(HERE):
        if TOOL_FILE.fullmatch(name):
            shutil.copy(os.path.join(HERE, name), core)
    if pin is not None:
        with open(os.path.join(core, "ramloader.pin"), "w", encoding="utf-8") as f:
            f.write(pin + "\n")
    if change is not None:
        name, good, bad = change
        with open(os.path.join(core, name), encoding="utf-8") as f:
            source = f.read()
        assert source.count(good) == 1, (name, good, source.count(good))
        with open(os.path.join(core, name), "w", encoding="utf-8") as f:
            f.write(source.replace(good, bad))
    return os.path.join(core, "reowon.mjs")


@contextlib.contextmanager
def changed_tool(name, good, bad, image=M.MODEL_IMAGE):
    """A copy of the tool for LOADER and the running `image` in which the text `good` of the file `name` is `bad`."""
    with tempfile.TemporaryDirectory() as tmp:
        yield tool_copy(tmp, pin_of(LOADER, image), (name, good, bad))


@functools.cache
def pinned_tool(image=M.MODEL_IMAGE):
    """The copy of the unchanged tool for LOADER and the running `image` that the cases of one process share."""
    directory = tempfile.TemporaryDirectory()
    atexit.register(directory.cleanup)
    return tool_copy(directory.name, pin_of(LOADER, image))


def release(directory, name="REOWON.UPP", loader=LOADER):
    """A release file with `loader`: its path and {area: bytes} of what an install writes."""
    path, _app, _fpga = make_upp(directory, name, M.app_blob(9000, 32), loader=loader)
    with open(path, "rb") as f:
        parts = update_file.parse(f.read())
    return path, {"boot": parts.bootloader, "app": parts.app, "fpga_a": parts.fpga.image}


class ModelOnPty(PtyPort):
    """The model of the loader (ramloader_model.py) on the memories of `unit`."""

    def __init__(self, unit, on_reply=None):
        super().__init__(M.MODEL_IMAGE, W.FrameReader(), on_reply)
        self.model = M.LoaderModel(unit)

    def answer(self, data):
        for kind, _seq, _payload in self.requests.feed(data):
            self.kinds.append(W.KIND_NAMES[kind])
        for frame, _cost in self.model.feed(data):
            if not self.reply(frame):
                return
