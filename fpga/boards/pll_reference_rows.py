# Row types of the PLL comparison: which reference image a board's PLLs are compared with, and every
# difference that is meant (pll_reference.py of the board package). common/flow/pll_ref_cmp.py judges
# them: a difference without a row fails, and so does a row without its difference. A term is written
# "-term" where only the reference has it and "+term" where only our design has it. Standard library
# only.
from typing import NamedTuple


class OffOutput(NamedTuple):
    """an output that runs in the reference and is off in our design (`PLL_NETS`: None). Off =
    divider 1, phase 1, not enabled, as the vendor tool writes an unused output"""
    output: int
    fields: tuple                        # bits of "phase" and "divider - 1" that only the reference sets
    bits: tuple                          # raw record bits that differ


class Setting(NamedTuple):
    """a setting with another value on purpose"""
    terms: tuple
    bits: tuple
    reason: str


class PinForm(NamedTuple):
    """an input pin that is driven in another way: the driver forms of pll_run.pin_forms"""
    ours: str
    reference: str
    reason: str


class PadInput(NamedTuple):
    """the reference input where our design takes the clock from a pad. The raw bits of the select
    depend on the placed site and are derived from designs of the vendor tool with the same pad,
    <design>_<site>: the one at our site against the one at the site of the reference image, where
    the vendor tool has to take the input of the reference image"""
    design: str                          # the pad directly
    terms: dict                          # term -> reason, at every site
    site_terms: dict                     # site -> {term -> reason} on top; the design there has the term
    buffered_design: str | None = None   # the pad behind a global clock buffer (pll_run: pad-T7 arm)
    buffered_terms: dict = {}            # term -> reason, instead of the two above


class ImageFile(NamedTuple):
    """a reference image, not published"""
    path: str                            # from hds307s/
    sha256: str


class ReferencePll(NamedTuple):
    site: str                            # of this PLL in the reference image
    pad_input: PadInput | None = None    # None: the reference input is the same on both sides
    compare_design: bool = False         # the tiles and pins too are those of the vendor tool's design
    off: tuple = ()                      # OffOutput rows
    settings: tuple = ()                 # Setting rows
    pins: dict = {}                      # pin -> PinForm
    image: ImageFile | None = None       # None: the image of the PllReference


class PllReference(NamedTuple):
    image: str                           # path from hds307s/, not published
    sha256: str
    plls: dict                           # cell name -> ReferencePll
