# Register rows: recorder window 0x10-0x1F: record commands, run / scan / stop, pre / post trigger length, depth,
# segments.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, command

ROWS = [
    Row(0x10, "cmd_arm", "S", 16,
        apply="any", sinks=(command("recorder"), command("readout"),),
        doc=("start a record (APPLY event, §0). Always restarts the record, also a filling roll record; in "
             "hold (run 0) it starts nothing. No record start in the restart clock nor while a deep-memory "
             "mode change is pending. Ends the read-out: take_ready 0, a waiting take cancelled; read on "
             "after a new take")),
    Row(0x12, "run", "W", 1,
        apply="rise", sinks=(setting("recorder", "run", pos=0), setting("readout", "run", pos=3)),
        doc=("[0] 1 run, 0 hold (level only; APPLY event on 0 -> 1)")),
    Row(0x13, "scan", "W", 1,
        apply="row", sinks=(
            setting("recorder", "scan", pos=1),
            setting("readout", "scan", pos=5),
            setting("xy", "scan", pos=7),
        ),
        doc=("[0] roll / scan mode (APPLY row); a take then gets the FILLING record, whose window points "
             "before take_len (0x5A) are not record data")),
    Row(0x14, "stop_req", "W", 1,
        apply="fall", sinks=(setting("recorder", "stop_req", pos=2),),
        doc=("[0] 1 = stop request (RUN/STOP key), 0 = release (APPLY event on 1 -> 0). A deep record (one "
             "store) in flight ends at the request as DONE as far as written (take_short 0x5C; none written "
             "yet: no record), status [0] stopped <= 16 clocks later (map_rev 5); a slot record without its "
             "trigger is dropped (AUTO: ends), a triggered one finishes; a scan record freezes")),
    Row(0x15, "cmd_run_hold", "S", 16,
        sinks=(command("recorder"), command("readout"),),
        doc=("run / hold event; the firmware writes `run`, then this strobe. The readout holds while run = 0 "
             "or a finished SINGLE record is held. Ends the read-out: take_ready 0, a waiting take cancelled; "
             "read on after a new take")),
    Row(0x16, "pre_len_lo", "W", 16,
        group="pre_len", apply="row", sinks=(setting("recorder", "pre_len", pos=3),),
        doc=("32-bit pre-trigger length (COMMIT group). MCU: N/2 + 15 + split (H-POS-RANGE D2, `Acq::split`: "
             "0 inside the window's pan range, the h-pos excess beyond it)")),
    Row(0x17, "pre_len_hi", "W", 16,
        group="pre_len", apply="row", sinks=(setting("recorder", "pre_len", pos=3, word=1),),
        doc=Follows(0x16)),
    Row(0x18, "post_len_lo", "W", 16,
        group="post_len", apply="row", sinks=(setting("recorder", "post_len", pos=4),),
        doc=("32-bit post-trigger length (COMMIT group). MCU: N/2 + 17 - split; pre_len + post_len = N + 32 "
             "always, post_len >= 0 (split within `Acq::split_bounds`)")),
    Row(0x19, "post_len_hi", "W", 16,
        group="post_len", apply="row", sinks=(setting("recorder", "post_len", pos=4, word=1),),
        doc=Follows(0x18)),
    Row(0x1A, "depth", "W", 16,
        apply="row", sinks=(setting("recorder", "depth", pos=5), setting("readout", "depth", pos=4)),
        doc=("record depth (elements; SINGLE / PEAK: samples). The record is deep (one record over the whole "
             "store) only when it does not fit one 32 KB slot: DUAL > 16384 elements, SINGLE > 32768 samples, "
             "PEAK > 16384 samples (map_rev 6; an exact fit is a slot record). 0 in SINGLE or PEAK = 65536 "
             "samples = deep (map_rev 3); 0 in DUAL is not deep")),
    # segmented memory (S4-6 D1/D4, map_rev 8): no caps name (an APPLY row is never caps-gated, check()); caps [7]
    # segments only announces it
    Row(0x1B, "seg_log2", "W", 3,
        apply="row", sinks=(setting("recorder", "seg_log2", pos=11),),
        doc=("segments n (2^n records, values > 4 = 4; 0 = off): with n >= 1 and neither roll (0x13) nor a deep "
             "record (0x1A), a record start fills segments 0 .. 2^n - 1 in order, each a normal triggered record "
             "of 65536 >> n store bytes at byte k x (65536 >> n); after the last, status [0] stopped = 1 until "
             "the next record start. A stop request (0x14) abandons the segment in flight, the finished ones "
             "stay (0x1C keeps its count). Latched at the record start like the other record settings (APPLY); "
             "the MCU writes the effective n (`mcu/scope-core/src/acq.rs` `seg_log2_of`: the segment must hold "
             "the whole record; 0 for deep, 64K and roll)")),
    Row(0x1C, "seg_count", "R", 5,
        sinks=(status("recorder", "seg_count", pos=1, width=5),),
        doc=("finished segments of the current sequence (0..16); 0 after a record start and outside segment "
             "mode; a stop request keeps it (the abandoned segment in flight does not count); the entries "
             "0 .. 0x1C - 1 of the 16-deep segment table are valid, the hold take and 0x54-0x56 refuse "
             "seg_sel >= 0x1C")),
]
