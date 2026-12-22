# Register rows: front-end window 0x20-0x2F: sample interval, interleave, peak / hi-res / low-pass, per-lane ADC
# arithmetic.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting
PEAK_FIELDS = (("peak", 0, 1), ("hires_log2", 1, 4), ("acq_lp", 5, 3))   # row 0x23 write slices

ROWS = [
    Row(0x20, "sample_reload_lo", "W", 16,
        group="sample_div", apply="row", sinks=(setting("frontend", "sample_div", pos=0),),
        doc=("sample interval - 1 in 125 MHz clocks, 30 bits (the low word and bits 13:0 of the high word; the frontend reads `INTERVAL_BITS` = 30 bits, the top two stay unused): the MCU writes 2 x div - 1 for dual-channel PEAK, "
             "else max(div, 1) - 1 (`mcu/fpgamap/src/acq.rs`); the frontend only reloads its counter with it")),
    Row(0x21, "sample_reload_hi", "W", 16,
        group="sample_div", apply="row", sinks=(setting("frontend", "sample_div", pos=0, word=1),),
        doc=Follows(0x20)),
    Row(0x22, "interleave", "W", 1,
        apply="row", sinks=(setting("recorder", "interleave", pos=7), setting("frontend", "interleave", pos=1)),
        doc=("[0] single channel: at reload 0 (250 MSa/s) an element = (group a, group b) of one clock; at "
             "reload != 0 (map_rev 3) = group a at two consecutive interval ends (lane 0 = n, lane 1 = n + "
             "1), one element per 2 intervals")),
    Row(0x23, "peak", "W", 8,
        apply="row", fields=PEAK_FIELDS, sinks=(setting("recorder", "peak", pos=8), setting("frontend", "peak", pos=2)),
        doc=("[0] PEAK (min/max) acquisition; [4:1] hires_log2 = k (map_rev 9, caps [13] hires): outside PEAK each "
             "stored sample = (sum of the last 2^k corrected samples of its interval + 2^(k-1)) >> k (the window "
             "ends at the element's sample instant; interval < 2^k: the whole interval, same shift); packed "
             "SINGLE: lanes = group-a means of intervals n, n + 1; k is ignored in PEAK; trigger and stats see "
             "the plain samples for every k; the MCU writes k = min(floor(log2(interval in clocks)), 15) in HiRes "
             "and 0 otherwise: 2^k > interval is never written; write-only, reads 0; new field "
             "[4:1] (map_rev 9; before: [0] only, bits [4:1] ignored) and caps [13] hires (an image without it "
             "has no [4:1] function, the MCU never writes k > 0 there); [7:5] acq_lp = k 0..4 (caps [2] acq_lp; "
             "5..7 act as 4): k != 0 passes the corrected samples through two cascaded 2^k-sample "
             "boxcars, rounded, before the trigger tap and the element former (SINGLE: over the 250 MSa/s a/b "
             "sequence, DUAL: per channel), so trigger, stats and record see the filtered samples and shift by the "
             "same 8 clocks + 2^k - 1 samples; k = 0 = off (the unfiltered path); new field [7:5] "
             "(before: ignored)")),
    Row(0x24, "adc_ofs_a", "W", 8,
        signed=True, sinks=(setting("frontend", "adc_ofs_a", pos=5),),
        doc=("ADC offset per lane")),
    Row(0x25, "adc_ofs_b", "W", 8,
        signed=True, sinks=(setting("frontend", "adc_ofs_b", pos=6),),
        doc=Follows(0x24)),
    Row(0x26, "over_thr_a", "W", 10,
        signed=True, sinks=(setting("frontend", "over_thr_a", pos=7),),
        doc=("signed 10-bit clamp thresholds in the pad domain, precomputed by the MCU: over_thr = min(hi, "
             "127) - ofs, under_thr = max(lo, -128) - ofs")),
    Row(0x27, "over_thr_b", "W", 10,
        signed=True, sinks=(setting("frontend", "over_thr_b", pos=8),),
        doc=Follows(0x26)),
    Row(0x28, "under_thr_a", "W", 10,
        signed=True, sinks=(setting("frontend", "under_thr_a", pos=9),),
        doc=Follows(0x26)),
    Row(0x29, "under_thr_b", "W", 10,
        signed=True, sinks=(setting("frontend", "under_thr_b", pos=10),),
        doc=Follows(0x26)),
    Row(0x2A, "clamp_vals_a", "W", 16,
        sinks=(setting("frontend", "clamp_vals_a", pos=11),),
        doc=("{clip8(hi) [15:8], clip8(lo) [7:0]}: the FPGA outputs over_val when pad > over_thr, under_val "
             "when pad < under_thr, else pad + ofs (two compares per sample; `fpga/hds307s/frontend.py`)")),
    Row(0x2B, "clamp_vals_b", "W", 16,
        sinks=(setting("frontend", "clamp_vals_b", pos=12),),
        doc=Follows(0x2A)),
    Row(0x2C, "gain_a", "W", 12,
        signed=True, sinks=(setting("frontend", "gain_a", pos=13),),
        doc=("gain per lane")),
    Row(0x2D, "gain_b", "W", 12,
        signed=True, sinks=(setting("frontend", "gain_b", pos=14),),
        doc=Follows(0x2C)),
    Row(0x2E, "gnd_pos_a", "W", 8,
        signed=True, sinks=(setting("frontend", "gnd_pos_a", pos=15),),
        doc=("GND value per lane")),
    Row(0x2F, "gnd_pos_b", "W", 8,
        signed=True, sinks=(setting("frontend", "gnd_pos_b", pos=16),),
        doc=Follows(0x2E)),
]
