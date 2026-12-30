// Testbench of the whole chip of the LVDS board: the emitted top hds2102_ls_fpga at its pins, with
// models of the PLLs and the hard blocks (toolchain/sim, eg4_iddrx2_sim.v). Board side: a 10 MHz
// oscillator, the MCU bus (GD32 EXMC, extended mode A at 120 MHz; the board swaps data bits 13 and
// 14), an ADC (link_clk and the 16 lanes) and the receivers of both set-up buses. Subjects:
// docs/developer/50-lvds-board.md, "Checks without a scope". Last line RESULT ok=<n> bad=<n>, or
// TIMEOUT for a void run.
`timescale 1ns/1fs
module tb;
  `include "chip_map.vh"
  integer ok = 0, bad = 0;
  task chk(input c, input [8*80-1:0] what); begin
    if (c === 1'b1) ok = ok + 1; else begin bad = bad + 1; $display("BAD %0s", what); end
  end endtask

  // ---- the ADC: one sample of both groups per rising edge of its sample clock, which is adc_clk0
  // or an oscillator of its own. Each edge of link_clk stands in the middle of a sample.
  //   RAMP     group A = n, group B = n ^ 55h
  //   PATTERN  all lanes of a group turn over together every fifth sample
  //   NUMBERS  number_level
  // Lane `late` (99 = none) carries its bits one sample late.
  localparam RAMP = 0, PATTERN = 1, NUMBERS = 2;
  wire adc_clk0, adc_clk1;
  reg clk_in = 0, own_clk = 0, own_on = 0, adc_on = 0, link_clk = 0;
  real own_half = 1.0;
  integer mode = RAMP, late = 99, sample_n = 0, lane;
  reg [15:0] lanes = 0;
  always #50 clk_in = ~clk_in;
  always #(own_half) own_clk = ~own_clk;
  wire sample_clk = own_on ? own_clk : adc_clk0;
  // Sample q (0 to 3) of four has a bit in each of 8 words in a row: 0, 1, q[1], q[0], n[3], n[2],
  // n[1], ~n[0], n = the lane. The last two give the trigger of a record its rising edge
  function number_level(input integer n, input integer at); reg [7:0] number; begin
    number = {~n[0], n[1], n[2], n[3], at[0], at[1], 2'b10};
    number_level = number[(at / 4) % 8];
  end endfunction
  function lane_level(input integer n, input integer at); reg [7:0] value; begin
    if (mode == NUMBERS) value = {8{number_level(n, at)}};
    else if (mode == PATTERN) value = ((at / 5) % 2 ? 8'hff : 8'h00) ^ (n < 8 ? 8'h3a : 8'h65);
    else value = n < 8 ? at : at ^ 8'h55;
    lane_level = value[n % 8];
  end endfunction
  always @(posedge sample_clk) if (adc_on) begin
    sample_n = sample_n + 1;
    for (lane = 0; lane < 16; lane = lane + 1) lanes[lane] = lane_level(lane, 1000 + sample_n - (late == lane));
  end
  always @(negedge sample_clk) if (adc_on) link_clk = ~link_clk;
  integer n_clk0 = 0, n_clk1 = 0, n0, n1;
  always @(posedge adc_clk0) n_clk0 = n_clk0 + 1;
  always @(posedge adc_clk1) n_clk1 = n_clk1 + 1;

  // ---- the chip
  reg ncs = 1, nwe = 1, noe = 1, drv = 0;
  reg [7:0] addr = 0;
  reg [15:0] wdata = 0, q;
  wire [15:0] bus = drv ? wdata : 16'hzzzz;            // MCU side, MCU bit order
  wire s24_data, s24_clock, s32_data, s32_clock, s32_select, line_r7, line_p7, line_r5;
  wire [1:0] s24_select_n;                             // T5, P6
  hds2102_ls_fpga dut (
    .clk_in(clk_in), .link_clk(link_clk), .adc_clk0(adc_clk0), .adc_clk1(adc_clk1),
    .cfg_cclk(1'b0), .cfg_csi_b(1'b1), .cfg_cso_b(1'b1), .cfg_din(1'b0),
    .lane_a0(lanes[0]), .lane_a1(lanes[1]), .lane_a2(lanes[2]), .lane_a3(lanes[3]),
    .lane_a4(lanes[4]), .lane_a5(lanes[5]), .lane_a6(lanes[6]), .lane_a7(lanes[7]),
    .lane_b0(lanes[8]), .lane_b1(lanes[9]), .lane_b2(lanes[10]), .lane_b3(lanes[11]),
    .lane_b4(lanes[12]), .lane_b5(lanes[13]), .lane_b6(lanes[14]), .lane_b7(lanes[15]),
    .exmc_a16(addr[0]), .exmc_a17(addr[1]), .exmc_a18(addr[2]), .exmc_a19(addr[3]),
    .exmc_a20(addr[4]), .exmc_a21(addr[5]), .exmc_a22(addr[6]), .exmc_a23(addr[7]),
    .exmc_ne0(ncs), .exmc_nwe(nwe), .exmc_noe(noe),
    .exmc_d0(bus[0]), .exmc_d1(bus[1]), .exmc_d2(bus[2]), .exmc_d3(bus[3]), .exmc_d4(bus[4]),
    .exmc_d5(bus[5]), .exmc_d6(bus[6]), .exmc_d7(bus[7]), .exmc_d8(bus[8]), .exmc_d9(bus[9]),
    .exmc_d10(bus[10]), .exmc_d11(bus[11]), .exmc_d12(bus[12]), .exmc_d13(bus[14]),
    .exmc_d14(bus[13]), .exmc_d15(bus[15]),
    .s24_data(s24_data), .s24_clock(s24_clock), .s24_select_0(s24_select_n[0]), .s24_select_1(s24_select_n[1]),
    .s32_data(s32_data), .s32_clock(s32_clock), .s32_select(s32_select),
    .line_r7(line_r7), .line_p7(line_p7), .line_r5(line_r5));
  // bus cycles of the firmware: chip/tb_chip.v, tasks wr and rd
  task wr(input [7:0] a, input [15:0] d); begin
    addr = a; ncs = 0; wdata = d; drv = 1; #41.667 nwe = 0; #41.667 nwe = 1; #8.333 ncs = 1; drv = 0; #8.333;
  end endtask
  task rd(input [7:0] a, output [15:0] value); begin
    addr = a; ncs = 0; #25.0 noe = 0; #100.0 value = bus; noe = 1; ncs = 1; #16.667;
  end endtask

  // ---- receivers of the set-up buses: a bit at the rising clock edge, the word when the select
  // line goes high; bits_* = the clocks of that frame
  reg [23:0] in24 = 0, word24 = 0;
  reg [31:0] in32 = 0, word32 = 0;
  reg [1:0] half24 = 0;                                // select lines that were low, bit 0 = T5
  integer n24 = 0, n32 = 0, bits24 = 0, bits32 = 0;
  always @(posedge s24_clock) if (s24_select_n !== 2'b11) begin
    in24 = {in24[22:0], s24_data}; bits24 = bits24 + 1; half24 = ~s24_select_n;
  end
  always @(posedge (&s24_select_n)) if (bits24 != 0) begin word24 = in24; n24 = n24 + 1; end
  always @(posedge s32_clock) if (s32_select === 1'b0) begin in32 = {in32[30:0], s32_data}; bits32 = bits32 + 1; end
  always @(posedge s32_select) if (bits32 != 0) begin word32 = in32; n32 = n32 + 1; end
  // one word on each bus; the wait is limited by the frame of 32 x 3.2 us and its pause
  integer k;
  task send24(input [23:0] word, input [1:0] select); begin
    bits24 = 0; wr(`R_SETUP24_LO, word[15:0]); wr(`R_SETUP24_HI, {6'b0, select, word[23:16]});
  end endtask
  task sent(input integer busy_bit); begin
    q = 0; q[busy_bit] = 1; k = 0;
    while (q[busy_bit] !== 1'b0 && k < 150) begin #1000; rd(`R_LINK_STATUS, q); k = k + 1; end
  end endtask

  // ---- start of the link: release, then the lock, then the lane rows (a turn of lane 0), which
  // the chip may hold back until the lock has been steady. Leaves the last status in q
  task link_start; begin
    wr(`R_LINK_CTL, 16'h000F); #2000; wr(`R_LINK_CTL, 16'h000E);
    q = 0; k = 0; while (q[0] !== 1'b1 && k < 200) begin #1000; rd(`R_LINK_STATUS, q); k = k + 1; end
    if (q[0] === 1'b1) begin
      q = 0; k = 0; while (q[8] !== 1'b1 && k < 200) begin #1000; rd(`R_LANE_ALIGN_A, q); k = k + 1; end
    end
    #2000 rd(`R_LINK_STATUS, q);
  end endtask

`include "tb_start.vh"
`include "tb_front_end.vh"
`include "tb_lanes.vh"
`include "tb_record.vh"
`include "tb_lane_bits.vh"
`include "tb_crossing.vh"
`include "tb_one_channel.vh"

  initial begin
    start_rows;
    front_end_rows;
    lane_rows;
    pick_rows;
    ramp_record;
    lane_bit_rows;
    crossing_rows;
    one_channel_rows;
    $display("RESULT ok=%0d bad=%0d", ok, bad); $finish;
  end
  initial begin #8000000; $display("TIMEOUT"); $finish; end
endmodule
