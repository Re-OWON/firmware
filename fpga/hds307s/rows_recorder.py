# Register rows: recorder window 0x10-0x1F: record commands, run / roll / stop, lengths, store
# layout. Assembled with the other row files by
# regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, command

ROWS = [
    Row(0x10, "cmd_arm", "S",
        apply="any", sinks=(command("recorder"), command("readout"),),
        doc=("restart (a record-start event: the settings that wait with apply row take effect in "
             "its clock): a record in flight is dropped, also a roll record; with run 0 no new one "
             "starts. Ends "
             "the read-out: take_ready 0, a waiting take is withdrawn")),
    Row(0x12, "run", "W",
        apply="rise", sinks=(setting("recorder", "run"),),
        doc=("[0] 1 run, 0 hold (level only; the rising edge 0 -> 1 is a record-start event)")),
    Row(0x13, "roll", "W",
        apply="row", sinks=(setting("recorder", "roll"), setting("readout", "roll"), setting("xy", "roll")),
        doc=("[0] 1 = roll: one endless record without a trigger; a take then gets a snapshot of "
             "it (APPLY row)")),
    Row(0x14, "stop_req", "W",
        apply="fall", sinks=(setting("recorder", "stop_req"),),
        doc=("[0] 1 = stop request (RUN/STOP key), 0 = release (APPLY event on 1 -> 0). What "
             "happens to the record in "
             "flight: docs/developer/47-record-contract.md, section Slot manager")),
    Row(0x15, "cmd_run_hold", "S",
        sinks=(command("readout"),),
        doc=("run / hold event; the firmware writes `run`, then this strobe. Ends the read-out: "
             "take_ready 0, a waiting "
             "take is withdrawn; read on after a new take")),
    Row(0x16, "pre", "W",
        apply="row", sinks=(setting("recorder", "pre"),),
        doc=("elements wanted before the trigger element, exact (SINGLE and PEAK: elements, not "
             "samples)")),
    Row(0x18, "post", "W",
        apply="row", sinks=(setting("recorder", "post"),),
        doc=("elements after the trigger element, exact; from the trigger latency up to elements "
             "of a ring - 1")),
    Row(0x1A, "sequence", "W",
        apply="row", sinks=(setting("recorder", "sequence"),),
        doc=("[0] 1 = fill the 2^n rings once, then hold; 0 = go round. With n = 1 .. 4")),
    Row(0x1B, "ring_log2", "W",
        apply="row", sinks=(setting("recorder", "n"),),
        doc=("n = 0 .. 4: the store is 2^n rings of 65536 >> n bytes. 0 = deep, 1 = normal, 1 .. 4 "
             "with sequence, roll 0 or 1")),
    Row(0x1C, "seg_count", "R", 5,
        sinks=(status("recorder", "seg_count"),),
        doc=("finished rings of the sequence, 0 .. 16; a stop request keeps it")),
]
