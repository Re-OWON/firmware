# Clock crossings of the HDS2202 board (row type: fpga/boards/crossing.py): those of ../hds2102_ls
# without the clock outputs to the ADC. The reset of the lane pads is in the domain `lane_pad`.
from ..crossing import CAPTURE_PLL, RESET_ONLY, Crossing
from ..hds2102_ls import crossings as base
from ..hds2102_ls.crossings import ANSWER_BITS, FOUND_BITS, GRAY_BITS, LANE_PORTS, PAD_CLOCKS, STORE_NS  # noqa: F401 (BOARD.crossings)


def _rows():
    for row in base.CROSSINGS:
        if row[:2] == ("core", "lane_word"):
            yield row._replace(resets=(CAPTURE_PLL,))
            yield Crossing("core", "lane_pad", RESET_ONLY, resets=LANE_PORTS)
        elif row.capture != "adc_out":
            yield row


# TODO: a row lane_pad to lane_word, setup within 4 ns and a hold check, once the capture block pairs
# two pad words into one; both clocks come from PLL0, and Crossing has no rule for that yet
CROSSINGS = tuple(_rows())
