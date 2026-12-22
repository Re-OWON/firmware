# Register rows: base ABI rows (docs/46 section 1) and the status / events rows of the facade window 0x00-0x0F, plus
# the strobe-path rows 0x49 / 0x4A / 0xBE and the backlight row 0xAD. Every image answers the base rows.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, See, own_read, setting, status, stream, IMAGE_ID_V3, MAP_REV, RELOAD_KEY_B, RELOAD_KEY

ROWS = [
    Row(0x01, "overlay_data", "T", 16,
        base=True, sinks=(stream("compose"),),
        doc=("next overlay word at overlay_ptr, then pointer + 1 (wraps 19199 -> 0)")),
    Row(0x03, "overlay_ptr", "P", 15,
        base=True, sinks=(stream("compose"),),
        doc=("word address 0..19199 of the next 0x01 word, so the MCU can upload a changed band of the screen "
             "alone; values > 19199 are outside the contract")),
    Row(0x04, "map_rev", "R", 16,
        base=True, sinks=(own_read("facade"),),
        doc=("0x%04X = the revision of this table, [15:8] major, [7:0] minor; the history of the revisions is in the section "
             "Revision history") % MAP_REV),
    Row(0x05, "caps", "R", 16,
        base=True, sinks=(own_read("facade"),),
        doc=("one bit per optional block / row group (§3) + [15] test flag; the image values are in the §3 table "
             "(computed from IMAGE_CAPS + TEST_FLAG_CAPS)")),
    Row(0x06, "build", "R", 16,
        base=True, sinks=(own_read("facade"),),
        doc=("first 4 hex digits of the git commit the image was built from")),
    Row(0x0E, "status", "R", 16,
        sinks=(
            status("recorder", "stopped", pos=0, width=1),
            status("recorder", "done_any", pos=0, lsb=1, width=1),
            status("trigger", "trig_wait", pos=1, lsb=2, width=2),
            status("readout", "take_ready", pos=2, lsb=4, width=1),
            status("compose", "span_pending", pos=3, lsb=6, width=1),
            own_read("facade"),
        ),
        doc=See("§3 status")),
    Row(0x0F, "events", "E", 16,
        doc=See("§3 events")),
    Row(0x49, "fpga_ready", "R", 16,
        base=True, sinks=(own_read("pads"),), strobe=(1, None),
        doc=("bit 0 = both PLLs are locked, else 0; answered on the strobe path (the firmware polls it at boot and after a reload, with a time limit)")),
    Row(0x4A, "pll_lock_lost", "R", 16,
        base=True, sinks=(own_read("pads"),), strobe=(0, None),
        doc=("bit 0 = a PLL lock was lost since the start of PLL0 (clocks.py); stays 1 until the FPGA is loaded again; "
             "also 1 when PLL0 was started by the time limit because PLL3 never reported lock. A PLL0 that never locks "
             "does not set it (0x49 stays 0). Answered on the strobe path; an image without this row reads 0")),
    Row(0xAD, "backlight", "W", 16,
        base=True, sinks=(setting("fectl", "backlight", pos=7),),
        doc=("backlight PWM duty")),
    Row(0xBE, "image_id", "R", 16,
        base=True, sinks=(own_read("pads"),), strobe=(IMAGE_ID_V3, RELOAD_KEY),
        doc=("reads 0x%04X; writing key 0x%04X twice, then 0, reboots the FPGA into slot A, key 0x%04X -> slot B "
             "(console `RELOAD B`): a key selects its slot, the key of the selected slot fires, any other value releases; "
             "while the trigger runs, a key of the other slot only releases it (multiboot, docs/43, docs/18)") % (IMAGE_ID_V3, RELOAD_KEY, RELOAD_KEY_B)),
]
