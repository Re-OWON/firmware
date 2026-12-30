# Pads of a chip with an LVDS converter link (docs/developer/50-lvds-board.md, sections 1 to 3):
# instead of the parallel ADC data pads the 16 lanes with 4 samples per word clock, the clock outputs
# to the ADC on `adc_out` if the board has them (LVDS_OUTPUTS of its pins.py), and the lines of the
# link and its set-up buses. Everything else is pads.py.
from amaranth.hdl import Cat, ClockSignal, Instance, Signal
from amaranth.lib.wiring import In, Out

from boards import BOARD
from .lvds_capture import SAMPLES, WORD
from .pads import Pads

board_pins = BOARD.board_pins
converter_pads = BOARD.converter_pads
CLOCK_OUTPUTS = BOARD.pins.LVDS_OUTPUTS
LANE_CLOCK = BOARD.clock_params.LANE_PAD_DOMAIN          # the word clock of the lane pads


class LinkPads(Pads):
    def converter_members(self):
        return {
            # LANE_CLOCK: lane n in bits 4n+3:4n, bit 4n first in time
            "lanes": Out(WORD),
            "link_reset": In(1),                         # core: 1 holds the lane registers in reset
            # core, a register: 1 holds the clock outputs to the ADC low
            **({"adc_clock_off": In(1)} if CLOCK_OUTPUTS else {}),
            # core: the lines of the link, link.py port -> pins
            **{field: In(len(pins)) for field, pins in board_pins.LINK_PINS.items()},
        }

    def locks_of_ready(self):
        # PLL3 alone: PLL0 has no clock before the ADC side runs, and an image without it still
        # answers the bus
        return self.lock[:1]

    def add_adc(self, m):
        lanes = []
        for pin, inst in converter_pads.LANES:
            q = Signal(SAMPLES, name=pin + "_q")
            m.submodules[inst] = Instance(
                "EG_LOGIC_IDDRx2", p_ASYNCRST="ENABLE", i_sclk=ClockSignal("lane_fast"), i_pclk=ClockSignal(LANE_CLOCK),
                i_d=self.pins[pin], i_rst=self.link_reset, **{"o_q%d" % k: q[k] for k in range(SAMPLES)})
            lanes.append(q)
        m.d.comb += self.lanes.eq(Cat(lanes))
        # one clock period per `adc_out` period. The clock stops by the reset of the pad registers,
        # which needs no edge of `adc_out`: a flip-flop there would have 2 ns to settle. The first
        # and the last pulse may be short (docs/developer/50-lvds-board.md, section 2)
        for pin in CLOCK_OUTPUTS:
            self.oddr(m, converter_pads.CLOCK_PADS[pin], pin, "adc_out", 1, 0, rst=self.adc_clock_off)
        for field, pins in board_pins.LINK_PINS.items():
            m.d.comb += [self.pins[pin].eq(getattr(self, field)[k]) for k, pin in enumerate(pins)]
