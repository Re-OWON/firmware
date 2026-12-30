// setup_bus (senders of the two set-up buses of the LVDS board) bench: the emitted `setup_bus`
// against two receivers that know only the lines (module bus_receiver). Levels and edges:
// docs/reverse-engineering/devices/boards.md, "Set-up buses of the LVDS boards".
// A line `EDGE <ps> <levels of T4 P5 T5 P6 R7 P7>` per change of one of these balls while the three
// S24 words of the first part run: s24_edges.txt, read by mcu/lvds-adc/tests/setup_bus.rs.
`timescale 1ns/1ps

// takes a bit at each rising clock edge while a select line is low; keeps the last frame and the
// shortest and longest of the times that a receiver depends on (ns)
module bus_receiver #(parameter LINES = 1) (input data, input clock, input [LINES-1:0] select_n);
  reg [63:0] word = 0;
  reg [LINES-1:0] lines = 0;          // 1 = this line was low during the last frame
  integer bits = 0, frames = 0, rests_bad = 0;
  reg opened = 0;                     // the first edge to idle is the start of the simulation, no frame
  realtime t_data = 0, t_rise = 0, t_fall = 0, t_open = 0, t_close = 0;
  realtime setup_min, hold_min, period_min, period_max, low_min, pause;
  wire idle = &select_n;
  reg [63:0] shift;
  integer n;
  always @(negedge idle) begin
    opened = 1;
    pause = $realtime - t_close; t_open = $realtime; n = 0; shift = 0;
    setup_min = 1e9; hold_min = 1e9; period_min = 1e9; period_max = 0; low_min = 1e9;
    #0 lines = ~select_n;             // both lines of a word fall in the same clock
  end
  always @(data) begin
    t_data = $realtime;
    if (!idle && n > 0 && $realtime - t_rise < hold_min) hold_min = $realtime - t_rise;
  end
  always @(posedge clock) if (!idle) begin
    if (n > 0 && $realtime - t_rise < period_min) period_min = $realtime - t_rise;
    if (n > 0 && $realtime - t_rise > period_max) period_max = $realtime - t_rise;
    if ($realtime - t_data < setup_min) setup_min = $realtime - t_data;
    if ($realtime - (n > 0 ? t_fall : t_open) < low_min) low_min = $realtime - (n > 0 ? t_fall : t_open);
    t_rise = $realtime; n = n + 1; shift = {shift[62:0], data};
  end
  always @(negedge clock) t_fall = $realtime;
  always @(select_n) #1 if (!idle && ~select_n !== lines) lines = 'bx;   // a line moved inside a frame
  always @(posedge idle) if (opened) begin
    if ($realtime - t_rise < hold_min) hold_min = $realtime - t_rise;
    word = shift; bits = n; frames = frames + 1; t_close = $realtime;
    #1 if (clock !== 1'b0 || data !== 1'b0) rests_bad = rests_bad + 1;
  end
endmodule

module tb_setup_bus;
  reg clk = 0;
  reg [23:0] s24_word = 0; reg [1:0] s24_select = 0; reg s24_start = 0;
  reg [31:0] s32_word = 0; reg s32_start = 0;
  reg d6_level = 0, r7_level = 0, p7_level = 0;       // 0: the 1 of the lines at power-up is their own
  wire t4, p5, t5, p6, e8, d8, e7, d6, r7, p7, s24_busy, s32_busy;
  setup_bus dut(.clk(clk), .rst(1'b0),
    .s24_word(s24_word), .s24_select(s24_select), .s24_start(s24_start),
    .s24_data(t4), .s24_clock(p5), .s24_select_n({p6, t5}), .s24_busy(s24_busy),
    .s32_word(s32_word), .s32_start(s32_start),
    .s32_data(e8), .s32_clock(d8), .s32_select_n(e7), .s32_busy(s32_busy),
    .level_d6(d6_level), .level_r7(r7_level), .level_p7(p7_level),
    .line_d6(d6), .line_r7(r7), .line_p7(p7));
  bus_receiver #(.LINES(2)) s24(.data(t4), .clock(p5), .select_n({p6, t5}));
  bus_receiver #(.LINES(1)) s32(.data(e8), .clock(d8), .select_n(e7));

  integer ok = 0, bad = 0, n;
  reg record = 0;
  always @(t4 or p5 or t5 or p6 or r7 or p7 or posedge record)
    if (record) #0 $display("EDGE %0d %b%b%b%b%b%b", $rtoi($realtime * 1000.0), t4, p5, t5, p6, r7, p7);
  task check(input [383:0] what, input [63:0] got, input [63:0] exp);
    if (got === exp) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD %0s got %h exp %h", what, got, exp); end
  endtask

  // the word leaves the registers right after the start: the MCU may write the next low half
  task send24(input [23:0] word, input [1:0] select);
    begin
      @(negedge clk); s24_word = word; s24_select = select; s24_start = 1;
      @(negedge clk); s24_start = 0; s24_word = ~word; s24_select = ~select; #1;
    end
  endtask
  task send32(input [31:0] word);
    begin
      @(negedge clk); s32_word = word; s32_start = 1;
      @(negedge clk); s32_start = 0; s32_word = ~word; #1;
    end
  endtask

  initial begin
    #1;
    check("power-up S24 lines T4 P5 T5 P6", {t4, p5, t5, p6}, 4'b0011);
    check("power-up S32 lines E8 D8 E7", {e8, d8, e7}, 3'b001);
    check("power-up D6 R7 P7", {d6, r7, p7}, 3'b111);
    check("power-up busy", {s24_busy, s32_busy}, 2'b00);
    #2 clk = 1; forever #4 clk = ~clk;            // core 125 MHz
  end
  initial begin #2_000_000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line

  initial begin
    // ---- level lines: each follows its own bit
    repeat (4) @(negedge clk); check("levels all 0", {d6, r7, p7}, 3'b000);
    d6_level = 1; repeat (3) @(negedge clk); check("ball D6 alone", {d6, r7, p7}, 3'b100);
    d6_level = 0; r7_level = 1; repeat (3) @(negedge clk); check("level R7 alone", {d6, r7, p7}, 3'b010);
    r7_level = 0; p7_level = 1; repeat (3) @(negedge clk); check("level P7 alone", {d6, r7, p7}, 3'b001);
    p7_level = 0; d6_level = 1; repeat (3) @(negedge clk);
    check("no frame without a write", s24.frames + s32.frames + s24_busy + s32_busy, 0);

    // ---- S24: a word to each half and one to both; the first two differ in every bit
    record = 1;
    send24(24'hB78421, 2'b01); check("S24 busy after the start", s24_busy, 1);
    @(negedge s24_busy);
    check("S24 word on T5", s24.word, 24'hB78421); check("S24 bits", s24.bits, 24);
    check("S24 select T5", s24.lines, 2'b01);
    send24(24'h487BDE, 2'b10); @(negedge s24_busy);
    check("S24 word on P6", s24.word, 24'h487BDE); check("S24 select P6", s24.lines, 2'b10);
    send24(24'h29F121, 2'b11); @(negedge s24_busy);
    check("S24 word on both", s24.word, 24'h29F121); check("S24 select both", s24.lines, 2'b11);
    record = 0;
    // ---- times in ns: 3.2 us per bit, data stable half a bit before and after the rising edge
    check("S24 shortest bit", s24.period_min, 3200); check("S24 longest bit", s24.period_max, 3200);
    check("S24 clock low before the rising edge", s24.low_min, 1600);
    check("S24 data before the rising edge", s24.setup_min, 1600);
    check("S24 data after the rising edge", s24.hold_min, 1600);
    check("S24 clock and data rest at 0", s24.rests_bad, 0);

    // ---- S24: writes while a frame runs, in it and in the pause behind it
    send24(24'h2EFF00, 2'b01); repeat (3000) @(negedge clk);
    send24(24'h00AA55, 2'b10); check("S24 busy inside a frame", s24_busy, 1);
    wait ({p6, t5} == 2'b11); repeat (20) @(negedge clk); check("S24 busy in the pause", s24_busy, 1);
    send24(24'h00AA55, 2'b10); @(negedge s24_busy);
    check("S24 word with writes inside its frame", s24.word, 24'h2EFF00);
    check("S24 select with writes inside its frame", s24.lines, 2'b01);
    repeat (20) @(negedge clk); check("S24 ignored writes are not sent later", s24_busy, 0);
    // a start in the first clock without busy: the next frame, a pause of half a bit before it
    send24(24'h6C0004, 2'b01); @(negedge s24_busy); send24(24'h70827D, 2'b01); repeat (4) @(negedge clk);
    check("S24 pause between two frames", s24.pause >= 1600 && s24.pause < 1700, 1);
    @(negedge s24_busy);

    // ---- S32, with an S24 frame inside it: the two buses do not wait for each other
    send32(32'hA5C31234); check("S32 busy after the start", s32_busy, 1);
    send24(24'h134ADD, 2'b10); repeat (3000) @(negedge clk);
    send32(32'h0F0F55AA); check("S32 busy inside a frame", s32_busy, 1);
    @(negedge s24_busy); #1; check("S24 word beside S32", s24.word, 24'h134ADD);
    check("S32 still runs", {s32_busy, e7}, 2'b10);
    @(negedge s32_busy);
    check("S32 word", s32.word, 32'hA5C31234); check("S32 bits", s32.bits, 32);
    repeat (20) @(negedge clk); check("S32 ignored writes are not sent later", s32_busy, 0);
    send32(32'h5A3CEDCB); @(negedge s32_busy);
    check("S32 second word", s32.word, 32'h5A3CEDCB);
    check("S32 shortest bit", s32.period_min, 3200);
    check("S32 clock and data rest at 0", s32.rests_bad, 0);
    check("levels stand during the frames", {d6, r7, p7}, 3'b100);

    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
