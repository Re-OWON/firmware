"""The rule of pll_post.py for the serial lanes of a converter: all lanes together must leave enough of
a lane bit for the delay search of the ADC. The search moves the clock against all lanes at once, so
it finds a shift common to all of them; a difference between two lanes costs width. The numbers are
those of the pad report (io.txt) and of the board (LANE_SEARCH in its clock_params.py)."""
from pad_only_clocks import windows


def judge(search, nets, mhz, report):
    """(lines, faults): search = LANE_SEARCH, nets = possible names of the bit clock, mhz = its rate"""
    found = {pad: window for (pad, net), window in windows(report).items() if net in nets}
    faults = ["lane %s (%s) has no input window on the bit clock in the pad report" % lane for lane in search.lanes if lane[1] not in found]
    lanes = [(port, *found[pad]) for port, pad in search.lanes if pad in found]
    faults += ["lane %s takes data at the edges %s, rise+fall expected" % lane[:2] for lane in lanes if lane[1] != "rise+fall"]
    if faults:
        return [], faults
    bit = 1000 / mhz / 2                     # both edges
    step = bit / search.steps
    late, early = max(lanes, key=lambda lane: lane[2]), max(lanes, key=lambda lane: lane[3])
    left = bit - late[2] - early[3]
    text = "%d lanes: setup %.3f (%s) + hold %.3f (%s) of a bit of %.3f ns leave %.3f ns for the ADC and the board = " \
        "%.1f steps of the delay search if its %d steps are one bit; limit %.3f ns = %d steps" % (
            len(lanes), late[2], late[0], early[3], early[0], bit, left, left / step, search.steps, search.good * step, search.good)
    return ([text], []) if left >= search.good * step else ([], [text])
