"""What the tests of the command line tool (reowon.mjs) share: a copy of the tool beside a ramloader.pin of its own, and a release file whose
loader that pin names. A library; it writes only into the directories it is given and into one temporary directory per process."""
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
import update_file  # noqa: E402
from ramloader_test import make_upp  # noqa: E402


def name_port(slave):
    """A path of its own for the pseudo terminal `slave`. Not its /dev/pts name: that number is free again at the close, and a test
    that runs beside this one may get it, so a tool that opens the port of an unplugged scope again would talk to another scope."""
    path = os.path.join(tempfile.mkdtemp(prefix="owon_port."), "port")
    os.symlink(os.ttyname(slave), path)
    return path


def unname_port(path):
    """Before the close of the terminal; a second call does nothing."""
    shutil.rmtree(os.path.dirname(path), ignore_errors=True)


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
def changed_tool(name, good, bad):
    """A copy of the tool for LOADER in which the text `good` of the file `name` is `bad`."""
    with tempfile.TemporaryDirectory() as tmp:
        yield tool_copy(tmp, pin_of(LOADER), (name, good, bad))


@functools.cache
def pinned_tool():
    """The copy of the unchanged tool for LOADER that the cases of one process share."""
    directory = tempfile.TemporaryDirectory()
    atexit.register(directory.cleanup)
    return tool_copy(directory.name, pin_of(LOADER))


def release(directory, name="REOWON.UPP", loader=LOADER):
    """A release file with `loader`: its path and {area: bytes} of what an install writes."""
    path, _app, _fpga = make_upp(directory, name, M.app_blob(9000, 32), loader=loader)
    with open(path, "rb") as f:
        parts = update_file.parse(f.read())
    return path, {"boot": parts.bootloader, "app": parts.app, "fpga_a": parts.fpga.image}
