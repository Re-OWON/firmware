"""The rule of pll_post.py for the serial lanes of a converter: all lanes together must leave enough of
a lane bit for the delay search of the ADC. The search moves the clock against all lanes at once, so
it finds a shift common to all of them; a difference between two lanes costs width. The numbers are
those of the pad report (lines IOREG EDGES of io.txt) and of the board (LANE_SEARCH in its
clock_params.py)."""
from pad_only_clocks import edge_windows, windows


def missing(lanes, inputs, edges, voids):
    """what the pad report does not say about the lanes"""
    faults = []
    for port, pad in lanes:
        if pad not in inputs:
            faults.append("lane %s (%s) has no input window on the bit clock in the pad report" % (port, pad))
        elif inputs[pad][0] != "rise+fall":
            faults.append("lane %s takes data at the edges %s, rise+fall expected" % (port, inputs[pad][0]))
        elif pad in voids:
            faults.append("lane %s: IOREG EDGES VOID: %s" % (port, voids[pad]))
        elif pad not in edges:
            faults.append("lane %s (%s) has no line IOREG EDGES in the pad report: the prjeagle of this run does not print it" % (port, pad))
    return faults


def judge(search, nets, mhz, report):
    """(lines, faults): search = LANE_SEARCH, nets = possible names of the bit clock, mhz = its rate"""
    inputs, edges, voids = ({pad: value for (pad, net), value in found.items() if net in nets}
                            for found in (windows(report), *edge_windows(report)))
    faults = missing(search.lanes, inputs, edges, voids)
    if faults:
        return [], faults
    lanes = [(port, *edges[pad]) for port, pad in search.lanes]
    shared = {lane[3:] for lane in lanes}
    if len(shared) > 1:
        return [], ["the lanes do not share one clock route: " + ", ".join("%s: band %.3f in %s" % s for s in sorted(shared))]
    bit = 1000 / mhz / 2                     # both edges
    step = bit / search.steps
    late, early = max(lanes, key=lambda lane: lane[1]), max(lanes, key=lambda lane: lane[2])
    # both windows hold the band of the shared clock pieces; one wire has one delay for all lanes
    band = late[4]
    used = late[1] + early[2] - band
    left = bit - used
    text = "%d lanes: setup %.3f (%s) + hold %.3f (%s) - shared clock band %.3f = %.3f of a bit of %.3f ns leave %.3f ns for the " \
        "ADC and the board = %.1f steps of the delay search if its %d steps are one bit; limit %.3f ns = %d steps" % (
            len(lanes), late[1], late[0], early[2], early[0], band, used, bit, left, left / step, search.steps,
            search.good * step, search.good)
    return ([text], []) if left >= search.good * step else ([], [text])
