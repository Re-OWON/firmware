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
import ramloader_pin as P  # noqa: E402
import update_file  # noqa: E402
from loader_on_pty import made_up_app  # noqa: E402
from rl_session_rig import make_upp  # noqa: E402


TOOL_FILE = re.compile(r"(rl_|reowon).*\.m?js")


def loader_image(length=1000):
    return H.fill(HT.make_image(length=length))


LOADER = loader_image()


def pin_of(loader, image):
    """The pin line of the release with `loader`; `image`: the numbers of the loader that runs."""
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
def changed_tool(name, good, bad, image):
    """A copy of the tool for LOADER and the running `image` in which the text `good` of the file `name` is `bad`."""
    with tempfile.TemporaryDirectory() as tmp:
        yield tool_copy(tmp, pin_of(LOADER, image), (name, good, bad))


@functools.cache
def pinned_tool(image):
    """The copy of the unchanged tool for LOADER and the running `image` that the cases of one process share."""
    directory = tempfile.TemporaryDirectory()
    atexit.register(directory.cleanup)
    return tool_copy(directory.name, pin_of(LOADER, image))


def script_beside_tool(image, script, good="", bad=""):
    """A copy of the file `script`, which imports the core as ../flash/, beside the copy of pinned_tool: it uses that core and pin. The text
    `good`, which stands in it once, is `bad`."""
    with open(script, encoding="utf-8") as f:
        source = f.read()
    assert not good or source.count(good) == 1, (script, good, source.count(good))
    path = os.path.join(tempfile.mkdtemp(prefix="beside.", dir=os.path.dirname(os.path.dirname(pinned_tool(image)))), os.path.basename(script))
    with open(path, "w", encoding="utf-8") as f:
        f.write(source.replace(good, bad) if good else source)
    return path


def release(directory, name="REOWON.UPP", loader=LOADER):
    """A release file with `loader`: its path and {area: bytes} of what an install writes."""
    path, _app, _fpga = make_upp(directory, name, app=made_up_app(9000, 32), loader=loader)
    with open(path, "rb") as f:
        parts = update_file.parse(f.read())
    return path, {"boot": parts.bootloader, "app": parts.app, "fpga_b": parts.restore, "fpga_a": parts.fpga.image}
