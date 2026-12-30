# Pad sites of the ADC and DAC interface: the lanes of ../hds2102_ls; the generator clock is the only
# clock that leaves the chip.
from ..hds2102_ls import converter_pads as base

LANES = base.LANES
CLOCK_PADS = {"dac_clk": base.CLOCK_PADS["dac_clk"]}
