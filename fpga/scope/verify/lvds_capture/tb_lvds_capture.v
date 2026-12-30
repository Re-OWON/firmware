// lvds_capture bench (docs/developer/50-lvds-board.md, sections 2, 3 and 5): the emitted capture
// part behind a model of the 16 pad registers. The lane clock has a phase, a rate and a jitter of
// its own against the core clock and can be stopped. Sample i of the ADC (4 per lane clock) is
//   RAMP     group A = i, group B = i ^ 55h, 8 bits each: the two lowest bits of group A are the
//            place of the sample in its word, and one core clock is a step of 4
//   PATTERN  every fifth sample the other byte of the pair: pair_a on group A, pair_b on group B. With
//            complements, as here, all lanes of a group turn over together
//   WORDS    lane 3 of each group changes from one word to the next and never inside a word
//   DEAD     all lanes 0
// Lane `late` (99 = none) carries its bits one sample late. In word `error_word` alone lane 3 of
// group A has one wrong sample. With `on_pads` the words come from 16 models of the lane pads instead,
// which take the same samples one by one from their pins.
`timescale 1ns/1fs
module tb_lvds_capture;
  localparam RAMP = 0, PATTERN = 1, WORDS = 2, DEAD = 3;
  localparam LOCK_STABLE = 2048, SETTLE = LOCK_STABLE + 60;   // core clocks from the lock to the link
  reg clk = 0, lane_ideal = 0, lane_clk = 0, lane_on = 0;
  real lane_half = 4.0, phase = 0.0;
  always #4 clk = ~clk;                                   // core 125 MHz
  always begin : ideal #(lane_half) lane_ideal = ~lane_ideal; end
  // 0.256 ns of jitter, centred on the phase; the 8 ns in front keep the delay positive
  always @(lane_ideal) lane_clk <= #(7.872 + phase + ($random & 255) * 0.001) lane_ideal & lane_on;

  // ---- the pad registers
  integer i = 0, mode = RAMP, late = 99, error_word = -1, n, s;
  reg [63:0] lanes = 0, next;
  reg [15:0] pair_a = 16'hc5_3a, pair_b = 16'h9a_65;
  function lane_bit(input integer lane, input integer at);
    reg [7:0] value;
    begin
      case (mode)
        RAMP: value = lane < 8 ? at : at ^ 8'h55;
        PATTERN: value = (lane < 8 ? pair_a : pair_b) >> ((at / 5) % 2 ? 8 : 0);
        WORDS: value = (at / 4) % 2 ? 8'h08 : 8'h00;
        default: value = 0;
      endcase
      lane_bit = value[lane % 8];
    end
  endfunction
  always @(posedge lane_clk) begin
    for (n = 0; n < 16; n = n + 1) for (s = 0; s < 4; s = s + 1)
      next[4 * n + s] = lane_bit(n, 1000 + i + s - (late == n));
    if (i / 4 == error_word) next[4 * 3 + 1] = ~next[4 * 3 + 1];
    lanes <= next;
    i <= i + 4;
  end

  // ---- the pads: 1:4 registers with link_reset on their reset. lane_clk is the word clock, both edges of
  // lane_fast take a sample, `fast_late` ns after the edges of lane_clk; the pins change 1 ns after an edge
  reg link_reset = 1, on_pads = 0, lane_fast = 0;
  real fast_late = 0.0;
  integer sent = 0, pin;
  reg [15:0] pins = 0;
  wire [63:0] pad_lanes;
  always @(lane_clk) if (on_pads) begin lane_fast <= #(fast_late) 1; lane_fast <= #(fast_late + 2.0) 0; end
  always @(lane_fast) if (on_pads) begin
    sent = sent + 1;
    for (pin = 0; pin < 16; pin = pin + 1) pins[pin] <= #1 lane_bit(pin, 1000 + sent);
  end
  genvar g;
  generate for (g = 0; g < 16; g = g + 1) begin : pads
    EG_PHY_PAD #(.IDDRMODE("DDRX2"), .INCEMUX("1"), .INRSTMUX("RST")) pad (.ipad(pins[g]), .rst(link_reset),
      .isclk(lane_fast), .ipclk(lane_clk & on_pads), .diq(pad_lanes[4 * g +: 4]));
  end endgenerate

  // ---- the block
  reg lock = 0, lane_clear = 0, take_snap = 0;
  reg [2:0] pick = 0, snap_word = 0;
  reg [1:0] solo = 0;                                     // 1 = only CH1 on, 2 = only CH2
  wire [2:0] status;
  wire [63:0] snap;
  wire [8:0] align_a, align_b;
  wire [15:0] rate;
  wire [7:0] a, b;
  lvds_capture dut(.clk(clk), .rst(1'b0), .lane_word_clk(lane_clk), .lanes(on_pads ? pad_lanes : lanes),
    .pll0_lock(lock), .link_reset(link_reset), .lane_pick(pick), .solo(solo),
    .snap_word(snap_word), .cmd_lane_clear(lane_clear),
    .cmd_lane_snap(take_snap), .link_status(status), .lane_snap__0(snap[15:0]), .lane_snap__1(snap[31:16]),
    .lane_snap__2(snap[47:32]), .lane_snap__3(snap[63:48]), .lane_align_a(align_a), .lane_align_b(align_b), .link_rate(rate),
    .adc__a(a), .adc__b(b));

  // number of the word that the lane check has before it in the clear clock
  integer in_lanes = 0, in_word = 0, cleared_word = 0;
  always @(posedge lane_clk) begin
    if (dut.clear_request_far != dut.clear_answer) cleared_word <= in_word;
    in_word <= in_lanes; in_lanes <= i / 4;
  end

  integer ok = 0, bad = 0;
  task check(input [255:0] what, input integer got, input integer exp);
    if (got == exp) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s got %0d exp %0d", what, got, exp); end
  endtask

  // ---- the ramp at the output, every core clock while `watch`
  reg watch = 0, watched = 0;
  wire [7:0] ramp = pick[2] ? b : a, other = pick[2] ? a : b;
  reg [7:0] ramp_before;
  reg signed [5:0] words_off;                             // words lost (> 0) or repeated (< 0)
  integer jumps, jump_max, pair_bad, pick_bad;
  always @(posedge clk) begin
    watched <= watch; ramp_before <= ramp;
    if (watch && !watched) begin jumps = 0; jump_max = 0; pair_bad = 0; pick_bad = 0; end
    if (watch) begin
      if (other !== (ramp ^ 8'h55)) pair_bad = pair_bad + 1;
      if (ramp[1:0] !== pick[1:0]) pick_bad = pick_bad + 1;
    end
    if (watch && watched && ramp !== ramp_before + 8'd4) begin
      words_off = (ramp - ramp_before - 8'd4) >> 2;
      jumps = jumps + 1;
      if (words_off > jump_max) jump_max = words_off;
      if (-words_off > jump_max) jump_max = -words_off;
    end
  end
  // ---- one channel on: both outputs as the count of its own group, `a` = the count of the clock
  // before + 4 at place pick[0] of the word, `b` two samples later
  wire [7:0] own_code = pick[2] ^ solo[1] ? 8'h55 : 8'h00;
  wire [7:0] own_a = a ^ own_code, own_b = b ^ own_code;
  reg [7:0] own_before;
  integer own_first_bad, own_second_bad;
  always @(posedge clk) begin
    own_before <= own_a;
    if (watch && !watched) begin own_first_bad = 0; own_second_bad = 0; end
    if (watch) begin
      if (own_a[1:0] !== {1'b0, pick[0]} || (watched && own_a !== own_before + 8'd4)) own_first_bad = own_first_bad + 1;
      if (own_b !== own_a + 8'd2) own_second_bad = own_second_bad + 1;
    end
  end
  task run(input integer clocks);
    begin watch = 1; repeat (clocks) @(negedge clk); watch = 0; repeat (2) @(negedge clk); end
  endtask
  task clocks(input integer count); repeat (count) @(negedge clk); endtask
  task clear; begin lane_clear = 1; clocks(1); lane_clear = 0; clocks(40); end endtask
  // the snapshot is complete 11 clocks after the strobe
  task shoot; begin take_snap = 1; clocks(1); take_snap = 0; clocks(12); end endtask
  task read_snap(output [511:0] words); integer w;           // n belongs to the pad registers
    begin
      for (w = 0; w < 8; w = w + 1) begin snap_word = w; clocks(2); words[64 * w +: 64] = snap; end
      snap_word = 0; clocks(2);
    end
  endtask
  reg [7:0] first, sample_a, sample_b;
  // samples of the snapshot that are not one more than the sample before, or differ between the groups
  task snap_order(input [511:0] words, output integer wrong);
    begin
      wrong = 0;
      for (s = 0; s < 32; s = s + 1) begin
        for (n = 0; n < 8; n = n + 1) begin
          sample_a[n] = words[64 * (s / 4) + 4 * n + s % 4]; sample_b[n] = words[64 * (s / 4) + 32 + 4 * n + s % 4];
        end
        if (s == 0) first = sample_a;
        if (sample_a !== ((first + s) & 8'hff) || sample_b !== (sample_a ^ 8'h55)) wrong = wrong + 1;
      end
    end
  endtask
  task lane_clock(input on); begin @(negedge lane_ideal) lane_on = on; clocks(4); end endtask
  // phase 0.0 = edges of both clocks at the same time, whatever the lane clock did before
  task align; begin @(posedge clk) disable ideal; lane_ideal = 1; end endtask
  // the order of the firmware: link_reset 1, new clock, link_reset 0, lock
  task restart(input real new_phase, input real new_half);
    begin
      link_reset = 1; clocks(4); lock = 0; lane_clock(0);
      phase = new_phase; lane_half = new_half; align; clocks(8);
      lane_clock(1); clocks(20); link_reset = 0; clocks(10); lock = 1; clocks(SETTLE);
    end
  endtask
  // words in 32768 core clocks, from a window that began after the call
  task next_rate; begin repeat (2) @(posedge dut.rate_window_end); clocks(2); end endtask
  // a window may begin or end one word late
  task check_rate(input [255:0] what, input integer exp);
    check(what, rate >= exp - 1 && rate <= exp + 1 ? exp : rate, exp);
  endtask
  task all_quiet(input [255:0] what);                     // AdcIn and the lane rows
    begin check(what, {a, b} != 0, 0); check(what, snap != 0, 0); check(what, {align_a, align_b} != 0, 0); end
  endtask

  integer k, errors, seen;
  reg [511:0] kept, again;

  initial begin #20_000_000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line

  initial begin
    // ---- no lane clock since power-up: in reset, then released
    clocks(50); check("rate before a window", rate, 0); check("dead rows", status, 0); all_quiet("dead rows");
    link_reset = 0; clocks(20); clear; clear; shoot;
    check("dead rows", status, 0); all_quiet("dead rows");
    // ---- the clock starts after the release
    lane_clock(1); clocks(SETTLE); check("no lock rows", status, 0); all_quiet("no lock rows");
    lock = 1; clocks(SETTLE); run(1000);
    check("late clock", jumps + pair_bad, 0); check("late clock", status, 1);

    // ---- PLL0 settles: the lock toggles and the lane clock is off its rate. No stretch of lock is
    // long enough, the last one short of it by 48 clocks
    link_reset = 1; clocks(4); lock = 0; clocks(4); link_reset = 0;
    for (k = 0; k < 40; k = k + 1) begin
      lane_half = k % 2 ? 3.2 : 4.9; lock = 1; clocks(3 + (7 * k) % 50); lock = 0; clocks(2 + k % 5);
    end
    lock = 1; clocks(LOCK_STABLE - 48); check("settle status", status, 1); all_quiet("settle rows");
    lock = 0; clocks(1); lane_half = 4.0; lock = 1;
    clocks(LOCK_STABLE - 48); check("settle status", status, 1); all_quiet("settle rows");
    clocks(108); run(1000); check("again ramp", jumps + pair_bad + pick_bad, 0); check("settle status", status, 1);

    // ---- sample k of each word, the groups on their channels
    for (k = 0; k < 8; k = k + 1) begin
      pick = k; clocks(4); run(300);
      check("pick sample", pick_bad, 0); check("pick groups", pair_bad, 0); check("pick sample", jumps, 0);
    end
    // the groups by their absolute value: group A stands still at 0, 1, .. only on its own channel
    pick = 0; clocks(4); check("swap", a[1:0], 0); check("swap", b[1:0], 1);
    pick = 4; clocks(4); check("swap", a[1:0], 1); check("swap", b[1:0], 0);
    // one channel on, lane_pick bit 1 has no say; both off as both on
    for (k = 0; k < 16; k = k + 1) begin
      pick = k; solo = k < 8 ? 1 : 2; clocks(4); run(300);
      check("solo first sample", own_first_bad, 0); check("solo second sample", own_second_bad, 0);
    end
    pick = 6; solo = 3; clocks(4); run(300); check("both off", jumps + pair_bad + pick_bad, 0);
    solo = 0; pick = 1;

    // ---- the ramp in order at eight phases, the clock running before the release
    for (k = 0; k < 8; k = k + 1) begin
      restart(k * 1.0, 4.0); run(10000);
      check("phase ramp", jumps, 0); check("phase ramp", pair_bad + pick_bad, 0); check("phase status", status, 1);
    end

    // edges at the same time: the count is seen one step early or late, also at the start
    for (k = 0; k < 16; k = k + 1) begin
      restart(0.0, 4.0); run(200);
      check("phase ramp", jumps + pair_bad + pick_bad, 0); check("phase status", status, 1);
    end

    // ---- the write count has no reset: it stands at 5, then 13 when the clock starts. The two are half
    // its range apart, so a read count that does not come from it is off by more than the store has room
    for (k = 5; k < 16; k = k + 8) begin
      link_reset = 1; clocks(4); lane_clock(0); dut.write_count = k; restart(3.0, 4.0); run(200);
      check("count start", jumps + pair_bad + pick_bad, 0); check("count start", status, 1);
    end

    // ---- through the pads: lane_fast and lane_clk rise together, then lane_clk 1 ns later. Which 4 samples
    // share a word is not fixed here, their order is
    on_pads = 1;
    for (k = 0; k < 2; k = k + 1) begin
      fast_late = k ? 3.0 : 0.0; restart(3.0, 4.0); run(2000);
      check("pad order", jumps + pair_bad, 0); check("pad order", status, 1);
      shoot; read_snap(kept); snap_order(kept, errors); check("pad order", errors, 0);
    end
    on_pads = 0;

    // ---- 100 ppm slow, then fast: a slip every 20000 to 40000 clocks, whole words lost or repeated
    for (k = 0; k < 2; k = k + 1) begin
      restart(3.0, k ? 3.9996 : 4.0004); run(5000);
      check("phase status", {status, jumps != 0}, 4'b0010);
      run(45000);
      check("drift slip", status, 5);
      check("drift goes on", jumps >= 1 && jumps <= 3, 1);
      check("drift words", jump_max <= 3, 1);
      check("drift words", pair_bad + pick_bad, 0);
    end
    link_reset = 1; clocks(10); check("reset slip", status, 1); all_quiet("reset rows");

    // ---- the rate: equal, 100 ppm fast and slow (3.3 words), above twice (68985 words, over the
    // limit), half with no lock, stopped
    restart(3.0, 4.0); next_rate; check_rate("rate equal", 32768);
    restart(3.0, 3.9996); next_rate; check("rate fast", rate == 32771 || rate == 32772, 1);
    restart(3.0, 4.0004); next_rate; check("rate slow", rate == 32765 || rate == 32764, 1);
    restart(3.0, 1.9); next_rate; check("rate limit", rate, 65535);
    // half the rate with the link up: words arrive, so it is a slip and not a stopped clock
    restart(3.0, 8.0); check("half slip", status, 5); next_rate; check_rate("rate half", 16384);
    lock = 0; next_rate; check_rate("rate half", 16384);
    restart(3.0, 4.0); next_rate; check_rate("rate equal", 32768);
    lane_clock(0); next_rate; check("rate stopped", rate, 0);

    // ---- the snapshot: 8 words in a row = 32 samples of every lane, kept until the next strobe
    restart(5.0, 4.0); shoot; restart(5.0, 4.0);            // that one ended with its link
    read_snap(kept); check("snap before", kept != 0, 0);
    for (k = 0; k < 2; k = k + 1) begin
      shoot; read_snap(kept); snap_order(kept, errors);
      check("snap in order", errors + first[1:0], 0);
      clocks(101); read_snap(again); check("snap kept", again === kept, 1);
    end
    // no word of the old snapshot beside a new one: 0 until all 8 are taken
    take_snap = 1; clocks(1); take_snap = 0; clocks(4); check("snap taken", snap != 0, 0);
    clocks(8); read_snap(again); errors = 0;
    for (n = 0; n < 8; n = n + 1) if (again[64 * n +: 64] === kept[64 * n +: 64]) errors = errors + 1;
    check("snap next", errors, 0);

    // ---- the lane check
    check("check stays", align_a[7:1] != 0 && align_b[7:1] != 0, 1);
    mode = PATTERN; clocks(20); check("check stays", align_a[7:1] != 0 && align_b[7:1] != 0, 1);
    clear; clocks(200); check("check clear", align_a, 9'h100); check("check clear", align_b, 9'h100);
    for (k = 0; k < 16; k = k + 1) begin
      late = k; clocks(20); clear; clocks(200);
      // lane 0 late is seen as every other lane of the group being off
      check("check late", align_a, k == 0 ? 9'h1fe : k < 8 ? 9'h100 | 1 << k : 9'h100);
      check("check late", align_b, k == 8 ? 9'h1fe : k > 8 ? 9'h100 | 1 << (k - 8) : 9'h100);
    end
    // bytes that are no complements, on a good link. Group A 3Ah and CCh: bits 0 and 3 are equal, so lane 0
    // never turns (toggle bit 0), nor does lane 3, and the other lanes change against it. Group B 65h
    // and BAh: bit 5 is equal, lane 5 alone stands still
    late = 99; pair_a = 16'hcc_3a; pair_b = 16'hba_65; clocks(20); clear; clocks(200);
    check("check pair", align_a, 9'h0f6); check("check pair", align_b, 9'h120);
    pair_a = 16'hc5_3a; pair_b = 16'h9a_65; clocks(20);
    // one wrong sample around the clear: it counts from the word after the clear clock on
    seen = 0;
    for (k = 0; k < 12; k = k + 1) begin
      error_word = i / 4 - 2 + k; clear;
      check("clear word", align_a, error_word > cleared_word ? 9'h108 : 9'h100);
      if (error_word == cleared_word) seen = seen + 1;
    end
    check("clear word", seen, 1);
    mode = DEAD; clocks(20); clear; clocks(200);
    check("check dead", {align_a, align_b}, 0);
    mode = WORDS; clocks(200); check("check words", {align_a, align_b}, {9'h008, 9'h008});
    // link_reset empties it without a strobe
    mode = RAMP; clocks(20); link_reset = 1; clocks(4); all_quiet("reset rows");
    mode = PATTERN; clocks(20); link_reset = 0; clocks(SETTLE + 140);
    check("check reset", {align_a, align_b}, {9'h100, 9'h100});

    // ---- the clock stops, first with a lock that does not notice, and comes back
    mode = RAMP; clocks(20); shoot; check("snap next", snap != 0 && align_a != 0 && status == 1, 1);
    lane_clock(0); clocks(30); check("stop lock", status, 5); all_quiet("stop rows");
    lock = 0; clocks(10); check("stop lock", status, 6); shoot; all_quiet("stop rows");
    lane_clock(1); clocks(40); all_quiet("stop rows"); lock = 1; clocks(SETTLE);
    read_snap(kept); check("stop rows", kept != 0, 0); run(10000);
    check("again ramp", jumps + pair_bad + pick_bad, 0); check("again ramp", status, 7);
    shoot; check("snap next", snap != 0, 1);
    // the strobe clears both bits with the link up; a lock lost after it counts again
    clear; check("clear status", status, 1); run(300); check("clear status", {status, jumps != 0}, 4'b0010);
    lock = 0; clocks(10); lock = 1; clocks(SETTLE); check("clear status", status, 3);
    link_reset = 1; clocks(10); check("reset lost", status, 1);

    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
