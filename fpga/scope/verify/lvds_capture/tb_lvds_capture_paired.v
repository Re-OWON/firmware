// lvds_capture bench for 8 samples a word (docs/developer/51-lvds-board-2202.md, Capture part): the
// capture part emitted with samples=8 behind a model of the 16 pad registers on `lane_pad`. The two
// lane clocks come from one source with a phase, a rate and a jitter of its own against the core
// clock. Sample i of the ADC (4 per clock of `lane_pad`, 8 per core clock) is
//   RAMP     group A = i, group B = i ^ 55h, 8 bits each: one core clock is a step of 8, a step of the
//            read position one more or less
//   PATTERN  every fifth sample the other byte of the pair, complements: all lanes of a group turn together
// Lane `late` (99 = none) carries its bits one sample late.
`timescale 1ns/1fs
module tb_lvds_capture_paired;
  localparam RAMP = 0, PATTERN = 1;
  localparam LOCK_STABLE = 2048, SETTLE = LOCK_STABLE + 60;   // core clocks from the lock to the link
  localparam STEP_WAIT = 256;                             // core clocks between two steps, at least
  localparam REST = 8 * STEP_WAIT;                        // after these the read position is at rest
  reg clk = 0, pad_ideal = 0, pad_clk = 0, word_clk = 0, lane_on = 0, second = 0;
  real pad_half = 2.0, phase = 0.0, edge_late, word_late = 0.5;
  always #4 clk = ~clk;                                   // core 125 MHz
  always begin : ideal #(pad_half) pad_ideal = ~pad_ideal; end
  // 0.256 ns of jitter, centred on the phase; the 8 ns in front keep the delay positive. Every second
  // rising edge of lane_pad is one of lane_word, which comes word_late after it: 0.5 ns late or early,
  // the phase between the two outputs of PLL0 in either direction
  always @(pad_ideal) begin
    edge_late = 7.872 + phase + ($random & 255) * 0.001;
    pad_clk <= #(edge_late + 0.5) pad_ideal & lane_on;
    if (pad_ideal) begin second = ~second; word_clk <= #(edge_late + 0.5 + word_late) second & lane_on; end
  end

  // ---- the pad registers, on lane_pad
  integer i = 0, mode = RAMP, late = 99, n, s;
  reg [63:0] lanes = 0, next;
  function lane_bit(input integer lane, input integer at);
    reg [7:0] value;
    begin
      case (mode)
        RAMP: value = lane < 8 ? at : at ^ 8'h55;
        default: value = (lane < 8 ? 16'hc5_3a : 16'h9a_65) >> ((at / 5) % 2 ? 8 : 0);
      endcase
      lane_bit = value[lane % 8];
    end
  endfunction
  always @(posedge pad_clk) begin
    for (n = 0; n < 16; n = n + 1) for (s = 0; s < 4; s = s + 1)
      next[4 * n + s] = lane_bit(n, 1000 + i + s - (late == n));
    lanes <= next;
    i <= i + 4;
  end

  // ---- the block
  reg link_reset = 1, lock = 0, lane_clear = 0, take_snap = 0;
  reg [3:0] pick = 0;                                     // [2] groups swapped, [3] pad word of the snapshot
  reg [2:0] snap_word = 0;
  reg [1:0] solo = 0;                                     // 1 = only CH1 on, 2 = only CH2
  wire [2:0] status;
  wire [63:0] snap;
  wire [8:0] align_a, align_b;
  wire [15:0] rate;
  wire [7:0] a, b;
  lvds_capture dut(.clk(clk), .rst(1'b0), .lane_pad_clk(pad_clk), .lane_word_clk(word_clk), .lanes(lanes),
    .pll0_lock(lock), .link_reset(link_reset), .lane_pick(pick), .solo(solo),
    .snap_word(snap_word), .cmd_lane_clear(lane_clear),
    .cmd_lane_snap(take_snap), .link_status(status), .lane_snap__0(snap[15:0]), .lane_snap__1(snap[31:16]),
    .lane_snap__2(snap[47:32]), .lane_snap__3(snap[63:48]), .lane_align_a(align_a), .lane_align_b(align_b), .link_rate(rate),
    .adc__a(a), .adc__b(b));

  // ---- what crosses between lane_word and lane_pad is at rest ROOM ns before and after the edge that
  // takes it: the pair of pad words at the rising edge of lane_word, the turn of the word clock at the
  // falling edge of lane_pad. ROOM = half a clock of lane_pad (2 ns) less the phase (0.5 ns) and the
  // jitter of this bench. tight: edges with less
  localparam real ROOM = 1.2;
  real pair_at = 0.0, turn_at = 0.0, word_at = 0.0, fall_at = 0.0;
  integer tight = 0;
  always @(dut.pair) begin pair_at = $realtime; if ($realtime - word_at < ROOM) tight = tight + 1; end
  always @(posedge word_clk) begin word_at = $realtime; if ($realtime - pair_at < ROOM) tight = tight + 1; end
  always @(dut.word_turn) begin turn_at = $realtime; if ($realtime - fall_at < ROOM) tight = tight + 1; end
  always @(negedge pad_clk) begin fall_at = $realtime; if ($realtime - turn_at < ROOM) tight = tight + 1; end

  integer ok = 0, bad = 0;
  task check(input [255:0] what, input integer got, input integer exp);
    if (got == exp) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s got %0d exp %0d", what, got, exp); end
  endtask

  // ---- the ramp at the output, every core clock while `watch`. steps_up / steps_down: clocks with one
  // sample more / less than a word; jumps: any other distance, so a sample lost or doubled beside a
  // step; near: steps less than STEP_WAIT clocks after the one before; pair_bad: the other channel is
  // not the same sample of the other group. With one channel on the ramp is that of its own group on `a`.
// ahead: how far the output is ahead of an even time base of the rate of the ADC, in samples: the
// steps taken less the drift of the two clocks since the start of the run; its span is ahead_max - ahead_min
  wire [7:0] own_code = pick[2] ^ solo[1] ? 8'h55 : 8'h00;
  wire one_on = solo == 1 || solo == 2;
  wire [7:0] ramp = one_on ? a ^ own_code : pick[2] ? b : a;
  wire [7:0] other = one_on ? b ^ own_code : (pick[2] ? a : b) ^ 8'h55;
  reg watch = 0, watched = 0;
  reg [7:0] ramp_before, distance;
  integer steps_up, steps_down, jumps, near, since, pair_bad, run_clocks;
  real ahead, ahead_min, ahead_max;
  always @(posedge clk) begin
    watched <= watch; ramp_before <= ramp;
    if (watch && !watched) begin
      steps_up = 0; steps_down = 0; jumps = 0; near = 0; pair_bad = 0; since = STEP_WAIT;
      run_clocks = 0; ahead_min = 0.0; ahead_max = 0.0; tight = 0;
    end
    if (watch && other !== ramp) pair_bad = pair_bad + 1;
    if (watch && watched) begin
      distance = ramp - ramp_before; since = since + 1;
      if (distance == 8'd9 || distance == 8'd7) begin
        if (distance == 8'd9) steps_up = steps_up + 1; else steps_down = steps_down + 1;
        if (since < STEP_WAIT) near = near + 1;
        since = 0;
      end else if (distance !== 8'd8) jumps = jumps + 1;
      run_clocks = run_clocks + 1;
      ahead = steps_up - steps_down - run_clocks * 8 * (2.0 / pad_half - 1.0);
      if (ahead < ahead_min) ahead_min = ahead;
      if (ahead > ahead_max) ahead_max = ahead;
    end
  end
  task run(input integer clocks);
    begin watch = 1; repeat (clocks) @(negedge clk); watch = 0; repeat (2) @(negedge clk); end
  endtask
  task clocks(input integer count); repeat (count) @(negedge clk); endtask
  task clear; begin lane_clear = 1; clocks(1); lane_clear = 0; clocks(40); end endtask
  // the snapshot is complete 11 clocks after the strobe
  task shoot; begin take_snap = 1; clocks(1); take_snap = 0; clocks(12); end endtask
  // both pad words of the 8 words: word w in bits 128w+127:128w, its earlier pad word low
  task read_snap(output [1023:0] words); integer w, half;
    begin
      for (w = 0; w < 8; w = w + 1) for (half = 0; half < 2; half = half + 1) begin
        snap_word = w; pick[3] = half; clocks(2); words[128 * w + 64 * half +: 64] = snap;
      end
      snap_word = 0; pick[3] = 0; clocks(2);
    end
  endtask
  reg [7:0] first, sample_a, sample_b, sample_before;
  // sample s of the snapshot, s = 0 .. 63 in the order of time, of both groups
  task snap_sample(input [1023:0] words, input integer at);
    for (n = 0; n < 8; n = n + 1) begin
      sample_a[n] = words[64 * (at / 4) + 4 * n + at % 4]; sample_b[n] = words[64 * (at / 4) + 32 + 4 * n + at % 4];
    end
  endtask
  // wrong: samples that are not one more than the sample before, or differ between the groups.
  // turned: words whose later pad word does not go on where the earlier one ends
  task snap_order(input [1023:0] words, output integer wrong, output integer turned);
    begin
      wrong = 0; turned = 0;
      for (s = 0; s < 64; s = s + 1) begin
        sample_before = sample_a; snap_sample(words, s);
        if (s == 0) first = sample_a;
        if (sample_a !== ((first + s) & 8'hff) || sample_b !== (sample_a ^ 8'h55)) wrong = wrong + 1;
        if (s % 8 == 4 && sample_a !== ((sample_before + 1) & 8'hff)) turned = turned + 1;
      end
    end
  endtask
  task lane_clock(input on); begin @(negedge pad_ideal) lane_on = on; clocks(4); end endtask
  // phase 0.0 = edges of both clocks at the same time, whatever the lane clock did before
  task align; begin @(posedge clk) disable ideal; pad_ideal = 1; end endtask
  // the order of the firmware: link_reset 1, new clock, link_reset 0, lock; then the read position at rest
  task restart(input real new_phase, input real new_half);
    begin
      link_reset = 1; clocks(4); lock = 0; lane_clock(0);
      phase = new_phase; pad_half = new_half; align; clocks(8);
      lane_clock(1); clocks(20); link_reset = 0; clocks(10); lock = 1; clocks(SETTLE + REST);
    end
  endtask

  integer k, errors, turns;
  reg [1023:0] kept;

  initial begin #8_000_000; $display("TIMEOUT"); $finish; end    // a void run: no RESULT line

  initial begin
    // ---- equal rates at eight phases of lane_word, the first with its edge and that of the core at the
    // same time (there the lead goes to and fro): the ramp without a step, each channel its group.
    // lane_word late and early in turn
    for (k = 0; k < 8; k = k + 1) begin
      word_late = k % 2 ? -0.5 : 0.5;
      restart(k * 1.0 - 0.5 - word_late, 2.0); run(6000);   // lane_word comes 0.5 + word_late after `phase`
      check("rest", steps_up + steps_down, 0); check("drift steps", jumps, 0);
      check("groups", pair_bad, 0); check("drift status", status, 1);
      check("crossing room", tight, 0);
    end

    // ---- the snapshot: 8 words in a row, read by their two pad words = 64 samples of every lane
    restart(3.0, 2.0); shoot; read_snap(kept); snap_order(kept, errors, turns);
    check("pair order", turns, 0); check("snap in a row", errors, 0);

    // ---- lane_pick bit 2: the groups on the other channels. A ramp of the wrong group does not go on by 8
    pick = 4; clocks(4); run(300); check("swap", jumps, 0); check("groups", pair_bad, 0);
    pick = 0; clocks(4); run(300); check("swap", jumps, 0);
    // ---- one channel on: both outputs carry the samples of its own group, swapped or not
    for (k = 0; k < 4; k = k + 1) begin
      solo = k % 2 ? 2 : 1; pick = k / 2 ? 4 : 0; clocks(4); run(300);
      check("solo group", jumps + pair_bad, 0);
    end
    solo = 0; pick = 0; clocks(4);

    // ---- the lane check sees a lane that is one sample late, in its own group only
    mode = PATTERN; clocks(20); clear; clocks(200);
    check("check late", align_a, 9'h100); check("check late", align_b, 9'h100);
    for (k = 0; k < 16; k = k + 1) begin
      late = k; clocks(20); clear; clocks(200);
      // lane 0 late is seen as every other lane of the group being off
      check("check late", align_a, k == 0 ? 9'h1fe : k < 8 ? 9'h100 | 1 << k : 9'h100);
      check("check late", align_b, k == 8 ? 9'h1fe : k > 8 ? 9'h100 | 1 << (k - 8) : 9'h100);
    end
    late = 99; mode = RAMP;

    // ---- the ADC 40 ppm fast, then slow: a word of drift in 25000 core clocks = 32 samples in this
    // run, taken in steps of one sample in the one direction, and no slip
    for (k = 0; k < 2; k = k + 1) begin
      word_late = k ? 0.5 : -0.5;
      restart(3.0, k ? 2.00008 : 1.99992); run(100000);
      check("drift steps", jumps, 0); check("drift steps", near, 0);
      check("drift direction", k ? steps_up : steps_down, 0);
      errors = k ? steps_down : steps_up;
      check("drift direction", errors >= 16 && errors <= 48, 1);
      check("groups", pair_bad, 0); check("drift status", status, 1);
      check("crossing room", tight, 0);
      $display("INFO %0s: %0d steps, time base off by a span of %0.2f samples", k ? "40 ppm slow" : "40 ppm fast",
               errors, ahead_max - ahead_min);
    end

    // ---- 600 ppm fast: more than the steps follow (488 ppm), so the lead leaves its range
    restart(3.0, 1.9988); run(60000);
    check("drift slip", status, 5);
    link_reset = 1; clocks(10); check("drift slip", status, 1);

    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
