# The pause rule of the SPI serial trigger at beat level. Users: the reference model and the
# check of the SPI vector file in this directory.
SPI_PAUSE = 4               # an interval above this many clock periods is a pause
SPI_LONGEST = 1 << 20       # .. and one above this many beats


class SpiPause:
    """SPI: is a selected clock edge the first one after a pause? No counters, docs/developer/33-trigger.md,
    "Serial pattern trigger". stop(b) = a settings write with the restart beat b, edge(b) = an edge
    at beat b"""

    def __init__(self, b=0):
        self.stop(b)

    def stop(self, b):
        self.last, self.edge_seen, self.period, self.was_pause = b, False, None, False

    def edge(self, b):
        interval = b - self.last
        pause = interval > SPI_LONGEST or bool(self.period and interval > SPI_PAUSE * self.period)
        if self.edge_seen and (not pause or self.was_pause):   # not the time from a write
            self.period = interval
        self.last, self.edge_seen, self.was_pause = b, True, pause
        return pause
