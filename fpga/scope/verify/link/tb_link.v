// link (registers, capture part and set-up buses of the LVDS board) bench: the emitted `link`
// written over its stream by row address, its eight read rows as 16-bit words (emit.py packs the
// status record as the facade does). Addresses and bits: docs/developer/50-lvds-board.md, "Rows added
// to interface v3". Timing of the crossing: lvds_capture bench; of the frames: setup_bus bench.
// PAIRED: the block of the board with 8 samples a word; its pads run at 2 x lane_word.
// Lanes: a fixed pad word (`fixed`), or sample i of the ADC (4 per pad word)
//   RAMP     group A = i, group B = i ^ 55h
//   PATTERN  all lanes turn over together every fifth sample; lanes `late` carry it one sample late
`timescale 1ns/1ps

// keeps the last frame: a bit per rising clock edge while a select line is low
module frame_receiver #(parameter LINES = 1) (input data, input clock, input [LINES-1:0] select_n);
  reg [31:0] shift = 0, word = 0;
  reg [LINES-1:0] lines = 0;          // 1 = this line was low
  integer frames = 0;
  wire idle = &select_n;
  reg opened = 0;                     // the first edge to idle is the start of the simulation
  always @(negedge idle) begin opened = 1; shift = 0; #1 lines = ~select_n; end
  always @(posedge clock) if (!idle) shift = {shift[30:0], data};
  always @(posedge idle) if (opened) begin word = shift; frames = frames + 1; end
endmodule

module tb_link;
  localparam FIXED = 0, RAMP = 1, PATTERN = 2;
`ifdef PAIRED
  localparam PAD_WORDS = 2;                               // pad words in a word of `lane_word`
`else
  localparam PAD_WORDS = 1;
`endif
  localparam REST = 8 * 256;       // PAIRED: core clocks until the drift steps rest
  localparam SETTLE = 2048 + 60;                          // core clocks from the lock to the link
  reg clk = 0, lane_clk = 0;
  real lane_half = 4.0;
  initial begin #2; forever #4 clk = ~clk; end            // core 125 MHz, first edge after 6 ns
  initial begin #5; forever #(lane_half) lane_clk = ~lane_clk; end

  // ---- the pad registers. PAIRED: a pad word 0.05 ns after each edge of the lane clock, the
  // earlier one of a word after its rising edge (order of the edges: lvds_capture bench)
`ifdef PAIRED
  reg pad_clk = 0;
  always @(lane_clk) begin #0.05 pad_clk = 1; #(lane_half / 4) pad_clk = 0; end
`else
  wire pad_clk = lane_clk;
`endif
  integer i = 0, mode = FIXED, n, s;
  reg [15:0] late = 0;
  reg [63:0] fixed = 0, lanes = 0, next;
  function lane_bit(input integer lane, input integer at);
    reg [7:0] value;
    begin
      value = mode == RAMP ? (lane < 8 ? at : at ^ 8'h55) : ((at / 5) % 2 ? 8'hc5 : 8'h3a);
      lane_bit = value[lane % 8];
    end
  endfunction
  always @(posedge pad_clk) begin
    for (n = 0; n < 16; n = n + 1) for (s = 0; s < 4; s = s + 1)
      next[4 * n + s] = lane_bit(n, 1000 + i + s - late[n]);
    lanes <= mode == FIXED ? fixed : next;
    i <= i + 4;
  end

  // ---- the block
  reg rst = 0, valid = 0, lock = 0, sleep = 0;
  reg [1:0] solo = 0;                                     // 1 = only CH1 on, 2 = only CH2
  reg [7:0] addr = 0;
  reg [15:0] data = 0;
  wire [127:0] rows;
  wire [7:0] a, b;
  wire link_reset, r5, t4, p5, t5, p6, e8, d8, e7, r7, p7, clock_off;
  link dut(.clk(clk), .rst(rst), .lane_word_clk(lane_clk),
`ifdef PAIRED
    .lane_pad_clk(pad_clk),
`endif
    .wstream__valid(valid), .wstream__addr(addr), .wstream__data(data), .status(rows),
    .adc__a(a), .adc__b(b), .solo(solo), .sleep_adc(sleep), .lanes(lanes), .pll0_lock(lock),
    .link_reset(link_reset), .line_r5(r5),
    .s24_data(t4), .s24_clock(p5), .s24_select_n({p6, t5}),
    .s32_data(e8), .s32_clock(d8), .s32_select_n(e7),
    .line_r7(r7), .line_p7(p7), .adc_clock_off(clock_off));
  frame_receiver #(.LINES(2)) s24(.data(t4), .clock(p5), .select_n({p6, t5}));
  frame_receiver #(.LINES(1)) s32(.data(e8), .clock(d8), .select_n(e7));
  wire [15:0] status = rows[15:0], align_a = rows[95:80], align_b = rows[111:96];     // 0xE1, 0xED, 0xEE
  wire [15:0] rate = rows[127:112];                       // 0xEF
  wire [63:0] snap = rows[79:16];                         // 0xEC (top) to 0xE9
  wire [3:0] pins = {link_reset, r5, r7, p7};

  integer ok = 0, bad = 0, k, half, pick_bad, pair_bad, order_bad, half_bad;
  reg [7:0] first, expected, ramp, ramp_before;
  task check(input [383:0] what, input [63:0] got, input [63:0] exp);
    if (got === exp) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s got %h exp %h", what, got, exp); end
  endtask
  task clocks(input integer count); repeat (count) @(negedge clk); endtask
  // valid for one clock; the word is on the stream in that clock alone, its inverse after it
  task write(input [7:0] row, input [15:0] word);
    begin @(negedge clk); addr = row; data = word; valid = 1; @(negedge clk); valid = 0; data = ~word; clocks(8); end
  endtask
  // sample p of a word on `a` (swap 0) or the ramp of group B there (swap 1). PAIRED: bits 1:0 and
  // 3 do not touch the samples, the ramp goes on by the 8 samples of a word in every clock
  task watch_ramp(input [2:0] pick);
    begin
      // bits 6:4, the word of the snapshot, do not touch the samples
      write(8'hE2, {~pick, PAD_WORDS == 2 && pick[0], pick}); clocks(8); pick_bad = 0; pair_bad = 0;
      ramp = pick[2] ? b : a;
      repeat (300) begin
        ramp_before = ramp; @(negedge clk); ramp = pick[2] ? b : a;
        if (PAD_WORDS == 2 ? ramp !== ramp_before + 8'd8 : ramp[1:0] !== pick[1:0]) pick_bad = pick_bad + 1;
        if (a !== (b ^ 8'h55)) pair_bad = pair_bad + 1;
      end
    end
  endtask

  // one channel on: `a` = sample p of its own group and `b` two samples later. Bit 1 of p is a 1 that
  // lane_pick ignores, bit 2 swaps the groups. PAIRED: `a` = `b` = the ramp of its own group
  task watch_solo(input [1:0] only, input [2:0] pick); reg [7:0] own_a, own_b, own_code;
    begin
      solo = only; write(8'hE2, pick | 2); clocks(8); pick_bad = 0; pair_bad = 0;
      own_code = pick[2] ^ only[1] ? 8'h55 : 8'h00; own_a = a ^ own_code;
      repeat (300) begin
        ramp_before = own_a; @(negedge clk); own_a = a ^ own_code; own_b = b ^ own_code;
        if (PAD_WORDS == 2 ? own_a !== ramp_before + 8'd8 : own_a[1:0] !== {1'b0, pick[0]}) pick_bad = pick_bad + 1;
        if (own_b !== (PAD_WORDS == 2 ? own_a : own_a + 8'd2)) pair_bad = pair_bad + 1;
      end
      check("one channel first sample", pick_bad, 0); check("one channel second sample", pair_bad, 0);
      solo = 0;
    end
  endtask

  initial begin #1_000_000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line

  initial begin
    // ---- power-up: before the first clock edge
    #1; check("power-up reset R5 R7 P7", pins, 4'b1111);
    check("power-up bus lines", {t4, p5, p6, t5, e8, d8, e7}, 7'b0011001);
    check("ADC clock in link_reset", clock_off, 0);
    fixed = 64'hFEDC_BA98_7654_3210; lock = 1; clocks(SETTLE);
    check("held in reset", status, 1); check("held in reset", {a, b}, 0); check("held in reset", snap, 0);

    // ---- 0xE0, each bit alone; only the write of this row changes it
    write(8'hE0, 16'hFFF0); check("link_ctl all 0", pins, 4'b0000);
    write(8'hE0, 1); check("link_ctl reset", pins, 4'b1000);
    write(8'hE0, 2); check("link_ctl R5", pins, 4'b0100);
    write(8'hE0, 4); check("link_ctl R7", pins, 4'b0010);
    write(8'hE0, 8); check("link_ctl P7", pins, 4'b0001);
    write(8'hEF, 7); write(8'hC0, 7); write(8'h60, 7); check("link_ctl other rows", pins, 4'b0001);
    @(negedge clk) addr = 8'hE0; data = 7; clocks(8); check("link_ctl without a write", pins, 4'b0001);
    write(8'hE0, 16'hE); check("link_ctl reset", pins, 4'b0111); clocks(SETTLE); check("link up", status, 1);

    // ---- 0xE8, 0xE9 to 0xEC: the words are kept until the next strobe
    check("snap kept", snap, 0);
    write(8'hE8, 0); clocks(8); check("snap word", snap, 64'hFEDC_BA98_7654_3210);
    fixed = 64'h0123_4567_89AB_CDEF; clocks(40); check("snap kept", snap, 64'hFEDC_BA98_7654_3210);
    write(8'hE8, 16'hFFFF); clocks(8); check("snap word", snap, 64'h0123_4567_89AB_CDEF);

    // ---- 0xE2
    mode = RAMP; clocks(PAD_WORDS == 2 ? REST : 20);
    for (k = 0; k < 8; k = k + 1) begin
      watch_ramp(k); check("lane_pick sample", pick_bad, 0); check("lane_pick pair", pair_bad, 0);
    end
    for (k = 1; k < 3; k = k + 1) begin watch_solo(k, 0); watch_solo(k, 1); watch_solo(k, 4); end
    write(8'hE2, 0);
    // bits 6:4: word k of the snapshot, PAIRED bit 3: its pad word. The 4 samples of every lane go
    // on from one pad word to the next; group A counts them
    write(8'hE8, 0); clocks(8); order_bad = 0; half_bad = 0;
    for (n = 0; n < 8; n = n + 1) first[n] = snap[4 * n];
    for (k = 0; k < 8; k = k + 1) for (half = 0; half < PAD_WORDS; half = half + 1) begin
      write(8'hE2, 16 * k + 8 * half);
      for (s = 0; s < 4; s = s + 1) begin
        expected = first + 4 * (PAD_WORDS * k + half) + s;
        for (n = 0; n < 16; n = n + 1) if (snap[4 * n + s] !== (expected[n % 8] ^ (n >= 8 && n % 2 == 0))) begin
          if (half) half_bad = half_bad + 1; else order_bad = order_bad + 1;
        end
      end
    end
    if (PAD_WORDS == 2) check("snap half", half_bad, 0);
    check("snap words by lane_pick", order_bad, 0); write(8'hE2, 0);

    // ---- 0xE3, 0xED, 0xEE: lane 5 of A and lanes 1 and 7 of B late
    mode = PATTERN; late = 16'h8220; clocks(20); write(8'hE3, 0); clocks(60);
    check("lane_align_a late lane 5", align_a, 16'h0120);
    check("lane_align_b late lanes 1 and 7", align_b, 16'h0182);
    late = 0; clocks(60); check("lane_align_a stays", align_a, 16'h0120);
    write(8'hE3, 0); clocks(60); check("lane_align after the clear", align_a, 16'h0100);
    check("lane_align after the clear", align_b, 16'h0100);

    // ---- 0xE1: slip, then the lock; both stay until link_reset
    check("link up", status, 1);
    lane_half = 3.9; clocks(400); lane_half = 4.0; clocks(60); check("slip", status, 16'h5);
    write(8'hE0, 16'hF); clocks(20); check("held in reset", status, 1);
    check("held in reset", {a, b, align_a, align_b}, 0);
    write(8'hE0, 16'hE); clocks(SETTLE); check("link up", status, 1);
    lock = 0; clocks(20); check("lock lost", status, 16'h2); lock = 1; clocks(SETTLE);
    check("lock lost", status, 16'h3);

    // ---- 0xE4, 0xE5: S24. The low half alone sends nothing
    write(8'hE4, 16'h8421); clocks(300); check("setup24_lo sends nothing", {s24.frames, status[4:3]}, 0);
    write(8'hE5, 16'h01B7); check("S24 busy", status[4:3], 2'b01);
    write(8'hE4, 16'h7BDE); wait (!status[3]);            // the next low half, inside the frame
    check("S24 word", s24.word, 24'hB78421); check("S24 lines", s24.lines, 2'b01);
    write(8'hE5, 16'h0248); wait (!status[3]);
    check("S24 word", s24.word, 24'h487BDE); check("S24 lines", s24.lines, 2'b10);

    // ---- 0xE6, 0xE7: S32, and a frame of S24 beside it
    write(8'hE6, 16'h1234); clocks(300); check("setup32_lo sends nothing", {s32.frames, status[4:3]}, 0);
    write(8'hE7, 16'hA5C3); check("S32 busy", status[4:3], 2'b10);
    write(8'hE5, 16'h0329); wait (!status[3] && !status[4]);
    check("S32 word", s32.word, 32'hA5C31234); check("S24 lines", s24.lines, 2'b11);

    // ---- 0xEF: the first window ended inside the frames above. Its 32768 core clocks hold the 400
    // with a lane clock 2.5 % fast, so up to 10 words more
    check("link_rate after a window", rate[15:4], 12'h800);

    // ---- J6 / K5: 0xB9 bit 0 alone
    write(8'hE0, 16'hF); check("ADC clock in link_reset", clock_off, 0);
    sleep = 1; clocks(2); check("ADC clock follows sleep", clock_off, 1);
    sleep = 0; clocks(2); check("ADC clock follows sleep", clock_off, 0);

    // ---- the reset of the core puts link_ctl back
    write(8'hE0, 0); rst = 1; clocks(4); rst = 0; clocks(4); check("core reset", pins, 4'b1111);

    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
