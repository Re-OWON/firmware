# Register rows: generator window 0x80-0x8F, commands 0xA8 / 0xA9, ramp 0xAA-0xAC and 0xAE.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, stream, command

ROWS = [
    Row(0x80, "gen_on", "W",
        sinks=(setting("gen", "gen_on"),),
        doc=("generator on, output relay (1 = connected, power-up 0 = off), band PWMs (docs/42)")),
    Row(0x81, "gen_output", "W",
        sinks=(setting("gen", "gen_output"),),
        doc=Follows(0x80)),
    Row(0x82, "gen_band_word", "W",
        sinks=(setting("gen", "gen_band_word"),),
        doc=Follows(0x80)),
    Row(0x83, "gen_band_ref", "W",
        sinks=(setting("gen", "gen_band_ref"),),
        doc=Follows(0x80)),
    Row(0x84, "gen_phase_lo", "W",
        sinks=(setting("gen", "gen_phase"),),
        doc=("40-bit phase step per DAC clock, hi = [7:0]; the apply command takes the three words "
             "together; the MCU writes f x "
             "2^40 / 125 MHz (step 114 uHz); table index = top 13 bits (`fpga/hds307s/gen_core.py` "
             "PHASE_BITS)")),
    Row(0x85, "gen_phase_mid", "W",
        sinks=(setting("gen", "gen_phase"),),
        doc=Follows(0x84)),
    Row(0x86, "gen_phase_hi", "W",
        sinks=(setting("gen", "gen_phase"),),
        doc=Follows(0x84)),
    Row(0x87, "gen_mode", "W",
        packed="GenModeRow", sinks=(setting("gen", "gen_mode"),),
        doc=("generator mode (power-up 0 = plain playback): [0] burst, [1] manual trigger (0 = a "
             "burst every gen_burst_period), "
             "[4:2] noise_lvl (0 = off; level k adds a pseudo-random noise of about +-510 x "
             "2^(k-7) DAC codes: the 4 bytes "
             "of each new 32-bit word of one 65-bit LFSR summed, centred and shifted right by 7 - "
             "k (a bell, sigma 148 x 2^(k-7) "
             "codes, no saturation of its own; the DAC code clamps at 0 / 16383)). Burst: idle "
             "holds the phase at 0 (table point 0), a start plays gen_burst_count full cycles, "
             "then phase 0 and idle; a start while running is ignored; the apply command returns "
             "to idle "
             "(`fpga/hds307s/gen_core.py` Timebase). [5] ramp: 1 = phase step and gain follow the "
             "slope table "
             "(gen_slope), 0 = they stay at gen_phase and gen_gain")),
    Row(0x88, "gen_gain", "W",
        sinks=(setting("gen", "gen_gain"),),
        doc=("gain: unsigned 16 bit, 65536 = 1.0 (gen_gain); gen_offset: signed 14 bit, in DAC "
             "codes. Output code = "
             "clamp(((wave - 8192) x gen_gain) >> 16 + 8192 + gen_offset, 0, 16383), wave = the "
             "table sample (0..16383); "
             "the noise of gen_mode is added before the clamp")),
    Row(0x89, "gen_jump", "W", 4,
        sinks=(stream("gen"),),
        doc=("[3] clean jump, [2:0] step position 0..7 in the segment; one-shot: applies to the "
             "next gen_data "
             "write only, then 0")),
    Row(0x8A, "gen_burst_count", "W",
        sinks=(setting("gen", "gen_burst_count"),),
        doc=("burst length in full table cycles 1..65535 (0 = no burst: the gate stays idle)")),
    Row(0x8B, "gen_burst_period_lo", "W",
        sinks=(setting("gen", "gen_burst_period"),),
        doc=("burst repeat reload value = period in DAC clocks - 1 (a burst starts every value + 1 "
             "clocks, 8 ns .. 34 s; "
             "0 = every clock), the high word is gen_burst_period_hi; the apply command takes both "
             "words together; with gen_mode bit 1 (manual) = 0 a burst starts every period")),
    Row(0x8C, "gen_burst_period_hi", "W",
        sinks=(setting("gen", "gen_burst_period"),),
        doc=Follows(0x8B)),
    Row(0x8D, "cmd_gen_restart", "S",
        sinks=(command("gen"),),
        doc=("table restart: the next gen_data word is point 0, the next gen_slope word is word 0 "
             "of segment 0")),
    Row(0x8E, "gen_data", "T", 14,
        sinks=(stream("gen"),),
        doc=("point code 0..16383 at the point address, then address + 1 (wraps at 1024). The "
             "generator only "
             "plays this table: the MCU uploads every waveform shape as 1024 points plus jump "
             "information; "
             "before the first upload the output is the mid code")),
    Row(0x8F, "gen_offset", "W",
        sinks=(setting("gen", "gen_offset"),),
        doc=Follows(0x88)),
    Row(0xA8, "cmd_gen_apply", "S",
        sinks=(command("gen"),),
        doc=("generator apply: gen_on, phase step, mode, gain, offset, burst count and period and "
             "the gen_ramp rows take "
             "effect together in one DAC clock; the burst gate goes idle, the ramp starts at "
             "segment 0. "
             "Word bit 0: 1 = the phase restarts, 0 = it runs on. The MCU writes the rows "
             "first, then this command (gen_output and the band PWM rows act at once, without "
             "it)")),
    Row(0xA9, "cmd_gen_burst", "S",
        sinks=(command("gen"),),
        doc=("burst trigger: starts one burst with gen_mode [1:0] = 3; ignored while a burst runs "
             "and in every other "
             "mode")),
    Row(0xAA, "gen_slope", "T", 16,
        sinks=(stream("gen"),),
        doc=("slope table of the ramp: 4 words per segment, up to 128 segments, address + 1 after "
             "each word: step slope [15:0], "
             "step slope [31:16], gain slope [7:0] in the high and step slope [39:32] in the low "
             "byte, gain slope [23:8]. "
             "Step slope = signed, 1/256 of a gen_phase unit per tick; gain slope = signed, 1/4096 "
             "of a gen_gain unit per "
             "tick. Written only while the applied ramp bit is 0")),
    Row(0xAB, "gen_ramp_clocks", "W",
        sinks=(setting("gen", "gen_ramp_clocks"),),
        doc=("ramp: DAC clocks per tick - 1. The firmware writes 7..65535; the FPGA takes any "
             "value and does not check it: with 1 to 5 the tick comes before the next phase step "
             "and gain are ready, with 0 it comes after 65537 clocks. At a tick phase step and "
             "gain change in one clock by the slopes of the segment. One pass of the table = clocks "
             "per tick x ticks per segment x segments; "
             "then phase step and gain are "
             "gen_phase and gen_gain again and the table starts over, the phase runs on")),
    Row(0xAC, "gen_ramp_ticks", "W",
        sinks=(setting("gen", "gen_ramp_ticks"),),
        doc=("ramp: ticks per segment - 1")),
    Row(0xAE, "gen_ramp_last", "W",
        sinks=(setting("gen", "gen_ramp_last"),),
        doc=("ramp: number of the last segment (segments - 1)")),
]
