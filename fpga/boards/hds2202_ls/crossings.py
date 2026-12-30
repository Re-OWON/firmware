# Clock crossings of the HDS2202 board (row type: fpga/boards/crossing.py): those of ../hds2102_ls
# without the clock outputs to the ADC. The reset of the lane pads is in the domain `lane_pad`.
from ..crossing import CAPTURE_PLL, EDGE_BETWEEN, FALLING_EDGE, RESET_ONLY, Crossing
from ..hds2102_ls import crossings as base
from ..hds2102_ls.crossings import ANSWER_BITS, FOUND_BITS, GRAY_BITS, LANE_PORTS, PAD_CLOCKS, STORE_NS  # noqa: F401 (BOARD.crossings)


def _rows():
    for row in base.CROSSINGS:
        if row[:2] == ("core", "lane_word"):
            yield row._replace(resets=(CAPTURE_PLL,))
            yield Crossing("core", "lane_pad", RESET_ONLY, resets=LANE_PORTS)
        elif row.capture != "adc_out":
            yield row


# The pad words (fpga/scope/lvds_capture.py) go from the 250 MHz clock of the lane pads into the word
# clock without a synchronizer: both clocks are outputs of PLL0. 128 bits of `pair`, and back the one
# bit `word_turn` that tells which edge of `lane_pad` lies between two of `lane_word`
CROSSINGS = tuple(_rows()) + (Crossing("lane_pad", "lane_word", EDGE_BETWEEN, paths=128),
                              Crossing("lane_word", "lane_pad", FALLING_EDGE, paths=1))
