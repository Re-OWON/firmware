// The LVDS clock input drives a global clock; two LVDS outputs send it on through output DDR registers, the 2.5 V
// output toggles with each of its rising edges.
module lvds_pads(lvds_clk_in, lvds_clk_out0, lvds_clk_out1, half_clk);
  input lvds_clk_in;
  wire lvds_clk_in;
  output lvds_clk_out0;
  wire lvds_clk_out0;
  output lvds_clk_out1;
  wire lvds_clk_out1;
  output half_clk;
  wire half_clk;
  wire clk;
  reg toggle = 1'h0;
  EG_PHY_GCLK gclk_clk (
    .clki(lvds_clk_in),
    .clko(clk)
  );
  EG_LOGIC_ODDR #(
    .ASYNCRST("ENABLE")
  ) oddr_clk_out0 (
    .clk(clk),
    .d0(1'h0),
    .d1(1'h1),
    .q(lvds_clk_out0),
    .rst(1'h0)
  );
  EG_LOGIC_ODDR #(
    .ASYNCRST("ENABLE")
  ) oddr_clk_out1 (
    .clk(clk),
    .d0(1'h0),
    .d1(1'h1),
    .q(lvds_clk_out1),
    .rst(1'h0)
  );
  always @(posedge clk)
    toggle <= ~toggle;
  assign half_clk = toggle;
endmodule
