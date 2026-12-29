# Rows of the trigger reference model for the level qualifier of the edge type
# (docs/developer/33-trigger.md, "Level qualifier"): both source channels, both
# slopes, both wanted levels, the level steady and changing next to the edge.
# The expected events are written down, not computed.
# One source edge per case, at QUAL_EDGE of its QUAL_CASE beats: the levels of the other channel
# (from this beat on, level; positive = towards the wanted level, its thresholds are +-30) and
# whether the edge fires.
QUAL_CASE, QUAL_EDGE = 24, 12
QUAL_CASES = [
    ([(0, 60)], True),                  # the wanted level
    ([(0, -60)], False),                # the other one
    ([(0, -60), (11, 60)], True),       # comes 1 beat before, with and 1 beat after the edge
    ([(0, -60), (12, 60)], True),
    ([(0, -60), (13, 60)], False),
    ([(0, 60), (11, -60)], False),      # goes 1 beat before, with and 1 beat after the edge
    ([(0, 60), (12, -60)], False),
    ([(0, 60), (13, -60)], True),
    ([(0, 60), (6, 0)], True),          # between the thresholds: the last level counts
    ([(0, -60), (6, 0)], False),
    ([(0, -60), (6, 30)], True),        # at the threshold, one code short of it
    ([(0, -60), (6, 29)], False)]


def qual_rows(literal, runs):
    """literal: appends a row to a list, runs: levels from (level, beats) pairs"""
    out = []

    def pairs(src, source, other):
        return [(o, x) if src else (x, o) for x, o in zip(source, other)]

    for src in (0, 1):
        levels = dict(hi1=30, lo1=-30) if src else dict(hi2=30, lo2=-30)
        for fall in (0, 1):
            sg = -1 if fall else 1
            idle, active = -60 * sg, 60 * sg
            source = runs((idle, QUAL_EDGE), (active, 6), (idle, QUAL_CASE - QUAL_EDGE - 6))
            for low in (0, 1):
                sense = -1 if low else 1
                body, events = [], []
                for n, (steps, fires) in enumerate(QUAL_CASES):
                    other = [[v for b, v in steps if b <= k][-1] * sense for k in range(QUAL_CASE)]
                    body += pairs(src, source, other)
                    events += [(n * QUAL_CASE + QUAL_EDGE, 0)] if fires else []
                label = "qualifier source %d fall %d low %d" % (src, fall, low)
                literal(out, label=label, body=body, expect=events, source=src, slope=fall,
                        qual_on=1, qual_low=low, **levels)
    # without effect: switched off, for another type (pulse longer than 2 clocks, ends at beat 12)
    # and in SINGLE
    edge = runs((-60, 8), (60, 4), (-60, 8))
    for low in (0, 1):
        body = pairs(0, edge, [60 if low else -60] * len(edge))
        literal(out, label="qualifier off, low %d" % low, body=body, expect=[(8, 0)],
                qual_on=0, qual_low=low)
        literal(out, label="qualifier, pulse, low %d" % low, body=body, expect=[(12, 0)],
                type=1, time=2, qual_on=1, qual_low=low)
    body = runs(((-60, -60), 8), ((-60, 60), 1), ((60, 60), 4), ((-60, -60), 6))
    literal(out, label="qualifier, SINGLE", body=body, expect=[(8, 1)], single=1,
            qual_on=1, qual_low=1)
    return out
