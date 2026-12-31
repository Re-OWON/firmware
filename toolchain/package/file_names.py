"""The name of a file of ours once it leaves the folder it was built in:

  reowon-<board>-<kind>-<version>-<build id>.<extension>      reowon-hds307s-update-0.1.3-6f3a1b2c4.upp

Small letters; `-` stands only between the parts, `_` only inside one; at most MAX letters. The board is a name of boards.json, version and build id are
those of *IDN? of the build.
A library: reads and writes nothing; ValueError for a name outside the rule, such as that of a build of uncommitted sources."""
import re

RULE = re.compile(r"reowon-[a-z0-9_]+-[a-z0-9_]+-[0-9.]+-[0-9a-f]{9}\.[a-z]+")
MAX = 60


def file_name(board, kind, app_build, extension):
    """`app_build`: <version>+<build id>, as the app names itself."""
    name = f"reowon-{board}-{kind}-{app_build.replace('+', '-', 1)}.{extension}"
    if not RULE.fullmatch(name) or len(name) > MAX:
        raise ValueError(f"{name!r} is no name of the rule reowon-<board>-<kind>-<version>-<build id>.<extension> with at most {MAX} letters")
    return name


def update_name(board, app_build):
    """The update file of `board`."""
    return file_name(board, "update", app_build, "upp")


def starter_name(board, model, app_build):
    """The first start from the original firmware on a `model` (the name on its case) with `board`: the file holds the model tag, so each model has its own."""
    return file_name(board, "starter_" + model.lower(), app_build, "upp")


def elf_name(board, app_build):
    """The ELF of the app for `board`."""
    return file_name(board, "app", app_build, "elf")
