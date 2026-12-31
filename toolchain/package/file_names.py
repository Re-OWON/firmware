"""The name of a file of ours once it leaves the folder it was built in:

  reowon-<board>-<kind>-<version>-<build id>.<extension>      reowon-hds307s-update-0.1.3-6f3a1b2c4.upp
  an FPGA image: the seed of its place and route behind the build id      reowon-hds307s-fpga-0.1.3-6f3a1b2c4s6.bin

Small letters; `-` stands only between the parts (and in the kind `fpga-restore`), `_` only inside one; at most MAX letters. The board is a name of boards.json, version and build id are
those of *IDN? of the build.
A library: reads and writes nothing; ValueError for a name outside the rule, such as that of a build of uncommitted sources."""
import re

RULE = re.compile(r"reowon-[a-z0-9_]+-(?:[a-z0-9_]+|fpga-restore)-[0-9.]+-[0-9a-f]{9}(?:s[0-9]+)?\.[a-z]+")
MAX = 60
FPGA_KINDS = {"product": "fpga", "debug": "fpga_debug", "unit": "fpga_unit", "restore": "fpga-restore"}      # HDS_IMAGE of the image build -> kind


def file_name(board, kind, app_build, extension):
    """`app_build`: <version>+<build id>, as the app names itself."""
    name = f"reowon-{board}-{kind}-{app_build.replace('+', '-', 1)}.{extension}"
    if not RULE.fullmatch(name) or len(name) > MAX:
        raise ValueError(f"{name!r} is no name of the rule reowon-<board>-<kind>-<version>-<build id>[s<seed>].<extension> with at most {MAX} letters")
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


def fpga_name(board, image, version, commit, seed):
    """The FPGA image `image` (HDS_IMAGE) of `board`, built from `commit` (at least 9 digits) with the place and route seed `seed`."""
    if image not in FPGA_KINDS:
        raise ValueError(f"image {image!r} is none of {', '.join(FPGA_KINDS)}")
    return file_name(board, FPGA_KINDS[image], f"{version}+{commit[:9]}s{seed}", "bin")
