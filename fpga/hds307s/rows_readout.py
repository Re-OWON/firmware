# Register rows: read-out window 0x50-0x5F: window, take / release, segment time, FIFO.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, command

ROWS = [
    Row(0x50, "win_offset", "W",
        sinks=(setting("readout", "win_offset"),),
        doc=("first window sample minus trigger sample, in samples per channel, two's complement, "
             "modulo the ring. "
             "Trigger sample = take_ref (DUAL), 2 x take_ref + lane (SINGLE), 2 x take_ref (PEAK). "
             "The rows win_offset, zip_m1 and "
             "win_words are copied at a take and at a re-window (docs/developer/47-record-contract.md, "
             "section Window and FIFO)")),
    Row(0x51, "zip_m1", "W",
        sinks=(setting("readout", "zip_m1"),),
        doc=("0: samples as they are; else each group of zip_m1 + 1 samples gives its maximum, "
             "then its minimum")),
    Row(0x52, "win_words", "W",
        sinks=(setting("readout", "win_words"),),
        doc=("window length in FIFO words, 1 .. 32768. Used for take_ready only, which waits for "
             "min(win_words, 1000) "
             "words; the fetch goes on round the ring")),
    Row(0x53, "seg_sel", "W",
        sinks=(setting("recorder", "seg_sel"),),
        doc=("ring of a held sequence: the ring that a take gets (it waits while seg_sel >= "
             "seg_count), and the ring of "
             "the time in seg_time_lo, seg_time_mid and seg_time_hi")),
    Row(0x54, "seg_time_lo", "R",
        sinks=(status("recorder", "seg_time"),),
        doc=("40 bits in core clocks (8 ns): trigger of ring 0 to trigger of ring seg_sel; 0 while "
             "seg_sel >= seg_count. "
             "All three rows show the moment of the last write of seg_sel: write seg_sel (the same "
             "value, too), then read. "
             "No take is needed")),
    Row(0x55, "seg_time_mid", "R",
        sinks=(status("recorder", "seg_time"),),
        doc=Follows(0x54)),
    Row(0x56, "seg_time_hi", "R", 8,
        sinks=(status("recorder", "seg_time"),),
        doc=Follows(0x54)),
    Row(0x58, "cmd_take", "S",
        sinks=(command("readout"),),
        doc=("give the ring back, if one is taken, and take a record: with roll the one in flight, "
             "else the next or the unread "
             "one, in a hold the newest (sequence: ring seg_sel). It waits until there is one; "
             "take_ready then rises")),
    Row(0x59, "cmd_release", "S",
        sinks=(command("readout"),),
        doc=("give the ring back or withdraw the take; take_ready 0, FIFO empty")),
    Row(0x5A, "take_len", "R",
        sinks=(status("readout", "take_len"),),
        doc=("elements of the taken record, 1 .. 32768. take_len, take_start and take_ref are "
             "valid from take_ready on and keep "
             "their values until the next record is granted; for a roll record they are the "
             "snapshot of the grant")),
    Row(0x5B, "cmd_rewindow", "S",
        sinks=(command("readout"),),
        doc=("place the window again on the taken record with win_offset, zip_m1 and win_words as "
             "they are now: take_ready falls, the FIFO "
             "is emptied, take_ready rises. Without a taken record: nothing")),
    Row(0x5C, "take_start", "R",
        sinks=(status("readout", "take_start"),),
        doc=("position of the oldest element in the ring")),
    Row(0x5D, "take_ref", "R",
        sinks=(status("readout", "take_ref", lsb=0), status("readout", "take_triggered", lsb=15)),
        doc=("[14:0] position of the trigger element in the ring; without a trigger the position "
             "after the newest element. "
             "[15] take_triggered")),
    Row(0x5E, "record_fifo", "Q",
        doc=("window words, oldest first, low byte first: (CH1, CH2), SINGLE (sample n, sample n + "
             "1); with zip (maximum CH1, "
             "maximum CH2), then (minimum CH1, minimum CH2), SINGLE (maximum, minimum). A read of "
             "the empty FIFO sets "
             "the event fifo_underrun")),
]
