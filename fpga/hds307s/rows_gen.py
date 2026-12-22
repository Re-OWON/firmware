# Register rows: generator window 0x80-0x8F, commands 0xA8 / 0xA9.
# Assembled with the other row files by regmap_v3.py (the one table; Row notes: regtypes.py).
from hds307s.regtypes import Row, Follows, setting, stream, command
GEN_MODE_FIELDS = (("burst", 0, 1), ("manual", 1, 1), ("keep", 2, 1), ("noise_lvl", 3, 3))   # gen_mode

ROWS = [
    Row(0x80, "gen_on", "W", 1,
        sinks=(setting("gen", "gen_on", pos=0),),
        doc=("generator on, output relay (1 = connected, power-up 0 = off), band PWMs (docs/42)")),
    Row(0x81, "gen_output", "W", 1,
        sinks=(setting("gen", "gen_output", pos=1),),
        doc=Follows(0x80)),
    Row(0x82, "gen_band_word", "W", 16,
        sinks=(setting("gen", "gen_band_word", pos=2),),
        doc=Follows(0x80)),
    Row(0x83, "gen_band_ref", "W", 16,
        sinks=(setting("gen", "gen_band_ref", pos=3),),
        doc=Follows(0x80)),
    Row(0x84, "gen_phase_lo", "W", 16,
        group="gen_phase", sinks=(setting("gen", "gen_phase", pos=4),),
        doc=("40-bit phase step per DAC clock, hi = [7:0], COMMIT group (commits on 0x86); the MCU writes f x "
             "2^40 / 125 MHz (step 114 uHz); table index = top 13 bits (`fpga/hds307s/gen_core.py` PHASE_BITS)")),
    Row(0x85, "gen_phase_mid", "W", 16,
        group="gen_phase", sinks=(setting("gen", "gen_phase", pos=4, word=1),),
        doc=Follows(0x84)),
    Row(0x86, "gen_phase_hi", "W", 8,
        group="gen_phase", sinks=(setting("gen", "gen_phase", pos=4, word=2),),
        doc=Follows(0x84)),
    Row(0x87, "gen_mode", "W", 6,
        fields=GEN_MODE_FIELDS, sinks=(setting("gen", "gen_mode", pos=7),),
        doc=("generator mode (power-up 0 = plain playback): [0] burst, [1] manual trigger (0 = a burst every gen_burst_period), [2] keep phase (the "
             "apply command does not restart the phase), [5:3] noise_lvl (0 = off; level k adds a pseudo-random noise of about +-510 x 2^(k-7) DAC codes (4 summed LFSR "
             "slices, saturating)). Burst: idle holds the phase at 0 (table point 0), a start plays gen_burst_count full cycles, "
             "then phase 0 and idle; a start while running is ignored; the apply command returns to idle "
             "(`fpga/hds307s/gen_core.py` Timebase)")),
    Row(0x88, "gen_gain", "W", 16,
        sinks=(setting("gen", "gen_gain", pos=5),),
        doc=("amplitude gain, signed DAC-code offset")),
    Row(0x89, "gen_jump", "W", 4,
        sinks=(stream("gen"),),
        doc=("[3] clean jump, [2:0] step position 0..7 in the segment; one-shot: applies to the next gen_data "
             "write only, then 0")),
    Row(0x8A, "gen_burst_count", "W", 16,
        sinks=(setting("gen", "gen_burst_count", pos=8),),
        doc=("burst length in full table cycles 1..65535 (0 = no burst: the gate stays idle)")),
    Row(0x8B, "gen_burst_period_lo", "W", 16,
        sinks=(setting("gen", "gen_burst_period", pos=9),),
        doc=("burst repeat period in DAC clocks (8 ns .. 34 s), hi = 0x8C; plain rows (no COMMIT group: "
             "the apply command takes both); with gen_mode [1] = 0 a burst starts every period")),
    Row(0x8C, "gen_burst_period_hi", "W", 16,
        sinks=(setting("gen", "gen_burst_period", pos=9, word=1),),
        doc=Follows(0x8B)),
    Row(0x8D, "gen_ptr", "P", 10,
        sinks=(stream("gen"),),
        doc=("table restart: any write sets the point address to 0 (the value is not used; the MCU writes 0)")),
    Row(0x8E, "gen_data", "T", 14,
        sinks=(stream("gen"),),
        doc=("point code 0..16383 at the point address, then address + 1 (wraps at 1024). The generator only "
             "plays this table: the MCU uploads every waveform shape as 1024 points plus jump information; "
             "before the first upload the output is the mid code")),
    Row(0x8F, "gen_offset", "W", 14,
        signed=True, sinks=(setting("gen", "gen_offset", pos=6),),
        doc=Follows(0x88)),
    Row(0xA8, "cmd_gen_apply", "S", 16,
        sinks=(command("gen"),),
        doc=("generator apply: gen_on, phase step, mode, gain, offset, burst count and period take effect together in "
             "one DAC clock; the burst gate goes idle and the phase restarts unless gen_mode [2]. The MCU writes the rows "
             "first, then this command (gen_output and the band PWM rows act at once, without it)")),
    Row(0xA9, "cmd_gen_burst", "S", 16,
        sinks=(command("gen"),),
        doc=("burst trigger: starts one burst with gen_mode [1:0] = 3; ignored while a burst runs and in every other "
             "mode")),
]
