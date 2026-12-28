// gen (signal generator) block tb (docs/42 §4): emitted `gen` = the outer contract (gen.py:
// settings loaded by the apply command, table upload, gain, band PWMs) around the gen_core waveform
// core (gen_core.py; it has no tb of its own, the pattern / ramp / jump rows below exercise it).
// Rows: power-up mid code (table only, no test sawtooth), a 1024-point upload through
// cmd_gen_restart + gen_data words (constant table -> constant code), gen_jump words (the jump rule
// of mcu/fpgamap/src/gen.rs point() on the held table), gain / gen_on through the apply command,
// band PWM duty, gen_off pin, the output gate (mid code after 1023 points, the table after point
// 1023, still the table after a cmd_gen_restart restart; the gate was also status [5] gen_complete
// until map_rev 7, now observed on the DAC code only). The tb drives the block's settings record
// and write stream (fields.vh from fpga/verify/native/mk_fields_vh.py gen: settings fields, WS_*
// stream addresses). Burst rows (gen_mode) on a ramp table pat[k] = 16 k + 8 (clean jump into point
// 0, so the last segment plays flat): burst N = 1, 3 at 4 and 1024 samples per cycle (auto, period
// exact to the DAC clock over 3 bursts), N = 65535 at 4 samples per cycle (manual; +QUICK = most
// damage runs: 4 samples per cycle auto rows only, no N = 65535), idle code = point 0, each burst
// command = one burst, a command while running ignored, count 0 = no burst. Apply rows: a row
// without the command has no effect; a row written the shortest write distance after the command is
// not taken; the command stops a running burst; with bit 0 of its word it restarts the phase,
// without it does not: a frequency change mid-cycle and across a phase hi-word boundary plays every
// clock with the old or the new step only. A burst command starts nothing in an automatic burst
// mode and in plain playback; an apply command around the clock in which the period count runs out
// leaves no burst of the old period. Interpolation: random points with a random jump word each,
// every one of the 8192 table addresses against the exact rule. Noise: every code against a model
// of the bit sequence that starts with the same bits (Noise.SEED in gen_core.py). Switch-on: the
// first code after the mid code is made with every setting of the same apply. DAC clock switch:
// after power-up a few clocks with the mid code, then off until the first gen_on; after a
// switch-off it stays on until the DAC has taken the mid code. Expected burst samples = the
// gen_core Timebase model: sample k of a burst plays phase k x inc (k = 0 .. N x 2^L - 1 at inc =
// 2^(40-L)), then point 0.
`timescale 1ns/1ps
`include "fields.vh"
module tb_gen;
  reg clk = 0;
  reg [`SETTINGS_W-1:0] settings = 0;
  reg [`CMD_W-1:0] cmd = 0;
  localparam WRITE_GAP_MIN = 10;   // iface.py: the shortest distance of two bus writes, core clocks
  reg wv = 0; reg [7:0] wa = 0; reg [15:0] wd = 0;
  wire [13:0] dac; wire [1:0] band; wire gen_off, dac_clk_on;
  gen dut(.clk(clk), .rst(1'b0), .settings(settings), .cmd(cmd),
    .wstream__valid(wv), .wstream__addr(wa), .wstream__data(wd), .dac(dac), .dac_clk_on(dac_clk_on), .pins__band_pwm(band), .pins__gen_off(gen_off));
  always #4 clk = ~clk;            // core 125 MHz
  integer ok = 0, bad = 0, i, n, n2, mn, mx;
  integer k0, align;                         // arbitrary-pattern check
  reg [15:0] lfsr = 16'hACE1;
  reg [13:0] pat [0:1023];
  integer got [0:2999];
  integer u, dj; reg [13:0] win [0:8];
  reg [3:0] jword [0:1023];                  // gen_jump word of point u (random pattern)
  // gen_jump sent before point u (segment ending at u is a clean step)
  reg jflag [0:1023];
  reg [8*96-1:0] win_label;
  reg [13:0] cap [0:8999]; integer off, p, kk, ff, njump, nramp, lo14, hi14;
  task check(input [8*96-1:0] what, input integer got, input integer exp);
    if (got == exp) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s got %0h exp %0h", what, got, exp); end
  endtask

  function [13:0] code_of(input [13:0] pins);   // pin order -> code (gen.PIN_OF_BIT)
    code_of = {pins[11], pins[2], pins[8], pins[3], pins[9], pins[4], pins[12], pins[5], pins[10], pins[6], pins[13],
               pins[7], pins[1], pins[0]};
  endfunction
  wire [13:0] code = code_of(dac);
  // gain path (gen.py): ((p - 8192) x 0xFFFF) >> 16 (floor) + 8192, offset 0
  function [13:0] n13(input [13:0] p);
    integer t; begin t = ($signed({18'd0, p}) - 8192) * 65535; n13 = (t >>> 16) + 8192; end
  endfunction

  // the wave between two points, `f` eighths into the segment: the rounded step on the magnitude, a
  // tie towards the higher code; at a clean jump the lower point up to the step position and the
  // upper one after it
  function [13:0] wave_of(input [13:0] lo, input [13:0] hi, input [3:0] jw, input [2:0] f);
    integer a, b;
    begin a = lo; b = hi;
      if (jw[3]) wave_of = f > jw[2:0] ? hi : lo;
      else if (b >= a) wave_of = a + ((b - a) * f + 4) / 8;
      else wave_of = a - ((a - b) * f + 3) / 8;
    end
  endfunction

  task send(input [7:0] a, input [15:0] d);
    begin @(posedge clk); wv <= 1; wa <= a; wd <= d; @(posedge clk); wv <= 0; repeat (14) @(posedge clk); end
  endtask
  task restart; begin @(posedge clk) cmd[`C_CMD_GEN_RESTART] <= 1; @(posedge clk) cmd[`C_CMD_GEN_RESTART] <= 0; repeat (16) @(posedge clk); end endtask
  task fill(input [13:0] v); for (u = 0; u < 1024; u = u + 1) pat[u] = v; endtask
  // gen_jump before a point whose held step from the previous point is >= 64 codes (a fall one
  // less) = clean jump at position 7 (gen.rs point() on the held table); smooth = no jumps; restart
  // = the command
  task upload_nat(input smooth, input with_restart);
    begin if (with_restart) restart;
      for (u = 0; u < 1024; u = u + 1) begin
        dj = $signed({1'b0, pat[u]}) - $signed({1'b0, pat[(u + 1023) % 1024]});
        jflag[u] = !smooth && (dj >= 64 || dj <= -65);
        if (jflag[u]) send(`WS_GEN_JUMP, 16'h000F);
        send(`WS_GEN_DATA, {2'b00, pat[u]});
      end
    end
  endtask
  task upload; upload_nat(0, 1); endtask
  // commands: one core clock each, started by an event so that a capture loop can send them
  // As in facade.py, the word of the command stands on wstream.data from the command's clock until
  // the next bus write; here that write comes at the shortest distance with the opposite bit
  event apply_ev, fire_ev;
  reg restart_bit = 1;                       // bit 0 of the apply command word
  always @(apply_ev) begin
    @(posedge clk) begin cmd[`C_CMD_GEN_APPLY] <= 1; wd <= {15'd0, restart_bit}; end
    @(posedge clk) cmd[`C_CMD_GEN_APPLY] <= 0;
    repeat (WRITE_GAP_MIN - 1) @(posedge clk); wd <= {15'd0, ~wd[0]};
  end
  always @(fire_ev)  begin @(posedge clk) cmd[`C_CMD_GEN_BURST] <= 1; @(posedge clk) cmd[`C_CMD_GEN_BURST] <= 0; end
  // apply the settings, let the pipeline follow
  task settle; begin -> apply_ev; repeat (120) @(posedge clk); end endtask

  // an apply that moves a constant output from code `from` to code `to`: step_err = codes that are
  // neither, or `from` again after `to`, + 1 if `to` does not come
  integer step_err, step_i; reg step_new;
  task code_step(input integer from, input integer to);
    begin step_err = 0; step_new = 0; -> apply_ev;
      for (step_i = 0; step_i < 120; step_i = step_i + 1) begin
        @(posedge clk);
        if (code == to) step_new = 1; else if (code != from || step_new) step_err = step_err + 1;
      end
      step_err = step_err + !step_new;
    end
  endtask

  // ---- model of the noise word: b[n] = b[n - 47] ^ b[n - 65], 32 bits per clock, the sum of the 4 newest bytes; it reaches
  // the DAC code 7 clocks after the word
  reg [64:0] nm_h = 65'h1_243F_6A88_85A3_08D3;
  integer nm_sum [1:7]; integer nm_i; initial for (nm_i = 1; nm_i <= 7; nm_i = nm_i + 1) nm_sum[nm_i] = 0;
  integer nm_k;
  always @(posedge clk) begin
    nm_h <= {nm_h[31:0] ^ nm_h[49:18], nm_h[64:32]};
    nm_sum[1] <= nm_h[40:33] + nm_h[48:41] + nm_h[56:49] + nm_h[64:57] - 510;
    for (nm_k = 2; nm_k <= 7; nm_k = nm_k + 1) nm_sum[nm_k] <= nm_sum[nm_k - 1];
  end
  integer nz_err;                            // codes that are not 8192 + the model, level 1..7

  // ---- noise (gen_mode [4:2] noise_lvl): capture stats of `nclk` DAC codes at level `lvl`
  integer nz_c, nz_sum, nz_min, nz_max, nz_chg, nz_top, nz_bot, nz_prev, nz_i, nz_lim;
  task noise_cap(input integer lvl, input integer nclk);
    begin `F_GEN_MODE = lvl << 2; settle; settle;
      nz_sum = 0; nz_min = 1 << 20; nz_max = -(1 << 20); nz_chg = 0; nz_top = 0; nz_bot = 0; nz_err = 0; nz_prev = code;
      for (nz_i = 0; nz_i < nclk; nz_i = nz_i + 1) begin
        @(posedge clk); nz_c = code;      // integer: signed compares against the start values
        nz_err = nz_err + (nz_c != 8192 + (nm_sum[7] >>> (7 - lvl)));
        nz_sum = nz_sum + nz_c; nz_chg = nz_chg + (nz_c != nz_prev); nz_prev = nz_c;
        nz_min = (nz_c < nz_min) ? nz_c : nz_min; nz_max = (nz_c > nz_max) ? nz_c : nz_max;
        nz_top = nz_top + (nz_c == 16383); nz_bot = nz_bot + (nz_c == 0);
      end
    end
  endtask

  // ---- burst / running phase helpers
  // DAC clock count (period rows; negedge: no race)
  integer tclk = 0; always @(negedge clk) tclk = tclk + 1;
  integer bk, bwait, berr, bfirst, bidle, kd, kg, klast, kknown, knew, kold, kerr, kidx, quick, bprev;
  // sample k of a burst, inc = 2^(40-L), fraction 0
  function [13:0] ramp_code(input integer k, input integer L);
    ramp_code = n13(16 * (((k << (13 - L)) % 8192) >> 3) + 8);
  endfunction
  // one burst: wait <= maxwait clocks for the first non-idle sample (= burst sample 1), then
  // samples 1 .. N 2^L - 1 exact, then `idle` clocks at point 0. fire_at >= 0: a burst command at
  // burst sample fire_at (while running). Out: bfirst = tclk of sample 1, berr = mismatches
  // (timeout = 1)
  task burst_run(input integer nc, input integer L, input integer maxwait, input integer idle, input integer fire_at);
    begin berr = 0; bwait = 0;
      while (code == ramp_code(0, L) && bwait < maxwait) begin @(posedge clk); bwait = bwait + 1; end
      if (bwait >= maxwait) begin berr = 1; $display("INFO burst N=%0d L=%0d: no start in %0d clocks", nc, L, maxwait); end
      else begin
        bfirst = tclk;
        for (bk = 1; bk < (nc << L); bk = bk + 1) begin
          if (bk == fire_at) -> fire_ev;
          if (code != ramp_code(bk, L)) begin
            if (berr < 3) $display("INFO burst N=%0d L=%0d sample %0d: code %0d exp %0d", nc, L, bk, code, ramp_code(bk, L));
            berr = berr + 1; end
          @(posedge clk);
        end
        for (bk = 0; bk < idle; bk = bk + 1) begin
          if (code != ramp_code(0, L)) begin
            if (berr < 3) $display("INFO burst N=%0d L=%0d idle %0d: code %0d", nc, L, bk, code);
            berr = berr + 1; end
          @(posedge clk);
        end
      end
    end
  endtask
  // index of a ramp code (v = 2 index + 8 even; n13 = v - 1 above 8192); -1 = last segment / not a
  // ramp code
  function integer idx_of(input [13:0] c);
    integer v; begin v = c[0] ? c + 1 : c; idx_of = (v < 8 || v >= 16376) ? -1 : (v - 8) / 2; end
  endfunction
  // apply without the restart bit: `n` clocks at step `old` (table addresses per clock), the phase
  // register set to `newinc` (= `new` addresses) at clock `at`. Every known index advances by g x
  // old or g x new (g = clocks since the last known one), never old after new, old + new allowed
  // across one unknown sample; both steps seen
  task keep_run(input [39:0] newinc, input integer old, input integer new, input integer at, input integer n);
    begin kerr = 0; kknown = 0; knew = 0; kold = 0; kg = 0;
      for (i = 0; i < n; i = i + 1) begin
        if (i == at) begin `F_GEN_PHASE = newinc; -> apply_ev; end
        @(posedge clk); kidx = idx_of(code); kg = kg + 1;
        if (kidx >= 0) begin
          if (kknown) begin
            kd = (kidx - klast + 8192) % 8192;
            if (kd == (kg * old) % 8192 && !knew) kold = kold + 1;
            else if (kd == (kg * new) % 8192) knew = knew + 1;
            else if (kg == 2 && kd == old + new && !knew) knew = knew + 1;
            else begin
              if (kerr < 3) $display("INFO keep %0d->%0d clock %0d: index %0d -> %0d (%0d clocks)", old, new, i, klast, kidx, kg);
              kerr = kerr + 1; end
          end
          kknown = 1; klast = kidx; kg = 0;
        end
      end
      if (kold < 20 || knew < 20) begin kerr = kerr + 1; $display("INFO keep %0d->%0d: old steps %0d new steps %0d", old, new, kold, knew); end
    end
  endtask

  // one command at clock 500 of 1500 without a changed row (burst = 0: apply, 1: burst), at `inc`
  // table addresses per clock: kerr = clocks whose index does not follow the last one, kidx0 = the
  // index at the last such clock (-1 = none)
  integer kidx0;
  task apply_run(input integer inc, input burst);
    begin kerr = 0; kidx0 = -1; kknown = 0; kg = 0;
      for (i = 0; i < 1500; i = i + 1) begin
        if (i == 500) begin if (burst) -> fire_ev; else -> apply_ev; end
        @(posedge clk); kidx = idx_of(code); kg = kg + 1;
        if (kidx >= 0) begin
          if (kknown && (kidx - klast + 8192) % 8192 != (kg * inc) % 8192) begin kerr = kerr + 1; kidx0 = kidx; end
          kknown = 1; klast = kidx; kg = 0;
        end
      end
    end
  endtask

  // Apply command close to the clock in which the period count runs out (automatic, N = 1, 4
  // samples per cycle, period PER): the command `d` clocks after the first sample s0 of a burst.
  // The clock in which it takes effect is measured at the next burst start s1. The apply restarts
  // the period count: with the stop pulse `rel` clocks after the clock in which the count runs out,
  // s1 = s0 + 2 PER + 1 + rel. For rel <= 1 the burst of the old period must not appear (later it
  // has begun). edge_seen[rel + 3] = rel was reached, edge_err = samples of such bursts.
  localparam PER = 100;
  integer s0, s1, rel, stray, edge_err; reg [4:0] edge_seen;
  // the first sample of the next burst that is not point 0; 9999 clocks at most
  task next_burst(output integer first);
    begin bwait = 0;
      while (code != ramp_code(0, 2) && bwait < 9999) begin @(posedge clk); bwait = bwait + 1; end
      while (code == ramp_code(0, 2) && bwait < 9999) begin @(posedge clk); bwait = bwait + 1; end
      first = tclk;
    end
  endtask
  task edge_run(input integer d);
    begin next_burst(s0); stray = 0;
      for (i = 1; i <= PER + PER / 2; i = i + 1) begin
        if (i == d) -> apply_ev;
        @(posedge clk); if (i >= PER - 20) stray = stray + (code != ramp_code(0, 2));
      end
      next_burst(s1); rel = s1 - s0 - (2 * PER + 1);
      if (rel >= -3 && rel <= 1) edge_seen[rel + 3] = 1;
      if (rel <= 1 && stray != 0) begin
        edge_err = edge_err + stray; $display("INFO apply %0d clocks after the borrow clock: %0d samples of a burst", rel, stray); end
    end
  endtask

  // ---- model of the ramp (docs/42, section Ramp) and of the wave behind it: the rows and the slope table in, one complete add
  // per tick, the code of every clock out. Plain playback only, offset 0, no noise, table `pat` /
  // `jflag`
  reg [15:0] rm_word [0:511]; integer rm_wi;
  reg rm_load = 0, rm_clear = 0, rm_zero = 0, rm_on = 0, rm_first = 0, rm_chk = 0;
  reg [47:0] rm_step = 0; reg [27:0] rm_gain = 0;             // 8 and 12 fraction bits
  reg [39:0] rm_phase = 0, rm_step0 = 0; reg [15:0] rm_gain0 = 0, rm_clocks = 0, rm_left = 0, rm_ticks = 0, rm_tick = 0;
  reg [6:0] rm_last = 0, rm_seg = 0;
  // the code comes 13 clocks after its index, 5 after its gain
  reg [12:0] rm_idx [1:13]; reg [15:0] rm_g [1:5]; integer rm_k;
  // 1: the index of the burst gate (the DUT's), not the model's phase
  reg rm_burst = 0, rm_pr = 0;
  wire [12:0] rm_index = rm_burst ? dut.timebase.index : rm_zero ? 13'd0 : rm_phase[39:27];
  wire [15:0] rm_w0 = rm_word[{rm_seg, 2'd0}], rm_w1 = rm_word[{rm_seg, 2'd1}], rm_w2 = rm_word[{rm_seg, 2'd2}], rm_w3 = rm_word[{rm_seg, 2'd3}];
  wire [47:0] rm_step_to = rm_step + {{8{rm_w2[7]}}, rm_w2[7:0], rm_w1, rm_w0};
  wire [27:0] rm_gain_to = rm_gain + {{4{rm_w3[15]}}, rm_w3, rm_w2[15:8]};
  wire rm_wrap = rm_tick == rm_ticks && rm_seg == rm_last;
  // ticks and table ends since the last apply
  integer rm_moves = 0, rm_wraps = 0;
  always @(posedge clk) begin
    rm_load <= cmd[`C_CMD_GEN_APPLY]; rm_clear <= rm_load && wd[0]; rm_zero <= rm_clear; rm_first <= 0;
    rm_phase <= rm_zero ? 40'd0 : rm_phase + rm_step[47:8];
    if (rm_load) begin
      rm_step <= {`F_GEN_PHASE, 8'd0}; rm_gain <= {`F_GEN_GAIN, 12'd0}; rm_step0 <= `F_GEN_PHASE; rm_gain0 <= `F_GEN_GAIN;
      rm_clocks <= `F_GEN_RAMP_CLOCKS; rm_left <= `F_GEN_RAMP_CLOCKS; rm_ticks <= `F_GEN_RAMP_TICKS; rm_last <= `F_GEN_RAMP_LAST;
      rm_on <= (`F_GEN_MODE >> 5) & 1; rm_tick <= 0; rm_seg <= 0; rm_moves <= 0; rm_wraps <= 0;
    end else if (rm_on && rm_left != 0) rm_left <= rm_left - 1;
    else if (rm_on) begin
      rm_left <= rm_clocks; rm_moves <= rm_moves + 1; rm_wraps <= rm_wraps + rm_wrap;
      rm_step <= rm_wrap ? {rm_step0, 8'd0} : rm_step_to; rm_gain <= rm_wrap ? {rm_gain0, 12'd0} : rm_gain_to;
      rm_tick <= rm_tick == rm_ticks ? 16'd0 : rm_tick + 1; rm_first <= rm_tick == rm_ticks;
      if (rm_tick == rm_ticks) rm_seg <= rm_wrap ? 7'd0 : rm_seg + 1;
    end
    rm_idx[1] <= rm_index; for (rm_k = 2; rm_k <= 13; rm_k = rm_k + 1) rm_idx[rm_k] <= rm_idx[rm_k - 1];
    rm_g[1] <= rm_gain[27:12]; for (rm_k = 2; rm_k <= 5; rm_k = rm_k + 1) rm_g[rm_k] <= rm_g[rm_k - 1];
  end
  function [13:0] rm_code(input [12:0] a, input [15:0] g);
    integer t; begin
      t = wave_of(pat[a[12:3]], pat[(a[12:3] + 1) % 1024], {jflag[(a[12:3] + 1) % 1024], 3'd7}, a[2:0]);
      t = (t - 8192) * $signed({1'b0, g}); rm_code = (t >>> 16) + 8192; end
  endfunction
  // every clock: rm_cerr = codes that are not the model's; rm_verr = clocks in which the block's
  // step or gain is not the model's; rm_pair = clocks with a (step, gain) other than the two of the
  // pair rows
  integer rm_cerr = 0, rm_verr = 0, rm_pair = 0; reg [55:0] rm_pa = 0, rm_pb = 0;
  always @(negedge clk) if (rm_chk) begin
    if (code != rm_code(rm_idx[13], rm_g[5])) begin
      if (rm_cerr < 3) $display("INFO ramp code %0d exp %0d, segment %0d tick %0d", code, rm_code(rm_idx[13], rm_g[5]), rm_seg, rm_tick);
      rm_cerr = rm_cerr + 1; end
    if (dut.ramp.step != rm_step[47:8] || dut.ramp.gain != rm_gain[27:12]) begin
      if (rm_verr < 3) $display("INFO ramp step %h gain %h exp %h %h, segment %0d tick %0d", dut.ramp.step, dut.ramp.gain,
                                rm_step[47:8], rm_gain[27:12], rm_seg, rm_tick);
      rm_verr = rm_verr + 1; end
    rm_pair = rm_pair + ({dut.ramp.step, dut.ramp.gain} != rm_pa && {dut.ramp.step, dut.ramp.gain} != rm_pb);
  end
  // into the model's table
  task ramp_slope(input integer seg, input [39:0] step_slope, input [23:0] gain_slope);
    begin rm_word[4 * seg] = step_slope[15:0]; rm_word[4 * seg + 1] = step_slope[31:16];
      rm_word[4 * seg + 2] = {gain_slope[7:0], step_slope[39:32]}; rm_word[4 * seg + 3] = gain_slope[23:8]; end
  endtask
  // the ramp must be off: the block's table = the model's
  task ramp_load(input integer segments);
    begin restart; for (rm_wi = 0; rm_wi < 4 * segments; rm_wi = rm_wi + 1) send(`WS_GEN_SLOPE, rm_word[rm_wi]); end
  endtask
  task ramp_rows(input [39:0] step, input [15:0] gain, input integer clocks, input integer ticks, input integer segments);
    begin `F_GEN_PHASE = step; `F_GEN_GAIN = gain; `F_GEN_RAMP_CLOCKS = clocks - 1; `F_GEN_RAMP_TICKS = ticks - 1;
      `F_GEN_RAMP_LAST = segments - 1; `F_GEN_MODE = 6'h20; end
  endtask
  task ramp_random(input integer segments);
    for (rm_wi = 0; rm_wi < 4 * segments; rm_wi = rm_wi + 1) begin
      repeat (7) lfsr = lfsr[0] ? (lfsr >> 1) ^ 16'hB400 : lfsr >> 1; rm_word[rm_wi] = lfsr; end
  endtask
  task ramp_watch(input on); begin @(posedge clk); rm_chk <= on; if (on) begin rm_cerr = 0; rm_verr = 0; rm_pair = 0; end @(posedge clk); end endtask
  // mod_step's tables: file mcu/testdata/gen_ramp.txt
  integer rf, rf_n, rf_seg, rf_segs, rf_ticks, rf_case, rf_serr, rf_gerr, rf_seen; reg [7:0] rf_c; reg [8*200-1:0] rf_line;
  reg [39:0] rf_a, rf_b, rf_d, rf_e, rf_f, rf_g, rf_step0, rf_span; reg [15:0] rf_gain0, rf_gspan;
  reg [39:0] rf_step [0:127]; reg [15:0] rf_gain [0:127];
  integer rf_sd, rf_gd; reg [39:0] rf_abs;
  // the block at the end of segment k (its first clock of segment k + 1) against mod_step at that
  // time: step within 0.1 % of the span, gain within 0.1 % of its span and one unit
  always @(negedge clk) if (rm_chk && rm_first && rm_seg != 0) begin
    rf_abs = dut.ramp.step > rf_step[rm_seg - 1] ? dut.ramp.step - rf_step[rm_seg - 1] : rf_step[rm_seg - 1] - dut.ramp.step;
    rf_gd = dut.ramp.gain > rf_gain[rm_seg - 1] ? dut.ramp.gain - rf_gain[rm_seg - 1] : rf_gain[rm_seg - 1] - dut.ramp.gain;
    rf_seen = rf_seen + 1; rf_serr = rf_serr + (rf_abs > rf_span / 1000); rf_gerr = rf_gerr + (rf_gd * 1000 > rf_gspan + 1000);
  end

  // the end of the LAST segment never shows at a segment start (the table wraps to the applied
  // values there): the DUT has it for one clock, in beat 5 of the last tick (ramp_wrap = last tick
  // of the last segment), in its step shadow; the final gain add is not made in the DUT at the
  // wrap, so the gain end comes from the model's add (the DUT's gain is checked every clock)
  integer rf_lseen, rf_lerr; reg [39:0] rf_la; integer rf_lg;
  always @(negedge clk) if (rm_chk && dut.ramp.ramp_beat[5] && dut.ramp.ramp_wrap) begin
    rf_la = dut.ramp.shadow_step[47:8] > rf_step[rf_segs - 1] ? dut.ramp.shadow_step[47:8] - rf_step[rf_segs - 1] : rf_step[rf_segs - 1] - dut.ramp.shadow_step[47:8];
    rf_lg = rm_gain_to[27:12] > rf_gain[rf_segs - 1] ? rm_gain_to[27:12] - rf_gain[rf_segs - 1] : rf_gain[rf_segs - 1] - rm_gain_to[27:12];
    rf_lseen = rf_lseen + 1; rf_lerr = rf_lerr + (rf_la > rf_span / 1000) + (rf_lg * 1000 > rf_gspan + 1000) + !(rm_wrap && rm_seg == rm_last);
  end

  initial begin #40_000_000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line

  initial begin
    #1; check("gen_off pin before the first clock", gen_off, 1);
    // mid code 0x2000: bit 13 = pin 11
    check("DAC code before the first DAC clock", dac, 14'h0800);
    // the DAC has its own power-up level: it gets clocks with the mid code, then the DAC clock
    // stops (gen.py DAC_CLK_HOLD = 7; here the port shows the mid code from the start, at a
    // switch-off only from the 3rd of the 7 clocks on)
    n = 0; n2 = 0;
    for (i = 0; i < 20; i = i + 1) begin
      @(posedge clk); n = n + (dac_clk_on && code == 14'h2000); n2 = n2 + (dac_clk_on && code != 14'h2000); end
    check("power-up: clocks with the mid code before the DAC clock stops", n, 7);
    check("power-up: the DAC clock never runs on another code", n2, 0);
    check("DAC clock off before the first gen_on", dac_clk_on, 0);
    // ---- power-up: gen_on, no upload -> mid code (no test sawtooth); output relay on
    `F_GEN_OUTPUT = 1; `F_GEN_ON = 1; `F_GEN_GAIN = 16'hFFFF; settle;
    n = 0; for (i = 0; i < 4096; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2000); end
    check("power-up: no upload yet -> mid code 0x2000", n, 0);

    // ---- upload a constant 0x1234 table (1024 points; one word every 16 core clocks)
    // output gate: mid code after points 0..1022, the table after point 1023 (gen_on 1, constant
    // table: any phase)
    fill(14'h1234); restart;
    for (u = 0; u < 1023; u = u + 1) send(`WS_GEN_DATA, {2'b00, pat[u]});
    settle; repeat (8) @(posedge clk);
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2000); end
    check("output gate closed (mid code) after 1023 points", n, 0);
    send(`WS_GEN_DATA, {2'b00, pat[1023]}); settle; repeat (8) @(posedge clk);
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h1234); end
    check("output gate open (table) after point 1023", n, 0);
    `F_GEN_PHASE = 40'h00_0040_0000; settle; settle;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h1234); end
    check("table const 0x1234 x 0xFFFF (centred gain; stock gives 0x1233)", n, 0);
    // a restart (cmd_gen_restart) + 0x2468 replaces the table; the output gate stays open over the
    // restart (sticky)
    restart; settle; repeat (8) @(posedge clk);
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h1234); end
    check("output gate still open (table) after a cmd_gen_restart", n, 0);
    fill(14'h2468); upload; settle; settle;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2467); end
    check("cmd_gen_restart restarts the upload: table 0x2468", n, 0);
    // no busy state: gen_data words without cmd_gen_restart after a complete table write go to the
    // wrapped point address 0
    fill(14'h1111); upload_nat(1, 0); settle; settle;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != n13(14'h1111)); end
    check("gen_data after a complete table writes from point 0 (wrap)", n, 0);
    // last segment: point 1023 interpolates to point 0. Ramp pat[k] = 16 k, smooth (no jumps),
    // phase_inc 2^27 (40-bit phase; 8 interpolation addresses per point) = one table address per
    // dac clock: after point 1023 the codes are 16368 - 2046 f (f = 0..7), then point 0
    // (cmd_gen_restart mid-table: point 0 first uploaded as 5000, three points rewritten without
    // restart, then a restart + point 0 = 0; a dead restart puts the 0 at point 3 and point 0
    // stays 5000)
    for (u = 0; u < 1024; u = u + 1) pat[u] = u * 16;
    pat[0] = 14'd5000; upload_nat(1, 1);
    for (u = 0; u < 3; u = u + 1) send(`WS_GEN_DATA, {2'b00, pat[u]}); restart; send(`WS_GEN_DATA, 16'h0000);
    `F_GEN_PHASE = 40'h00_0800_0000; settle; settle;
    align = -1;
    for (i = 0; i < 9000; i = i + 1) begin
      @(posedge clk); for (k0 = 0; k0 < 8; k0 = k0 + 1) win[k0] = win[k0 + 1]; win[8] = code;
      if (i >= 8) begin
        n = 0; for (k0 = 0; k0 < 9; k0 = k0 + 1) n = n + (win[k0] != n13(k0 < 8 ? 16368 - 2046 * k0 : 0));
        if (n == 0) align = i;
      end
    end
    check("last segment point 1023 -> point 0 (16368 - 2046 f)", align >= 0, 1);
    `F_GEN_PHASE = 40'h00_0040_0000; fill(14'h2468); upload; settle; settle;
    // gain 0x8000 on the constant table: ((0x2468 - 8192) x 0x8000) >> 16 + 8192
    `F_GEN_GAIN = 16'h8000; settle; settle;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2234); end
    check("table 0x2468 x gain 0x8000 = 0x2234", n, 0);
    // apply command: a row alone changes nothing; the load is done before the next bus write can
    // change a row
    `F_GEN_GAIN = 16'hFFFF; settle; settle;
    `F_GEN_GAIN = 16'h8000; repeat (200) @(posedge clk);
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2467); end
    check("apply: a row without the command has no effect", n, 0);
    @(posedge clk) cmd[`C_CMD_GEN_APPLY] <= 1; @(posedge clk) cmd[`C_CMD_GEN_APPLY] <= 0;
    repeat (WRITE_GAP_MIN - 1) @(posedge clk); `F_GEN_GAIN <= 16'hFFFF; repeat (200) @(posedge clk);
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != 14'h2234); end
    check("apply: a row written the shortest write distance after the command is not taken", n, 0);
    settle; settle;
    // gain and offset of one apply: every code is the old or the new one, there and back. Table
    // 0x2468 = 8192 + 1128: gain 0x8000, offset 0 -> 8192 + 564; gain 0xFFFF, offset -200 -> 8192 +
    // 1127 - 200. One before the other would give 8556 or 9319
    `F_GEN_GAIN = 16'h8000; settle; settle;
    `F_GEN_GAIN = 16'hFFFF; `F_GEN_OFFSET = -14'sd200; code_step(8756, 9119); n = step_err;
    `F_GEN_GAIN = 16'h8000; `F_GEN_OFFSET = 14'd0;     code_step(9119, 8756); n = n + step_err;
    check("apply: gain and offset change the code in the same clock", n, 0);
    `F_GEN_GAIN = 16'hFFFF; settle; settle;

    // ---- arbitrary pattern: a 1024-point table at phase_inc = 2^30 (40-bit phase, 8 interpolation addresses per point)
    // plays one point per DAC clock; the pattern has full-scale toggles, a one-point impulse and a
    // step (clean jumps) plus pseudo-random points. Every DAC clock for 3000 clocks: code == point
    // (x gain 0xFFFF, floor) at one fixed alignment.
    for (i = 0; i < 1024; i = i + 1) begin
      lfsr = lfsr[0] ? (lfsr >> 1) ^ 16'hB400 : lfsr >> 1;
      pat[i] = (i >= 100 && i < 116) ? ((i & 1) ? 14'h3FFF : 14'h0000) :   // max-rate toggle
               (i == 300) ? 14'h3FFF : (i > 290 && i < 310) ? 14'h0000 :    // one-point impulse
               // step
               (i >= 500 && i < 520) ? 14'h0800 : (i >= 520 && i < 540) ? 14'h3800 : lfsr[13:0];
    end
    pat[1023] = pat[0]; upload;
    `F_GEN_PHASE = 40'h00_4000_0000; settle; settle;
    for (i = 0; i < 3000; i = i + 1) begin @(posedge clk); got[i] = code; end
    align = -1;
    for (k0 = 0; k0 < 1024 && align < 0; k0 = k0 + 1) begin
      n = 0; for (i = 0; i < 3000; i = i + 1) n = n + (got[i] != n13(pat[(k0 + i) % 1024]));
      if (n == 0) align = k0;
    end
    $display("INFO pattern at 2^30: alignment %0d (code[0] %0h)", align, got[0]);
    check("1024-point pattern at phase_inc 2^30 = one point per DAC clock (3000 clocks)", align >= 0, 1);
    // jumps: the same table at one address per dac clock (8 addresses per point), 9000 clocks. Find
    // the address offset where every code is exact: a jump segment (step position 7) plays its
    // lower point flat for all 8 fractions, any other segment interpolates; both kinds must occur
    // (non-vacuous). pat[1023] = pat[0]: last segment flat.
    `F_GEN_PHASE = 40'h00_0800_0000; settle; settle;
    for (i = 0; i < 9000; i = i + 1) begin @(posedge clk); cap[i] = code; end
    align = -1;
    for (off = 0; off < 8192 && align < 0; off = off + 1) begin
      n = 0; njump = 0; nramp = 0;
      for (i = 0; i < 9000 && n == 0; i = i + 1) begin
        p = (off + i) % 8192; kk = p >> 3; ff = p & 7;
        lo14 = pat[kk]; hi14 = pat[(kk + 1) % 1024];
        n = n + (cap[i] != n13(wave_of(lo14, hi14, {jflag[(kk + 1) % 1024], 3'd7}, ff)));
        if (ff == 7 && jflag[(kk + 1) % 1024]) njump = njump + 1;
        if (ff == 4 && !jflag[(kk + 1) % 1024] && hi14 - lo14 >= 16) nramp = nramp + 1;
      end
      if (n == 0) align = off;
    end
    $display("INFO jumps: offset %0d, jump segments %0d, rising ramps %0d", align, njump, nramp);
    check("jumps: clean step at position 7, other segments interpolate exactly", align >= 0 && njump > 0 && nramp > 0, 1);
    `F_GEN_PHASE = 40'h00_0040_0000;

    // ---- random points, each with a random jump word: every address of the table exact (9000 clocks at one address per clock)
    restart;
    for (u = 0; u < 1024; u = u + 1) begin
      repeat (4) lfsr = lfsr[0] ? (lfsr >> 1) ^ 16'hB400 : lfsr >> 1;
      jword[u] = lfsr[3:0]; send(`WS_GEN_JUMP, {12'd0, jword[u]});
      repeat (4) lfsr = lfsr[0] ? (lfsr >> 1) ^ 16'hB400 : lfsr >> 1;
      pat[u] = (u >= 100 && u < 200) ? {14{u[0]}} : lfsr[13:0]; send(`WS_GEN_DATA, {2'b00, pat[u]});
    end
    `F_GEN_PHASE = 40'h00_0800_0000; settle; settle;
    for (i = 0; i < 9000; i = i + 1) begin @(posedge clk); cap[i] = code; end
    align = -1;
    for (off = 0; off < 8192 && align < 0; off = off + 1) begin
      n = 0;
      for (i = 0; i < 9000 && n == 0; i = i + 1) begin
        p = (off + i) % 8192; kk = (p >> 3) + 1;
        n = n + (cap[i] != n13(wave_of(pat[p >> 3], pat[kk % 1024], jword[kk % 1024], p[2:0])));
      end
      if (n == 0) align = off;
    end
    check("interpolation: every address of a random table with random jump words is exact", align >= 0, 1);
    // the largest steps: points 0 and 16383 in turn. Of 32 segments (16 up, 16 down) 16 are smooth
    // and 16 are clean jumps, two at each step position; one address per clock, so each segment is
    // played at all 8 fractions
    restart;
    for (u = 0; u < 1024; u = u + 1) begin
      jword[u] = u >> 1; send(`WS_GEN_JUMP, {12'd0, jword[u]}); pat[u] = {14{u[0]}}; send(`WS_GEN_DATA, {2'b00, pat[u]});
    end
    settle; settle;
    for (i = 0; i < 9000; i = i + 1) begin @(posedge clk); cap[i] = code; end
    align = -1;
    // the table repeats every 32 points
    for (off = 0; off < 256 && align < 0; off = off + 1) begin
      n = 0;
      for (i = 0; i < 9000 && n == 0; i = i + 1) begin
        p = (off + i) % 8192; kk = (p >> 3) + 1;
        n = n + (cap[i] != n13(wave_of(pat[p >> 3], pat[kk % 1024], jword[kk % 1024], p[2:0])));
      end
      if (n == 0) align = off;
    end
    check("full-scale steps: points 0 and 16383 in turn, smooth and with a jump, exact at every fraction", align >= 0, 1);
    `F_GEN_PHASE = 40'h00_0040_0000; fill(14'h1234); upload; settle;

    // ---- gen_on off -> mid-scale; the DAC clock runs on for 5 clocks with the mid code at the port, then it stops
    check("DAC clock on while gen_on 1", dac_clk_on, 1);
    `F_GEN_ON = 0; repeat (200) @(posedge clk); check("DAC clock follows the applied gen_on, not the row", dac_clk_on, 1);
    -> apply_ev; n = 0; n2 = 0;
    for (i = 0; i < 120; i = i + 1) begin
      @(posedge clk); n = n + (dac_clk_on && code == 14'h2000); n2 = n2 + (!dac_clk_on && code != 14'h2000); end
    check("gen_on 0: clocks with the mid code before the DAC clock stops", n, 5);
    check("gen_on 0: the DAC clock never stops on another code", n2, 0);
    check("gen_on 0: DAC clock off", dac_clk_on, 0);
    check("gen_on 0", code, 14'h2000);
    // one apply with gen_on and a new gain and offset: mid code or the new settings, never the old
    // ones. 0x1234 = 4660: (4660 - 8192) / 2 + 8192 + 100 = 6526; with the old gain and offset 4660
    `F_GEN_ON = 1; `F_GEN_GAIN = 16'h8000; `F_GEN_OFFSET = 14'sd100; code_step(8192, 6526);
    check("switch-on with a new gain and offset: no code of the old ones", step_err, 0);
    `F_GEN_ON = 0; `F_GEN_GAIN = 16'hFFFF; `F_GEN_OFFSET = 14'd0; code_step(6526, 8192);
    check("switch-off with a new gain and offset: from the old wave straight to the mid code", step_err, 0);
    `F_GEN_ON = 1; settle;

    // ---- band PWMs (core): duty over one period 12500; gen_off pin
    check("gen_off pin while gen_output 1", gen_off, 0);
    `F_GEN_BAND_WORD = 1250; `F_GEN_BAND_REF = 12499; `F_GEN_OUTPUT = 0; repeat (12510) @(posedge clk);
    n = 0; n2 = 0;
    for (i = 0; i < 12500; i = i + 1) begin @(posedge clk); n = n + band[0]; n2 = n2 + band[1]; end
    check("band word duty", n, 1250); check("band ref duty", n2, 12499); check("gen_off pin while gen_output 0", gen_off, 1);

    // ---- burst gate, apply with and without the restart bit. Ramp table, clean jump into point 0
    quick = $test$plusargs("QUICK");
    for (u = 0; u < 1024; u = u + 1) pat[u] = u * 16 + 8;
    upload_nat(0, 1);
    // one apply with gen_on, the restart bit and a new phase step, gain and offset: the first code
    // of the wave is table address 0 (two clocks, as at each restart), then one address per clock.
    // Address a plays (2a + 8 - 8192) / 2 + 8192 + 100 = 4200 + a. The phase ran on while the
    // generator was off, at a quarter address per clock
    `F_GEN_ON = 0; `F_GEN_PHASE = 40'h00_0200_0000; settle;
    `F_GEN_ON = 1; `F_GEN_PHASE = 40'h00_0800_0000; `F_GEN_GAIN = 16'h8000; `F_GEN_OFFSET = 14'sd100;
    n = -1; n2 = 0; -> apply_ev;
    for (i = 0; i < 200; i = i + 1) begin
      @(posedge clk);
      if (n >= 0 || code != 14'h2000) begin n = n + 1; n2 = n2 + (code != 4200 + (n > 1 ? n - 1 : 0)); end
    end
    check("switch-on with a restart and a new phase step: the wave starts at point 0", n > 100 && n2 == 0, 1);
    `F_GEN_GAIN = 16'hFFFF; `F_GEN_OFFSET = 14'd0; settle; settle;
    // idle: burst on, count 3, reload value 2^32 - 1 = period 2^32 (no start in the test) -> point
    // 0
    `F_GEN_BURST_COUNT = 3; `F_GEN_BURST_PERIOD = 32'hFFFF_FFFF; `F_GEN_PHASE = 40'h40_0000_0000; `F_GEN_MODE = 4'h1;
    settle; settle;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != n13(8)); end
    check("burst idle: code = table point 0 (n13(8))", n, 0);
    // auto bursts: N = 1, 3 at 4 (L = 2) and 1024 (L = 10) samples per cycle; period = N 2^L + 300
    // clocks, 3 bursts each
    for (kk = 0; kk < (quick ? 2 : 4); kk = kk + 1) begin     // +QUICK: 4 samples/cycle only
      n2 = (kk & 1) ? 3 : 1; p = (kk < 2) ? 2 : 10;
      `F_GEN_MODE = 4'h0; settle; settle;
      `F_GEN_PHASE = 40'h1 << (40 - p); `F_GEN_BURST_COUNT = n2; `F_GEN_BURST_PERIOD = (n2 << p) + 300 - 1; settle; settle;
      `F_GEN_MODE = 4'h1; settle;
      n = 0; mn = 0;
      for (ff = 0; ff < 3; ff = ff + 1) begin
        burst_run(n2, p, 2 * ((n2 << p) + 300), 250, -1); n = n + berr;
        if (ff > 0 && bfirst - bprev != (n2 << p) + 300) begin
          mn = mn + 1; $display("INFO period N=%0d L=%0d: %0d clocks", n2, p, bfirst - bprev); end
        bprev = bfirst;
      end
      $sformat(win_label, "auto burst N=%0d at %0d samples/cycle: exact samples + point 0 after", n2, 1 << p);
      check(win_label, n, 0);
      $sformat(win_label, "auto burst N=%0d at %0d samples/cycle: period = %0d DAC clocks", n2, 1 << p, (n2 << p) + 300);
      check(win_label, mn, 0);
    end
    // automatic: a burst command between two bursts starts nothing, the next burst comes one period
    // after the last
    `F_GEN_MODE = 4'h0; settle; settle;
    `F_GEN_PHASE = 40'h40_0000_0000; `F_GEN_BURST_COUNT = 1; `F_GEN_BURST_PERIOD = 304 - 1; settle; settle;
    `F_GEN_MODE = 4'h1; settle;
    burst_run(1, 2, 700, 20, -1); n = berr; bprev = bfirst;
    -> fire_ev; burst_run(1, 2, 700, 250, -1);
    check("auto: a burst command adds no burst", n + berr == 0 && bfirst - bprev == 304, 1);
    // an apply command that takes effect 3 clocks before to 1 clock after the period count runs out
    `F_GEN_BURST_PERIOD = PER - 1; settle; edge_err = 0; edge_seen = 0;
    for (kk = PER - 28; kk <= PER - 10; kk = kk + 1) edge_run(kk);
    $display("INFO apply around the borrow clock: clocks reached %b", edge_seen);
    check("apply in the borrow clock starts no burst", edge_err == 0 && edge_seen == 5'h1F, 1);
    // manual trigger: no burst without a command, one burst per command; count 0 = no burst
    `F_GEN_MODE = 4'h0; settle; settle;
    `F_GEN_PHASE = 40'h40_0000_0000; `F_GEN_BURST_COUNT = 3; `F_GEN_BURST_PERIOD = 400 - 1; settle; settle;
    `F_GEN_MODE = 4'h3; settle;
    n = 0; for (i = 0; i < 3000; i = i + 1) begin @(posedge clk); n = n + (code != n13(8)); end
    check("manual: no burst without a command (period 400 ignored)", n, 0);
    -> fire_ev; burst_run(3, 2, 400, 3000, -1);
    check("manual: first command = one burst of 3 cycles, then idle 3000 clocks", berr, 0);
    -> fire_ev; burst_run(3, 2, 400, 3000, -1);
    check("manual: second command = one burst of 3 cycles, then idle 3000 clocks", berr, 0);
    // two commands at the shortest write distance: the first burst (1 cycle = 4 samples, 3 of them
    // not point 0) is over
    `F_GEN_BURST_COUNT = 1; settle;
    -> fire_ev; repeat (WRITE_GAP_MIN) @(posedge clk); -> fire_ev;
    n = 0; for (i = 0; i < 1000; i = i + 1) begin @(posedge clk); n = n + (code != n13(8)); end
    check("manual: two commands in a row = two bursts", n, 6);
    // a command while running (sample 40 of 800) is ignored: the burst ends exact, no 2nd
    `F_GEN_BURST_COUNT = 200; settle; settle;
    -> fire_ev; burst_run(200, 2, 400, 3000, 40);
    check("manual: command while running ignored (200 cycles exact, no second burst)", berr, 0);
    -> fire_ev; repeat (200) @(posedge clk); settle;
    n = 0; for (i = 0; i < 1000; i = i + 1) begin @(posedge clk); n = n + (code != n13(8)); end
    check("manual: the apply command stops a running burst", n, 0);
    `F_GEN_BURST_COUNT = 0; settle; settle;
    -> fire_ev;
    n = 0; for (i = 0; i < 2000; i = i + 1) begin @(posedge clk); n = n + (code != n13(8)); end
    check("manual: count 0 = no burst on a command", n, 0);
    if (!quick) begin
      `F_GEN_BURST_COUNT = 16'hFFFF; settle; settle;
      -> fire_ev; burst_run(65535, 2, 400, 1000, -1);
      check("manual: N = 65535 at 4 samples/cycle exact (262140 samples), then point 0", berr, 0);
    end
    // no restart bit: plain playback (no burst) at 31 addresses per clock, then 33 (phase hi word
    // 0x00 -> 0x01, mid 0xF800 -> 0x0800), then 35 (mid only); each change mid-cycle at an
    // arbitrary clock
    `F_GEN_MODE = 4'h0; settle; `F_GEN_PHASE = 40'h00_F800_0000; settle; settle; restart_bit = 0;
    keep_run(40'h01_0800_0000, 31, 33, 777, 3000);
    check("no restart bit: 31 -> 33 addresses/clock across the hi word: no restart, no mixed step", kerr, 0);
    keep_run(40'h01_1800_0000, 33, 35, 1234, 3000);
    check("no restart bit: 33 -> 35 addresses/clock mid-cycle: no restart, no mixed step", kerr, 0);
    settle; apply_run(35, 0); check("apply without the restart bit: the phase runs on", kerr, 0);
    restart_bit = 1; settle; apply_run(35, 0);
    check("apply with the restart bit: the phase restarts once (two clocks at point 0)", kerr == 2 && kidx0 == 0, 1);
    `F_GEN_BURST_COUNT = 3; settle; apply_run(35, 1); check("plain: a burst command changes nothing", kerr, 0);
    // ---- additive noise on a constant table (code 8192 without noise). Level k: every code within
    // +-(510 >> (7 - k)) + 1 of 8192, the spread uses at least half of that, the mean stays within
    // a quarter of it, consecutive codes differ at most clocks (successive samples uncorrelated);
    // level 0: every code exactly 8192
    fill(14'h2000); upload_nat(1, 1); `F_GEN_GAIN = 16'hFFFF; `F_GEN_ON = 1; `F_GEN_BURST_COUNT = 1; settle; settle;
    noise_cap(0, 2000);
    check("noise level 0: 2000 clocks all exactly 8192", (nz_min == 8192) && (nz_max == 8192), 1);
    for (kk = 1; kk <= 7; kk = kk + 1) begin
      noise_cap(kk, 2000); nz_lim = (510 >> (7 - kk)) + 1;
      $sformat(win_label, "noise level %0d: codes within 8192 +- %0d", kk, nz_lim);
      check(win_label, (nz_min >= 8192 - nz_lim) && (nz_max <= 8192 + nz_lim), 1);
      $sformat(win_label, "noise level %0d: every code = the model of the sequence", kk);
      check(win_label, nz_err, 0);
      $sformat(win_label, "noise level %0d: spread >= %0d (min %0d max %0d)", kk, nz_lim / 2, nz_min, nz_max);
      check(win_label, (nz_max - nz_min) >= nz_lim / 2, 1);
      $sformat(win_label, "noise level %0d: mean within %0d of 8192 (sum %0d)", kk, nz_lim / 4, nz_sum - 2000 * 8192);
      check(win_label, ((nz_sum - 2000 * 8192) / 2000 <= nz_lim / 4) && ((2000 * 8192 - nz_sum) / 2000 <= nz_lim / 4), 1);
    end
    $display("INFO noise level 7: min %0d max %0d, %0d of 2000 clocks change", nz_min, nz_max, nz_chg);
    check("noise level 7: successive codes differ in most clocks (>= 1500 of 2000)", nz_chg >= 1500, 1);
    // saturation: table at full scale / zero at level 7 (+-510): no wrap, the rails are reached
    fill(14'h3FFF); upload_nat(1, 1); settle; settle;
    noise_cap(7, 2000);
    check("noise level 7 at full scale: saturates at 16383 (no wrap), reaches the rail", (nz_min >= 16383 - 520) && (nz_top > 0), 1);
    check("noise level 7 at full scale: not every clock on the rail", nz_top < 1990, 1);
    fill(14'h0000); upload_nat(1, 1); settle; settle;
    noise_cap(7, 2000);
    check("noise level 7 at zero: saturates at 0 (no wrap), reaches the rail", (nz_max <= 520) && (nz_bot > 0), 1);
    // level back to 0 after noise: the burst stream is exact again (clock-for-clock the noise-free
    // stream)
    for (u = 0; u < 1024; u = u + 1) pat[u] = u * 16 + 8;
    upload_nat(0, 1); `F_GEN_MODE = 4'h0; `F_GEN_PHASE = 40'h40_0000_0000; `F_GEN_BURST_COUNT = 3; `F_GEN_BURST_PERIOD = 400 - 1; settle; settle;
    `F_GEN_MODE = 4'h3; settle;
    -> fire_ev; burst_run(3, 2, 400, 3000, -1);
    check("noise level 0 after noise: manual burst of 3 cycles exact, then point 0", berr, 0);
    `F_GEN_MODE = 4'h0; settle;

    // ---- ramp (docs/42, section Ramp), on the table of the burst rows. The model follows the phase from an apply with the restart bit
    // on; the later applies are without it: the phase runs on
    `F_GEN_BURST_COUNT = 1; ramp_random(128); ramp_load(128);
    ramp_rows(40'h00_F812_3456, 16'h8000, 8, 1, 128); `F_GEN_MODE = 6'h00; settle; restart_bit = 0; ramp_watch(1);
    repeat (3000) @(posedge clk); -> apply_ev; repeat (3000) @(posedge clk);
    check("ramp off: slope table loaded, step and gain stay", rm_verr == 0 && rm_cerr == 0 && rm_moves == 0, 1);
    // two values in turn, 20 clocks each: the step across the phase hi word, both ways, and the
    // gain in the same clock
    ramp_watch(0); ramp_slope(0, 40'h10_0000_0000, 24'h7FF000); ramp_slope(1, 40'h0, 24'h0); ramp_load(2);
    ramp_rows(40'h00_F800_0000, 16'h8000, 20, 1, 2); settle;
    rm_pa = {40'h00_F800_0000, 16'h8000}; rm_pb = {40'h01_0800_0000, 16'h87FF}; ramp_watch(1); repeat (4000) @(posedge clk);
    check("ramp: step and gain change together, no third pair of values, across the hi word", rm_pair == 0 && rm_moves > 190, 1);
    check("ramp: every clock plays the old or the new step and gain", rm_cerr, 0);
    ramp_watch(0); `F_GEN_MODE = 6'h00; settle;
    // random slopes: every carry between the words, the shortest tick (8 clocks), several table
    // ends
    ramp_random(5); ramp_load(5); ramp_rows(40'h01_2345_6789, 16'hC123, 8, 3, 5); settle; ramp_watch(1);
    n = 0; for (i = 0; i < 4000; i = i + 1) begin
      @(negedge clk); n = n + (rm_first && rm_seg == 0 && (dut.ramp.step != 40'h01_2345_6789 || dut.ramp.gain != 16'hC123)); end
    check("ramp wrap: step = gen_phase, gain = gen_gain", n == 0 && rm_wraps > 30, 1);
    check("ramp wrap: every clock exact, the phase runs on", rm_cerr + rm_verr, 0);
    // an apply in every clock of a tick and in the last tick of the table: the first segment again,
    // with the new rows
    n = 0; for (kk = 0; kk < 130; kk = kk + 1) begin
      ramp_rows(40'h01_2345_6789 + kk * 65537, 16'hC123 - kk, 8, 3, 5); -> apply_ev; repeat (120 + 16 + kk) @(posedge clk);
      n = n + (rm_moves < 10); end
    check("ramp: an apply starts it over with the new values", rm_cerr + rm_verr + n, 0);
    ramp_rows(40'h00_4567_89AB, 16'hFFFF, 8, 3, 5); `F_GEN_MODE = 6'h00; -> apply_ev; repeat (3000) @(posedge clk);
    check("ramp: an apply with the ramp bit 0 stops it at the applied values", rm_cerr + rm_verr == 0 && rm_moves == 0
          && dut.ramp.step == 40'h00_4567_89AB && dut.ramp.gain == 16'hFFFF, 1);
    ramp_watch(0); ramp_random(128); ramp_load(128); ramp_rows(40'h02_0000_0001, 16'h9000, 13, 2, 128); settle; ramp_watch(1);
    repeat (8000) @(posedge clk);
    check("ramp: 128 segments, 13 clocks per tick: every clock exact", rm_cerr + rm_verr == 0 && rm_wraps > 1, 1);
    ramp_watch(0); `F_GEN_MODE = 6'h00; settle;
    // ramp and Burst together (gen_mode 6'h21, automatic): the ramp runs through the bursts and the
    // idle time between them (idle holds the phase at 0, not the step); every clock the step and
    // the gain are the model's, and the code is the model's output stage on the index of the burst
    // gate (the gate itself: the burst rows)
    ramp_random(8); ramp_load(8); `F_GEN_BURST_COUNT = 3; `F_GEN_BURST_PERIOD = 3000 - 1;
    ramp_rows(40'h01_2345_6789, 16'hC123, 8, 3, 8); `F_GEN_MODE = 6'h21; rm_burst = 1; settle; ramp_watch(1);
    n = 0; kk = 0; nramp = 0; for (i = 0; i < 15000; i = i + 1) begin
      @(negedge clk); n = n + dut.timebase.burst_running; kk = kk + (!dut.timebase.burst_running && dut.timebase.index == 0);
      // nramp = bursts
      nramp = nramp + (dut.timebase.burst_running && !rm_pr); rm_pr = dut.timebase.burst_running; end
    check("ramp + burst: 5 bursts (period 3000), idle between them, the ramp goes on", nramp == 5 && n > 50 && kk > 10000 && rm_wraps > 30, 1);
    check("ramp + burst: step, gain and every clock exact", rm_cerr + rm_verr, 0);
    // the phase of the model starts again with the apply
    ramp_watch(0); rm_burst = 0; `F_GEN_MODE = 6'h00; `F_GEN_BURST_COUNT = 1; restart_bit = 1; settle; restart_bit = 0;
    if (!quick) begin
      rf = $fopen("mcu/testdata/gen_ramp.txt", "r"); rf_case = 0; rf_c = "#";
      if (rf != 0) begin
        while (rf_c == "#") begin rf_n = $fgetc(rf); rf_c = rf_n; if (rf_c == "#") rf_n = $fgets(rf_line, rf); end
        while (rf_c == "C") begin
          rf_n = $fscanf(rf, " %h %h %h %h %h %h\n", rf_a, rf_b, rf_d, rf_e, rf_f, rf_g); rf_segs = rf_a; rf_ticks = rf_b;
          rf_step0 = rf_d; rf_gain0 = rf_e; rf_span = rf_f; rf_gspan = rf_g; rf_case = rf_case + 1;
          for (rf_seg = 0; rf_seg < rf_segs; rf_seg = rf_seg + 1) begin
            rf_n = $fscanf(rf, "S %h %h %h %h %h %h\n", rf_a, rf_b, rf_d, rf_e, rf_f, rf_g);
            rm_word[4 * rf_seg] = rf_a; rm_word[4 * rf_seg + 1] = rf_b; rm_word[4 * rf_seg + 2] = rf_d; rm_word[4 * rf_seg + 3] = rf_e;
            rf_step[rf_seg] = rf_f; rf_gain[rf_seg] = rf_g;
          end
          ramp_load(rf_segs); ramp_rows(rf_step0, rf_gain0, 8, rf_ticks, rf_segs); -> apply_ev; repeat (4) @(posedge clk);
          rf_seen = 0; rf_serr = 0; rf_gerr = 0; rf_lseen = 0; rf_lerr = 0; ramp_watch(1); repeat (8 * rf_ticks * rf_segs + 100) @(posedge clk);
          $sformat(win_label, "ramp table %0d of mod_step: step within 0.1 %% of the span at each segment end", rf_case);
          check(win_label, rf_serr == 0 && rf_seen == rf_segs - 1, 1);
          $sformat(win_label, "ramp table %0d of mod_step: gain within 0.1 %% of the span and 1 unit at each segment end", rf_case);
          check(win_label, rf_gerr == 0 && rf_seen == rf_segs - 1, 1);
          $sformat(win_label, "ramp table %0d of mod_step: step and gain at the end of the last segment within 0.1 %% of the span", rf_case);
          check(win_label, rf_lerr == 0 && rf_lseen == 1, 1);
          $sformat(win_label, "ramp table %0d of mod_step: every clock exact", rf_case); check(win_label, rm_cerr + rm_verr, 0);
          ramp_watch(0); `F_GEN_MODE = 6'h00; settle; rf_n = $fgetc(rf); rf_c = rf_n;
        end
        $fclose(rf);
      end
      check("ramp tables of mod_step read: Sweep Lin, Log up, Log down, AM, FM", rf_case, 5);
    end
    restart_bit = 1;
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
