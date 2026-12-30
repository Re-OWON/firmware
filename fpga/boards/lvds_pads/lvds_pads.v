// Both PLLs of the board (docs/developer/50-lvds-board.md, section 2), placed freely. PLL3 makes the
// 500 MHz clock of the outputs from the 10 MHz oscillator, PLL0 the bit clock (250 MHz, both edges)
// and the word clock (125 MHz) of the lanes from the LVDS clock input. All 16 lanes go through 1:4
// input registers, held in reset until PLL0 locks; the parity of all lanes leaves on a
// slow 3.3 V output. Two LVDS outputs send the 500 MHz clock on through output DDR registers.
// The parts for HDS2202 (chosen by build.sh) have PLL0 of the HDS2202 board: bit clock 500 MHz, which is the feedback
// too, a clock of 250 MHz for the 4-bit words of the pads, word clock 125 MHz for two of them side by side.
module lvds_pads(clk_in, link_clk,
    lvds_lane0, lvds_lane1, lvds_lane2, lvds_lane3, lvds_lane4, lvds_lane5, lvds_lane6, lvds_lane7,
    lvds_lane8, lvds_lane9, lvds_lane10, lvds_lane11, lvds_lane12, lvds_lane13, lvds_lane14, lvds_lane15,
    lvds_clk_out0, lvds_clk_out1, parity, clock_toggles);
  input clk_in, link_clk;
  input lvds_lane0, lvds_lane1, lvds_lane2, lvds_lane3, lvds_lane4, lvds_lane5, lvds_lane6, lvds_lane7,
    lvds_lane8, lvds_lane9, lvds_lane10, lvds_lane11, lvds_lane12, lvds_lane13, lvds_lane14, lvds_lane15;
  output lvds_clk_out0, lvds_clk_out1;
  output parity, clock_toggles;
  reg parity = 1'h0;
  reg [1:0] lock_sync = 2'h0;  // the lock of PLL0 in clk_125
  reg toggle_ref = 1'h0;
  reg toggle_core = 1'h0;
  reg toggle_lcd = 1'h0;
  wire pll_lock, clk_in_ref, clk_125, clk_lcd_pix, clk_adc_out, clk_lane_fast, clk_lane_pad, clk_lane_word;
  wire lane_reset = ~lock_sync[1];
  wire [63:0] words;  // lane n in bits 4n+3:4n, bit 4n first in time
  lvds_pads_clocks u_clocks (
    .clk_in(clk_in), .link_clk(link_clk), .clk_in_ref(clk_in_ref), .clk_125(clk_125), .clk_lcd_pix(clk_lcd_pix),
    .clk_adc_out(clk_adc_out), .clk_lane_fast(clk_lane_fast), .clk_lane_pad(clk_lane_pad), .clk_lane_word(clk_lane_word), .pll0_lock(pll_lock));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane0 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane0),
    .q0(words[0]), .q1(words[1]), .q2(words[2]), .q3(words[3]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane1 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane1),
    .q0(words[4]), .q1(words[5]), .q2(words[6]), .q3(words[7]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane2 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane2),
    .q0(words[8]), .q1(words[9]), .q2(words[10]), .q3(words[11]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane3 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane3),
    .q0(words[12]), .q1(words[13]), .q2(words[14]), .q3(words[15]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane4 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane4),
    .q0(words[16]), .q1(words[17]), .q2(words[18]), .q3(words[19]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane5 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane5),
    .q0(words[20]), .q1(words[21]), .q2(words[22]), .q3(words[23]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane6 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane6),
    .q0(words[24]), .q1(words[25]), .q2(words[26]), .q3(words[27]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane7 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane7),
    .q0(words[28]), .q1(words[29]), .q2(words[30]), .q3(words[31]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane8 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane8),
    .q0(words[32]), .q1(words[33]), .q2(words[34]), .q3(words[35]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane9 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane9),
    .q0(words[36]), .q1(words[37]), .q2(words[38]), .q3(words[39]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane10 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane10),
    .q0(words[40]), .q1(words[41]), .q2(words[42]), .q3(words[43]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane11 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane11),
    .q0(words[44]), .q1(words[45]), .q2(words[46]), .q3(words[47]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane12 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane12),
    .q0(words[48]), .q1(words[49]), .q2(words[50]), .q3(words[51]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane13 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane13),
    .q0(words[52]), .q1(words[53]), .q2(words[54]), .q3(words[55]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane14 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane14),
    .q0(words[56]), .q1(words[57]), .q2(words[58]), .q3(words[59]));
  EG_LOGIC_IDDRx2 #(.ASYNCRST("ENABLE")) iddr_lane15 (
    .sclk(clk_lane_fast), .pclk(clk_lane_pad), .rst(lane_reset), .d(lvds_lane15),
    .q0(words[60]), .q1(words[61]), .q2(words[62]), .q3(words[63]));
  EG_LOGIC_ODDR #(.ASYNCRST("ENABLE")) oddr_clk_out0 (
    .clk(clk_adc_out), .d0(1'h0), .d1(1'h1), .q(lvds_clk_out0), .rst(1'h0));
  EG_LOGIC_ODDR #(.ASYNCRST("ENABLE")) oddr_clk_out1 (
    .clk(clk_adc_out), .d0(1'h0), .d1(1'h1), .q(lvds_clk_out1), .rst(1'h0));
`ifdef HDS2202
  reg [63:0] words_first = 64'h0;
  reg [127:0] word_pair = 128'h0;
  always @(posedge clk_lane_pad)
    words_first <= words;
  always @(posedge clk_lane_word) begin
    word_pair <= { words, words_first };
    parity <= ^word_pair;
  end
`else
  always @(posedge clk_lane_word)
    parity <= ^words;
`endif
  always @(posedge clk_125)
    lock_sync <= { lock_sync[0], pll_lock };
  // one register on each other clock, so that every clock of the table has a load
  always @(posedge clk_in_ref)
    toggle_ref <= ~toggle_ref;
  always @(posedge clk_125)
    toggle_core <= ~toggle_core;
  always @(posedge clk_lcd_pix)
    toggle_lcd <= ~toggle_lcd;
  assign clock_toggles = toggle_ref ^ toggle_core ^ toggle_lcd;
endmodule

// The PLLs and global clock buffers of the board, with the instance and net names of the clock table
// (fpga/common/clock_table.py); the display clock output of PLL3 has no load here.
module lvds_pads_clocks(clk_in, link_clk, clk_in_ref, clk_125, clk_lcd_pix, clk_adc_out, clk_lane_fast, clk_lane_pad, clk_lane_word, pll0_lock);
  input clk_in, link_clk;
  output clk_in_ref, clk_125, clk_lcd_pix, clk_adc_out, clk_lane_fast, clk_lane_pad, clk_lane_word, pll0_lock;
  wire clk_in_pad = clk_in;
  wire clk_10m;
  wire clk_10m_pre, clk_125_pre, clk_lcd_pix_pre, clk_adc_out_pre, clk_lane_fast_pre, clk_lane_word_pre;
  wire clk_lcd_out_unused, pll0_c4_unused, pll3_lock_unused;
  EG_PHY_PLL #(
    .CLKC0_CPHASE(49), .CLKC0_DIV(50), .CLKC0_ENABLE("ENABLE"), .CLKC0_FPHASE(0),
    .CLKC1_CPHASE(1), .CLKC1_DIV(1), .CLKC1_ENABLE("ENABLE"), .CLKC1_FPHASE(0),
    .CLKC2_CPHASE(18), .CLKC2_DIV(77), .CLKC2_ENABLE("ENABLE"), .CLKC2_FPHASE(2),
    .CLKC3_CPHASE(3), .CLKC3_DIV(4), .CLKC3_ENABLE("ENABLE"), .CLKC3_FPHASE(0),
    .CLKC4_CPHASE(76), .CLKC4_DIV(77), .CLKC4_ENABLE("ENABLE"), .CLKC4_FPHASE(0),
    .FBCLK_DIV(1), .FEEDBK_PATH("CLKC0_EXT"), .FIN("10.000"), .FREQ_LOCK_ACCURACY(2),
    .GMC_GAIN(0), .GMC_TEST(14), .ICP_CURRENT(9), .KVCO(2),
    .LPF_CAPACITOR(2), .LPF_RESISTOR(8), .PLLRST_ENA("ENABLE"), .REFCLK_DIV(1),
    .STDBY_ENABLE("DISABLE"), .SYNC_ENABLE("DISABLE")
  ) pll3 (
    .refclk(clk_in_pad), .fbclk(clk_10m), .clkc({clk_lcd_pix_pre, clk_125_pre, clk_lcd_out_unused, clk_adc_out_pre, clk_10m_pre}), .extlock(pll3_lock_unused), .reset(1'h0), .stdby(1'h0),
    .psclk(1'h0), .psclksel(3'h0), .psdown(1'h0), .psstep(1'h0),
    .daddr(6'h00), .dclk(1'h0), .dcs(1'h0), .di(8'h00), .dwe(1'h0));
  // reference straight from the pad, no global buffer in the design
`ifdef HDS2202
  wire clk_lane_pad_pre, pll0_c3_unused;
  EG_PHY_PLL #(
    .CLKC0_CPHASE(1), .CLKC0_DIV(2), .CLKC0_ENABLE("ENABLE"), .CLKC0_FPHASE(0),
    .CLKC1_CPHASE(3), .CLKC1_DIV(4), .CLKC1_ENABLE("ENABLE"), .CLKC1_FPHASE(4),
    .CLKC2_CPHASE(7), .CLKC2_DIV(8), .CLKC2_ENABLE("ENABLE"), .CLKC2_FPHASE(0),
    .CLKC3_CPHASE(1), .CLKC3_DIV(1), .CLKC3_ENABLE("DISABLE"), .CLKC3_FPHASE(0),
    .CLKC4_CPHASE(1), .CLKC4_DIV(1), .CLKC4_FPHASE(0), .DPHASE_SOURCE("ENABLE"),
    .FBCLK_DIV(2), .FEEDBK_PATH("CLKC0_EXT"), .FIN("500.000"), .FREQ_LOCK_ACCURACY(2),
    .GMC_GAIN(6), .GMC_TEST(15), .ICP_CURRENT(13), .KVCO(4),
    .LPF_CAPACITOR(1), .LPF_RESISTOR(2), .PLLRST_ENA("ENABLE"), .REFCLK_DIV(2),
    .STDBY_ENABLE("DISABLE"), .SYNC_ENABLE("DISABLE")
  ) pll0 (
    .refclk(link_clk), .fbclk(clk_lane_fast), .clkc({pll0_c4_unused, pll0_c3_unused, clk_lane_word_pre, clk_lane_pad_pre, clk_lane_fast_pre}), .extlock(pll0_lock), .reset(1'h0), .stdby(1'h0),
    .psclk(1'h0), .psclksel(3'h0), .psdown(1'h0), .psstep(1'h0),
    .daddr(6'h00), .dclk(1'h0), .dcs(1'h0), .di(8'h00), .dwe(1'h0));
`else
  wire pll0_fb, pll0_fb_pre, pll0_c1_unused;
  assign clk_lane_pad = clk_lane_word;  // one clock for the words of the pads and of the fabric
  EG_PHY_PLL #(
    .CLKC0_CPHASE(3), .CLKC0_DIV(4), .CLKC0_ENABLE("ENABLE"), .CLKC0_FPHASE(0),
    .CLKC1_CPHASE(1), .CLKC1_DIV(1), .CLKC1_ENABLE("DISABLE"), .CLKC1_FPHASE(0),
    .CLKC2_CPHASE(3), .CLKC2_DIV(4), .CLKC2_ENABLE("ENABLE"), .CLKC2_FPHASE(0),
    .CLKC3_CPHASE(7), .CLKC3_DIV(8), .CLKC3_ENABLE("ENABLE"), .CLKC3_FPHASE(0),
    .CLKC4_CPHASE(1), .CLKC4_DIV(1), .CLKC4_FPHASE(0), .DPHASE_SOURCE("ENABLE"),
    .FBCLK_DIV(1), .FEEDBK_PATH("CLKC0_EXT"), .FIN("250.000"), .FREQ_LOCK_ACCURACY(2),
    .GMC_GAIN(6), .GMC_TEST(15), .ICP_CURRENT(13), .KVCO(4),
    .LPF_CAPACITOR(1), .LPF_RESISTOR(2), .PLLRST_ENA("ENABLE"), .REFCLK_DIV(1),
    .STDBY_ENABLE("DISABLE"), .SYNC_ENABLE("DISABLE")
  ) pll0 (
    .refclk(link_clk), .fbclk(pll0_fb), .clkc({pll0_c4_unused, clk_lane_word_pre, clk_lane_fast_pre, pll0_c1_unused, pll0_fb_pre}), .extlock(pll0_lock), .reset(1'h0), .stdby(1'h0),
    .psclk(1'h0), .psclksel(3'h0), .psdown(1'h0), .psstep(1'h0),
    .daddr(6'h00), .dclk(1'h0), .dcs(1'h0), .di(8'h00), .dwe(1'h0));
`endif
  EG_PHY_GCLK gclk_clk_in (.clki(clk_in_pad), .clko(clk_in_ref));
  EG_PHY_GCLK gclk_clk_10m (.clki(clk_10m_pre), .clko(clk_10m));
  EG_PHY_GCLK gclk_clk_125 (.clki(clk_125_pre), .clko(clk_125));
  EG_PHY_GCLK gclk_clk_lcd_pix (.clki(clk_lcd_pix_pre), .clko(clk_lcd_pix));
  EG_PHY_GCLK gclk_clk_adc_out (.clki(clk_adc_out_pre), .clko(clk_adc_out));
`ifdef HDS2202
  EG_PHY_GCLK gclk_clk_lane_pad (.clki(clk_lane_pad_pre), .clko(clk_lane_pad));
`else
  EG_PHY_GCLK gclk_pll0_fb (.clki(pll0_fb_pre), .clko(pll0_fb));
`endif
  EG_PHY_GCLK gclk_clk_lane_fast (.clki(clk_lane_fast_pre), .clko(clk_lane_fast));
  EG_PHY_GCLK gclk_clk_lane_word (.clki(clk_lane_word_pre), .clko(clk_lane_word));
endmodule
