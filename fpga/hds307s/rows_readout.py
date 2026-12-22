# Register rows: read-out window 0x50-0x5F: take window, take / release, segment table, FIFOs.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, status, stream, command

ROWS = [
    Row(0x50, "win_start", "W", 16,
        sinks=(setting("readout", "win_start", pos=0),),
        doc=("take window: first element = (sample domain ? 2 x end : end) - depth + win_start; zip ratio; "
             "length in points. The FPGA adds no display offset: the MCU sends the final first sample "
             "(`mcu/fpgamap/src/window.rs`: the trigger sample `Acq::trig_sample` at column 150)")),
    Row(0x51, "zip", "W", 16,
        sinks=(setting("readout", "zip", pos=1),),
        doc=Follows(0x50)),
    Row(0x52, "win_len", "W", 16,
        sinks=(setting("readout", "win_len", pos=2),),
        doc=Follows(0x50)),
    Row(0x53, "seg_sel", "W", 4,
        sinks=(setting("readout", "seg_sel", pos=6),),
        doc=("segment mode (0x1B >= 1): a hold take (0x58) reads segment seg_sel (none while seg_sel >= 0x1C), "
             "a run-mode take the newest finished segment (0x1C - 1); 0x54-0x56 = the core clocks (8 ns) from "
             "segment 0's trigger to segment seg_sel's trigger (segment 0 = 0), 0 while seg_sel >= 0x1C; read "
             "directly, no take; 40 bits = 0x56 [7:0], 0x55, 0x54 (wraps after 2^40 x 8 ns = 2 h 26 min); "
             "the MCU resets seg_sel to the newest segment at every start, resume and stop "
             "(`mcu/fpgamap/src/start.rs`)")),
    Row(0x54, "seg_time_lo", "R", 16,
        sinks=(status("readout", "seg_time", pos=6, width=40),),
        doc=Follows(0x53)),
    Row(0x55, "seg_time_mid", "R", 16,
        sinks=(status("readout", "seg_time", pos=6, word=1, width=40),),
        doc=Follows(0x53)),
    Row(0x56, "seg_time_hi", "R", 8,
        sinks=(status("readout", "seg_time", pos=6, word=2, width=40),),
        doc=Follows(0x53)),
    Row(0x58, "cmd_take", "S", 16,
        sinks=(command("readout"),),
        doc=("take a record for the host / release it")),
    Row(0x59, "cmd_release", "S", 16,
        sinks=(command("readout"),),
        doc=Follows(0x58)),
    Row(0x5A, "take_len", "R", 16,
        sinks=(status("readout", "take_len", pos=4, width=16),),
        doc=("element count of the taken record at the take (a FILLING roll or hold take: its length so far), "
             "saturated at 0xFFFF; valid from take ready (status [4]) to the next take. The MCU masks the "
             "window points before it. In SINGLE / PEAK the valid samples are 2 x take_len: a full "
             "65536-sample record (0x1A = 0) reads 32768, and no record of the 64 KB store reaches the "
             "saturation (at most 32768 elements). A DONE record holds more than 0x1A elements (the ring "
             "keeps the pre-trigger fill up to the arm, the wait for the trigger and the post part; boot "
             "cosim: 4116 / 4160 at 0x1A = 4000). After a record start take_len stays 0 until its 36th "
             "element (SKIP = 35 dropped old-setting elements, docs/34 §2; 7.2 ms at 50 ms/div roll). A deep "
             "record cut by a stop request: the elements written")),
    Row(0x5B, "cmd_rewindow", "S", 16,
        sinks=(command("readout"),),
        doc=("re-window: with the host take's record claimed (after 0x58 ready, before 0x59), place the "
             "window rows 0x50-0x52 as now written on that same record and refill the FIFOs (status [4] "
             "drops, then rises again); no new take and no mark, so a run-mode reader reads one record per "
             "claim (a second 0x58 waits for a record finished after the first one's release, docs/35 "
             "'request'). Without a claim: nothing")),
    Row(0x5C, "take_short", "R", 16,
        sinks=(status("readout", "take_short", pos=5, width=16),),
        doc=("elements between the last written element and the nominal end (trigger + post) of the taken "
             "record: a deep record cut by a stop request with its trigger got, else 0 (0 for every complete "
             "record); saturated at 0xFFFF; valid as take_len. The window is placed from the nominal end "
             "(start + take_len + take_short), so the trigger stays at `Acq::trig_sample`; the MCU masks the "
             "window points after the written part (take_short) and before it (take_len, "
             "`mcu/fpgamap/src/window.rs` cut_mask)")),
    Row(0x5E, "fifo_a", "Q", 16,
        doc=("read stream per lane, read k returns element k; an underrun sets event [3]")),
    Row(0x5F, "fifo_b", "Q", 16,
        doc=Follows(0x5E)),
]
