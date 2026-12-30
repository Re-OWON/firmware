#!/usr/bin/env bash
# Test of the primitive models in toolchain/sim/eg4_prims.v: the write port of the distributed RAM and the
# 1:4 input register of the pad (4 samples of an ADC lane per word, diq[0] first in time; a wrong order
# or clock pin gives a scrambled trace).
#   bash fpga/common/verify/eg4_prims_selftest.sh     (from the directory that holds fpga/, toolchain/)
# An open write enable reads 1 on the chip: such a RAM is written at every clock. A decoded netlist
# leaves the pin out for a memory that is always written (the delay lines of the low pass); a model
# that reads 0 there gives wrong samples that the instrument does not have.
# Last line: `EG4-PRIMS-SELFTEST ok` (exit 0) or `EG4-PRIMS-SELFTEST FAIL` (exit 1).
D=$(mktemp -d) || exit 1
. fpga/common/verify/ivl.sh
cat > "$D/tb.v" <<'V'
`timescale 1ns/1ps
// one 16 x 4 RAM: the two storage slices; the write port is in the bench
module ram(input [3:0] addr, di, wa, input we, wclk, mode, output [3:0] q);
  EG_PHY_MSLICE #(.MODE("DPRAM")) half[1:0] (.a({4{addr[0]}}), .b({4{addr[1]}}), .c({4{addr[2]}}),
    .d({4{addr[3]}}), .f(q), .dpram_mode(mode), .dpram_di(di), .dpram_we(we), .dpram_waddr(wa),
    .dpram_wclk(wclk));
endmodule
module tb;
  reg clk = 0;
  reg [3:0] addr = 0, data = 0;
  integer bad = 0;
  wire [1:0] a = {data[0], addr[0]}, b = {data[1], addr[1]}, c = {data[2], addr[2]}, d = {data[3], addr[3]};
  wire [3:0] we, ck, md;
  wire [3:0] di0, di1, di2, di3, wa0, wa1, wa2, wa3, q0, q1, q2, q3;
  EG_PHY_LSLICE #(.MODE("RAMW")) w0 (.a(a), .b(b), .c(c), .d(d), .clk(clk), .e({1'bz, 1'b0}),
    .dpram_di(di0), .dpram_waddr(wa0), .dpram_we(we[0]), .dpram_wclk(ck[0]), .dpram_mode(md[0]));
  EG_PHY_LSLICE #(.MODE("RAMW")) w1 (.a(a), .b(b), .c(c), .d(d), .clk(clk), .e({1'bz, 1'b1}),
    .dpram_di(di1), .dpram_waddr(wa1), .dpram_we(we[1]), .dpram_wclk(ck[1]), .dpram_mode(md[1]));
  EG_PHY_LSLICE #(.MODE("RAMW")) w2 (.a(a), .b(b), .c(c), .d(d), .clk(clk), .e(2'bzz),
    .dpram_di(di2), .dpram_waddr(wa2), .dpram_we(we[2]), .dpram_wclk(ck[2]), .dpram_mode(md[2]));
  EG_PHY_LSLICE #(.MODE("RAMW")) w3 (.a(a), .b(b), .c(c), .d(d), .clk(clk),
    .dpram_di(di3), .dpram_waddr(wa3), .dpram_we(we[3]), .dpram_wclk(ck[3]), .dpram_mode(md[3]));
  ram r0 (addr, di0, wa0, we[0], ck[0], md[0], q0);
  ram r1 (addr, di1, wa1, we[1], ck[1], md[1], q1);
  ram r2 (addr, di2, wa2, we[2], ck[2], md[2], q2);
  ram r3 (addr, di3, wa3, we[3], ck[3], md[3], q3);
  task check(input [127:0] name, input [3:0] got, want);
    if (got !== want) begin
      bad = bad + 1;
      $display("BAD enable %0s: address %0d reads %h, expected %h", name, addr, got, want);
    end
  endtask
  // the pads: word clock on ipclk with another net on clk, and word clock on clk
  reg sclk = 0, pclk = 0, lane = 0;
  reg [3:0] sent = 0, word = 4'h6;
  wire [3:0] by_ipclk, by_clk;
  integer n;
  EG_PHY_PAD #(.IDDRMODE("DDRX2"), .INCEMUX("1")) p0 (.ipad(lane), .isclk(sclk), .ipclk(pclk), .clk(sclk), .diq(by_ipclk));
  EG_PHY_PAD #(.IDDRMODE("DDRX2"), .INCEMUX("1")) p1 (.ipad(lane), .isclk(sclk), .clk(pclk), .diq(by_clk));
  initial begin
    // a word = 4 bits, bit 0 first, each 1 ns before its sclk edge; pclk rises 1 ns after the first edge
    for (n = 0; n < 24; n = n + 1) begin
      #1 lane = word[0]; #1 sclk = 1; #1 pclk = 1; #1 lane = word[1]; #1 sclk = 0;
      #1 lane = word[2]; #1 sclk = 1; #1 pclk = 0; #1 lane = word[3]; #1 sclk = 0;
      if (n > 3) begin
        addr = n;
        check("word on ipclk", by_ipclk, sent);
        check("word on clk", by_clk, sent);
      end
      sent = word; word = word * 5 + 3;
    end
    addr = 0;
    repeat (16) begin
      data = ~addr;
      #5 clk = 1;
      #1 check("0", q0, 4'h0);
      check("1", q1, data);
      check("open", q2, data);
      check("left out", q3, data);
      #4 clk = 0;
      addr = addr + 1;
    end
    $display("RESULT bad=%0d", bad);
    $finish;
  end
endmodule
V
{ ivl -g2005 -s tb -o "$D/tb.vvp" "$D/tb.v" toolchain/sim/eg4_prims.v && vvp -n "$D/tb.vvp"; } > "$D/log" 2>&1
if grep -qx 'RESULT bad=0' "$D/log"; then echo "EG4-PRIMS-SELFTEST ok"; exit 0; fi
head -10 "$D/log"
echo "EG4-PRIMS-SELFTEST FAIL"
exit 1
