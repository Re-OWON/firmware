// Acquisition low-pass alone (fpga/hds307s/lowpass.py) against an integer model: every value of
// log2_samples (0..7), two channels and one merged channel. Rows: "bypass" (k = 0) and "filter" (k
// = 1..7).
`timescale 1ns/1ps
`include "frontend_n.vh"       // LP_LATENCY, LP_SETTLE_CLOCKS (emit_n.py: from lowpass.py, no typed copy)
module tb_lowpass;
  localparam LATENCY = `LP_LATENCY;
  localparam SETTLE = `LP_SETTLE_CLOCKS;      // 2 setting registers + LATENCY + 2 x 16 samples
  localparam CLOCKS = 448;     // clocks per setting
  reg clk = 0;
  reg [2:0] k = 0;
  reg single = 0;
  reg [7:0] in0 = 0;
  reg [7:0] in1 = 0;
  wire [7:0] out0;
  wire [7:0] out1;
  lowpass dut(.clk(clk), .rst(1'b0), .log2_samples(k), .single(single), .sample__0(in0), .sample__1(in1),
              .filtered__0(out0), .filtered__1(out1));
  always #4 clk = ~clk;

  integer ok = 0;
  integer bad = 0;
  integer now = 0;             // running clock number
  integer setting;
  integer i;
  reg [7:0] past0 [0:255];     // the inputs of the last 256 clocks
  reg [7:0] past1 [0:255];
  reg [7:0] want0;
  reg [7:0] want1;

  // sample n of the sequence that a lane is filtered over: clock n of the lane, or in single mode
  // the merged sequence lane 0 (even n), lane 1 (odd n)
  function integer x(input integer n, input integer lane);
    integer t;
    reg second;
    begin
      t = single ? n >>> 1 : n;
      second = single ? n[0] : lane[0];
      x = second ? $signed(past1[t & 255]) : $signed(past0[t & 255]);
    end
  endfunction

  // the two moving sums written out: u = (4 x sum of L samples + 2 L) >> k, output = (sum of L
  // values u) >> (k + 2)
  function [7:0] model(input integer clock, input integer lane);
    integer log2;
    integer len;
    integer last;
    integer a;
    integer b;
    integer sum1;
    integer sum2;
    begin
      log2 = k > 4 ? 4 : k;
      len = 1 << log2;
      last = single ? 2 * clock + lane : clock;
      sum2 = 0;
      for (a = 0; a < len; a = a + 1) begin
        sum1 = 0;
        for (b = 0; b < len; b = b + 1) sum1 = sum1 + x(last - a - b, lane);
        sum2 = sum2 + ((4 * sum1 + 2 * len) >>> log2);
      end
      sum2 = sum2 >>> (log2 + 2);
      model = sum2[7:0];
    end
  endfunction

  initial begin
    for (setting = 0; setting < 16; setting = setting + 1)
      for (i = 0; i < CLOCKS; i = i + 1) begin
        @(posedge clk);
        #1;
        now = now + 1;
        k = setting[2:0];
        single = setting[3];
        // both ends of the range, the fastest full-scale signal, and random samples
        if (i >= 100 && i < 160) begin in0 = 8'h7f; in1 = 8'h7f; end
        else if (i >= 160 && i < 220) begin in0 = 8'h80; in1 = 8'h80; end
        else if (i >= 220 && i < 280) begin in0 = i[0] ? 8'h7f : 8'h80; in1 = i[0] ? 8'h80 : 8'h7f; end
        else begin in0 = $random; in1 = $random; end
        past0[now & 255] = in0;
        past1[now & 255] = in1;
        @(negedge clk);
        if (i >= SETTLE) begin
          want0 = k == 0 ? in0 : model(now - LATENCY, 0);
          want1 = k == 0 ? in1 : model(now - LATENCY, 1);
          if (out0 === want0 && out1 === want1) ok = ok + 1;
          else begin
            bad = bad + 1;
            if (bad < 30) $display("BAD %0s k %0d single %0d clock %0d got %h %h expected %h %h",
                                   k == 0 ? "bypass" : "filter", k, single, i, out0, out1, want0, want1);
          end
        end
      end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
