# Register rows: the base rows (docs/developer/46-register-map.md, base ABI) and the status / events rows
# of the facade window 0x00-0x0F, plus the strobe-path rows 0x49 / 0x4A / 0xBE and the backlight
# row 0xAD. Every image answers the base rows, so this file and regtypes.py (Row,
# notes) are in fpga/common/. The rows of the scope are in fpga/scope/rows_*.py; scope/regmap_v3.py
# assembles both into the one table.
from common.regtypes import Row, See, event, own_read, setting, status, stream, IMAGE_ID_V3, MAP_REV, RELOAD_KEY_B, RELOAD_KEY

ROWS = [
    Row(0x01, "overlay_data", "T",
        base=True, sinks=(stream("compose"),),
        doc=("next overlay word at overlay_ptr, then pointer + 1 (wraps 19199 -> 0)")),
    Row(0x03, "overlay_ptr", "P", 15,
        base=True, sinks=(stream("compose"),),
        doc=("word address 0..19199 of the next overlay_data word, so the MCU can upload a changed "
             "band of the screen "
             "alone; a value > 19199 (bit 15 included) sets the event stream_overrun")),
    Row(0x04, "map_rev", "R",
        base=True, sinks=(own_read("facade"),),
        doc=("0x%04X = the revision of this table, [15:8] major, [7:0] minor; the history of the "
             "revisions is in the section "
             "Revision history") % MAP_REV),
    Row(0x05, "image_kind", "R",
        base=True, sinks=(own_read("facade"),),
        doc=("which image is loaded: [7:0] one value per kind, [15:8] the code of the board it was "
             "built for (section image_kind (0x05), status (0x0E), events (0x0F)); the firmware "
             "refuses an image with another kind value or another board code")),
    Row(0x06, "build", "R",
        base=True, sinks=(own_read("facade"),),
        doc=("first 4 hex digits of the git commit the image was built from")),
    Row(0x0E, "status", "R",
        sinks=(
            status("recorder", "stopped", lsb=0),
            status("recorder", "done_any", lsb=1),
            status("trigger", "trig_seen", lsb=2),
            status("readout", "take_ready", lsb=4),
            status("compose", "span_pending", lsb=6),
        ),
        doc=See("section image_kind (0x05), status (0x0E), events (0x0F): status")),
    Row(0x0F, "events", "E",
        sinks=(
            event("recorder", "record_done", lsb=0),
            event("readout", "record_ready", lsb=1),
            event("compose", "span_swap", lsb=2),
            event("facade", "fifo_underrun", lsb=3),
            event("compose", "stream_overrun", lsb=4),
        ),
        doc=See("section image_kind (0x05), status (0x0E), events (0x0F): events")),
    Row(0x49, "fpga_ready", "R",
        base=True, sinks=(own_read("pads"),), strobe=(1, None),
        doc=("bit 0 = 1 when the core has left its reset and both PLLs are locked, else 0 (0 at "
             "once when a lock is lost); answered on the strobe path (the firmware polls it at "
             "boot and after a reload, with a time limit)")),
    Row(0x4A, "pll_lock_lost", "R",
        base=True, sinks=(own_read("pads"),), strobe=(0, None),
        doc=("bit 0 = a PLL lock was lost after the release of the clock domains from reset (both "
             "PLLs had locked, clocks.py); "
             "stays 1 until the FPGA is loaded again. PLLs that never lock together "
             "do not set it (fpga_ready stays 0). Bits 1 to 4 = the clocks at the moment "
             "of the read: bit 1 = PLL3 is locked, bit 2 = PLL0 is locked, bit 3 = the core has "
             "left its reset (stays 1), bit 4 = the reference "
             "clock has run since the FPGA was loaded (stays 1). They say why fpga_ready reads 0 "
             "after its time limit. "
             "Bit 3 = 0 (never ready): bit 4 = 0: no reference clock; bit 1 = 0: PLL3 does not "
             "lock; bit 2 = 0: PLL0 does not lock; none of "
             "these: no core clock, or the locks are not steady; the first one that fits counts. "
             "Bit 3 = 1 (was ready) and bit 1 or 2 = 0: that PLL has no lock; with bit 0 = 0 the "
             "reference clock has stopped (table: docs/developer/43-top.md, section New inside). "
             "Answered on the strobe path; an image without this row reads 0, an image without "
             "bits 1 to 4 reads 0 there also while fpga_ready reads 1")),
    Row(0xAD, "backlight", "W",
        base=True, sinks=(setting("fectl", "backlight"),),
        doc=("backlight PWM duty: high for this many of the 1001 ticks of a period (10.4 kHz); 0 = off, "
             "1000 = the most the firmware writes, 1001 or more = always on")),
    Row(0xBE, "image_id", "R",
        base=True, sinks=(own_read("pads"),), strobe=(IMAGE_ID_V3, RELOAD_KEY),
        doc=("reads 0x%04X; writing key 0x%04X twice, then 0, reboots the FPGA into slot A, key "
             "0x%04X -> slot B "
             "(console `RELOAD B`): a key selects its slot, the key of the selected slot fires, "
             "any other value releases; "
             "while the trigger runs, a key of the other slot only releases it (multiboot, "
             "docs/43, docs/18)") % (IMAGE_ID_V3, RELOAD_KEY, RELOAD_KEY_B)),
]
