// Testbench of the whole chip: the emitted top hds307s_fpga on its pins, with models of the PLLs and the other hard blocks
// (toolchain/sim). Run by fpga/verify/chip/verify.sh; damages.tsv lists the faults it must catch.
//
// Board side: a 10 MHz oscillator, the MCU bus (GD32 EXMC, extended mode A at 120 MHz: tasks wr and rd; the board swaps data
// bits 13 and 14 on the way to the pads) and, in the product image, the two analog-to-digital converters (task adc_rows: the
// signal path from the ADC pins to the bus).
//
// Images, one per define (register rows of each image: regmap_v3.image_caps):
//   none      product image: the debug rows 0x91-0x9F (page 1) and 0xA6-0xA8 are absent (read 0, writes ignored); the
//             screenshot rows 0xA0-0xA5 answer
//   -DTEST    test image (emitted with HDS_TEST_FLAG=1): page 1, DAC phase stepper, out38 toggler
//   -DUT      unit-test image (HDS_REDUCED=1): pull probe and timing test bank, no signal path
//   -DNETLIST netlist after place and route: pin and bus rows only; with -DTEST for a test image
// The last line is RESULT ok=<checks passed> bad=<checks failed>, or TIMEOUT for a void run.
`timescale 1ns/1ps
// LUT4 sim model: toolchain/sim/eg4_logic_sim.v (shared with emit_check.sh)
module tb;
  reg clk_in = 0;
  always #50 clk_in = ~clk_in;                       // 10 MHz board oscillator
  reg ncs = 1, nwe = 1, noe = 1, drv = 0;
  reg [7:0] addr = 0;
  reg [15:0] wdata = 0;
  wire [15:0] bus = drv ? wdata : 16'hzzzz;          // MCU side, MCU bit order
`ifdef NETLIST   // decoded post-route netlist (hds_s7pnr_s<S>.v from chip/pnr.sh, flat, no u_clk_io)
  `ifdef UT       // -> pin/bus rows only; ok/bad compared with the RTL run under the same define
    initial begin $display("BAD NETLIST + UT unsupported"); $finish; end
  `endif
`endif
`ifdef UT
  `define DEBUG_ROWS       // page 1, BW-2 and screenshot rows present (caps page1 / bw2 / shotbuf)
  `define TB_END 4100000   // forced arm + 4 TDC windows (2^15 x 8 ns) + the forced-inversion case (600 us)
`elsif TEST
  `define DEBUG_ROWS
  `define TB_END 24000000  // + the screenshot row after the span swap: the scan reaches picture row 19 (~2.1 ms)
`else
  `define TB_END 19000000  // + the span swap row: up to one LCD frame (375 x 264 pixel clocks at 6.49 MHz = 15.3 ms)
`endif
  integer ok = 0, bad = 0;
  wire lcd_pclk, adc_clk0, dac_clk, out38, out39, out46, lcd_18;
  // The two analog-to-digital converters: one 8-bit code per channel, wired to the pads as on the board (table 'ADC input
  // stage' of the board notes): bits 0..7 of CH1 = adc_d8 .. adc_d15, bits 0..7 of CH2 = adc_d7 d6 d5 d4 d3 d2 d0 d1.
  reg [7:0] adc_ch1 = 0, adc_ch2 = 0;
  wire [15:0] adc_d;
  assign adc_d[15:8] = adc_ch1;
  assign {adc_d[1], adc_d[0], adc_d[2], adc_d[3], adc_d[4], adc_d[5], adc_d[6], adc_d[7]} = adc_ch2;
  realtime t_on = 0;
  always @(posedge lcd_18) t_on = $realtime;
  `define B13 bus[14]
  `define B14 bus[13]
  reg [72:0] probe = 73'h0;
  hds307s_fpga dut (
`ifdef UT
`include "tb_probe.vh"
`endif
    .clk_in(clk_in), .cfg_cclk(1'b0), .cfg_csi_b(1'b1), .cfg_cso_b(1'b1), .cfg_din(1'b0),
    .adc_d0(adc_d[0]), .adc_d1(adc_d[1]), .adc_d2(adc_d[2]), .adc_d3(adc_d[3]), .adc_d4(adc_d[4]), .adc_d5(adc_d[5]),
    .adc_d6(adc_d[6]), .adc_d7(adc_d[7]), .adc_d8(adc_d[8]), .adc_d9(adc_d[9]), .adc_d10(adc_d[10]),
    .adc_d11(adc_d[11]), .adc_d12(adc_d[12]), .adc_d13(adc_d[13]), .adc_d14(adc_d[14]), .adc_d15(adc_d[15]),
    .exmc_a16(addr[0]), .exmc_a17(addr[1]), .exmc_a18(addr[2]), .exmc_a19(addr[3]), .exmc_a20(addr[4]), .exmc_a21(addr[5]),
    .exmc_a22(addr[6]), .exmc_a23(addr[7]), .exmc_ne0(ncs), .exmc_nwe(nwe), .exmc_noe(noe),
    .exmc_d0(bus[0]), .exmc_d1(bus[1]), .exmc_d2(bus[2]), .exmc_d3(bus[3]), .exmc_d4(bus[4]), .exmc_d5(bus[5]), .exmc_d6(bus[6]),
    .exmc_d7(bus[7]), .exmc_d8(bus[8]), .exmc_d9(bus[9]), .exmc_d10(bus[10]), .exmc_d11(bus[11]), .exmc_d12(bus[12]),
    .exmc_d13(`B13), .exmc_d14(`B14), .exmc_d15(bus[15]),
    .lcd_pclk(lcd_pclk), .adc_clk0(adc_clk0), .dac_clk(dac_clk), .out38(out38), .out39(out39), .out46(out46), .lcd_18(lcd_18));
  // Internal signals of the chip. Every other expectation is at a pin or on the bus; these have no pin:
  //   PLL_*    the phase step interface of the capture / DAC PLL. The capture clock leaves the chip nowhere, so its
  //            position is the count of the steps the PLL takes; the PLL also needs a stable output select for 4 clocks
  //            after a step, a rule at its inputs.
  //   MBOOT    the multiboot block: its inputs start a configuration, which the simulation does not model.
  //   UT_BANK  unit-test image only. Read here: whether the bank or the core drives a read (both can hold 0). Written
  //            here: counters (to save 2^24 clocks and whole windows) and faults on nets that no pin reaches.
`ifndef NETLIST
  `define PLL_STEP dut.u_clk_io.pll0_psstep
  `define PLL_DOWN dut.u_clk_io.pll0_psdown
  `define PLL_OUTPUT dut.u_clk_io.pll0_psclksel
  `define PLL_STEP_CLK dut.u_clk_io.clk_125_pll0ref
  `define MBOOT dut.u_clk_io.u_mboot.mboot
  `define UT_BANK dut.u_clk_io.u_unittest
`endif
  // Writes at the timing the MCU firmware uses (mcu/fw/src/fpga_bus.rs WRITE_DSET_ADOPTED 6): extended mode A,
  // WASET 5 HCLK (41.7 ns), WDSET 6 HCLK, WBUSLAT 0. HYPOTHESIS (unmeasured): NWE is low WDSET - 1
  // = 5 HCLK (41.7 ns) and high for the last data-phase HCLK; the tb takes this shorter (conservative) strobe, data driven
  // until NCS rises. Stock DSET 10 = 83.3 ns.
  task wr(input [7:0] a, input [15:0] d); begin
    addr = a; ncs = 0; wdata = d; drv = 1; #41.667 nwe = 0; #41.667 nwe = 1; #8.333 ncs = 1; drv = 0; #8.333;
  end endtask
`include "chip_map.vh"           // R_<NAME> = interface v3 addresses + IMAGE_ID (chip/mk_map_vh.py from regmap_v3)
  // Reads in extended mode A (SNTCFG0 = the stock setting): ASET 5 HCLK with NOE high, NOE low DSET 10 HCLK (83.3 ns), data
  // sampled at the NOE rise; BUSLAT 2 HCLK (16.7 ns) before the next access.
  task rd(input [7:0] a, output [15:0] q); begin
    addr = a; ncs = 0; #41.667 noe = 0; #83.333 q = bus; noe = 1; ncs = 1; #16.667;
  end endtask
`ifdef UT
  task rd_ut(input [7:0] a, output [15:0] q, output h); begin   // rd; h = the unit-test bank drives this read
    addr = a; ncs = 0; #41.667 noe = 0; #83.333 q = bus; h = `UT_BANK.rd; noe = 1; ncs = 1; #16.667;
  end endtask
`endif
  task chk(input c, input [8*80-1:0] what); begin
    if (c) ok = ok + 1; else begin bad = bad + 1; $display("BAD %0s", what); end
  end endtask
  integer n_pclk = 0, n_adc = 0, n_dac = 0, n_step = 0;
  integer n_adc_s = 0, n_dac_s = 0;                  // sleep row: edge counts at the start of a window
  realtime t_slp = 0, slp_off0 = 0, slp_off1 = 0;
  always @(posedge lcd_pclk) n_pclk = n_pclk + 1;
  always @(posedge adc_clk0) n_adc = n_adc + 1;
  always @(posedge dac_clk) n_dac = n_dac + 1;
`ifndef NETLIST
  always @(posedge `PLL_STEP) n_step = n_step + 1;
`endif
  // signed net position (psdown sampled at psstep, as the PLL takes it) = the 0xD0 target, not only a count
  integer ps_net = 0, ps_min = 0;
`ifndef NETLIST
  always @(posedge `PLL_STEP) begin
    ps_net = ps_net + (`PLL_DOWN ? -1 : 1); if (ps_net < ps_min) ps_min = ps_net;
  end
`endif
  reg [15:0] q;
`ifdef UT
  reg h;                         // rd_ut: the unit bank drove the read
`endif
  reg [15:0] c0 [1:8];
  function [15:0] ungray(input [15:0] g); integer i; begin
    ungray[15] = g[15]; for (i = 14; i >= 0; i = i - 1) ungray[i] = ungray[i + 1] ^ g[i];
  end endfunction
  integer k, dt, ca, cc;
  // R1 / R2 rows (clk_io 'R1' DAC phase, 'R2' out38 toggler): phase of dac_clk vs adc_clk0, steps per PLL output, psclksel hold, out38 / out39 edges
  real off0, off1, off2, off3, dt_r;
  function real wrap8(input real x); begin
    wrap8 = x; while (wrap8 > 4.0) wrap8 = wrap8 - 8.0; while (wrap8 < -4.0) wrap8 = wrap8 + 8.0;
  end endfunction
  // the next clock edge; a clock that stands still is a BAD row, not an endless wait
  task adc_edge; fork : adc_wait
    begin @(posedge adc_clk0); disable adc_wait; end
    begin #1000; chk(1'b0, "adc_clk0: no edge within 1 us"); disable adc_wait; end
  join endtask
  task dac_edge; fork : dac_wait
    begin @(posedge dac_clk); disable dac_wait; end
    begin #1000; chk(1'b0, "dac_clk: no edge within 1 us"); disable dac_wait; end
  join endtask
  task dac_offset(output real off); realtime ta; begin
    adc_edge; ta = $realtime; dac_edge; off = $realtime - ta;
  end endtask
  integer n38 = 0, n39 = 0, t38_dac = 0;
  reg b38 = 0;
  realtime t38_0 = 0, t38_1 = 0, t_dac = 0, t38_off = 0;
  always @(posedge dac_clk) t_dac = $realtime;
  always @(out38) begin
    if (n38 == 0) t38_0 = $realtime; if (n38 == 1) t38_1 = $realtime; n38 = n38 + 1;
    if (n38 == 1) t38_off = $realtime - t_dac;                              // first edge's offset after dac_clk
    if (n38 > 1 && ($realtime - t_dac - t38_off > 0.01 || $realtime - t_dac - t38_off < -0.01)) t38_dac = t38_dac + 1;
  end
  always @(out39) n39 = n39 + 1;
`ifndef NETLIST
  integer ps_sel_moved = 0;
  integer c1z = 0;
  reg [2:0] sel_at_step;
  integer pos1 = 0;                // signed step position of output 1, the capture clock; output 2 = the dac_clk pin
  always @(posedge `PLL_STEP) begin
    #0.1; sel_at_step = `PLL_OUTPUT;
    if (sel_at_step == 3'd1) pos1 = pos1 + (`PLL_DOWN ? -1 : 1);
    repeat (4) begin @(posedge `PLL_STEP_CLK); #0.1; if (`PLL_OUTPUT !== sel_at_step) ps_sel_moved = ps_sel_moved + 1; end
  end
`endif
`ifdef UT
  reg inv_a1 = 0;                                    // negative row: A1 chain output = not launch while set
  always @(`UT_BANK.ut_tdc_launch)
    if (inv_a1) force `UT_BANK.ut_tdc_lut7 = ~`UT_BANK.ut_tdc_launch;
  reg inv_ocv37 = 0, inv_ocv38 = 0;                  // A6 negatives: capture 37 / 38 takes not launch while set
  always @(posedge `UT_BANK.ut_core_clk) begin       // after the edge: a force at the edge races the flip-flop that
    #1;                                              // samples it and reads half the samples
    if (inv_ocv37) force `UT_BANK.ut_ocv_cap_37 = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_ocv38) force `UT_BANK.ut_ocv_cap_38 = ~`UT_BANK.ut_tdc_cap_ref;
  end
`endif
`ifndef TEST
`ifndef UT
`ifndef NETLIST
  // ---- Signal path: ADC pins -> capture -> front end -> recorder -> read-out -> bus (product image, task adc_rows).
  // Both converters give a new pseudo-random code at every rising edge of adc_clk0. With both channels on, the chip
  // captures the pads half a period (4 ns, plus the capture phase setting) later, so the data never changes at the capture
  // edge. adc_log holds what was at the pins: {CH2 code, CH1 code} of clock n. A record of consecutive samples read over the
  // bus must be the same codes in the same order.
  localparam ADC_LOG = 8192, ADC_WORDS = 64;         // clocks of pin history (the record ends long before), words per channel
  reg adc_run = 0;
  reg [15:0] adc_next;
  reg [15:0] adc_log [0:ADC_LOG - 1];
  reg [15:0] adc_read [0:2 * ADC_WORDS - 1];         // words from the bus: CH1, then CH2
  integer adc_n = 0, adc_seed = 1;
  always @(posedge adc_clk0) if (adc_run) begin
    adc_next = $random(adc_seed);
    if (adc_next[7:0] == adc_ch1) adc_next[7:0] = ~adc_ch1;         // a new code in every clock
    if (adc_next[15:8] == adc_ch2) adc_next[15:8] = ~adc_ch2;
    {adc_ch2, adc_ch1} = adc_next;
    if (adc_n < ADC_LOG) adc_log[adc_n] = adc_next;
    adc_n = adc_n + 1;
  end

  // the word a sample must read as: two's complement, sign-extended to 16 bits (ch 0 = CH1, 1 = CH2)
  function [15:0] adc_word(input ch, input integer n); reg [7:0] code; begin
    code = ch ? adc_log[n][15:8] : adc_log[n][7:0];
    adc_word = {{8{code[7]}}, code};
  end endfunction
  // number of code bits that differ between the words read of channel ch and the pin history from clock n on
  function integer adc_differ(input ch, input integer n); integer w, b; reg [15:0] x; begin
    adc_differ = 0;
    for (w = 0; w < ADC_WORDS; w = w + 1) begin
      x = adc_read[ch * ADC_WORDS + w] ^ adc_word(ch, n + w);
      for (b = 0; b < 8; b = b + 1) if (x[b] !== 1'b0) adc_differ = adc_differ + 1;
    end
  end endfunction
  // Clock of the pin history where the words read of channel ch begin = the first with less than a quarter of the bits
  // different; -1 = none. Unrelated codes differ in half of the bits; a wrong or dead bit keeps 7 of 8 bits right, so the
  // rows after this one can tell a wrong bit from a wrong channel.
  function integer adc_first(input ch); integer n; begin
    adc_first = -1; n = 0;
    while (adc_first < 0 && n + ADC_WORDS <= ADC_LOG && n + ADC_WORDS <= adc_n) begin
      if (adc_differ(ch, n) < ADC_WORDS * 8 / 4) adc_first = n;
      n = n + 1;
    end
  end endfunction

  // the rows of one channel; first = where its words begin in the pin history
  task adc_judge(input ch, output integer first); integer w, wrong; reg [7:0] was1, was0, differ; reg [15:0] r; begin
    first = adc_first(ch); wrong = 0; was1 = 0; was0 = 0; differ = 0;
    for (w = 0; w < ADC_WORDS; w = w + 1) begin
      r = adc_read[ch * ADC_WORDS + w]; was1 = was1 | r[7:0]; was0 = was0 | ~r[7:0];
      if (first < 0 || r !== adc_word(ch, first + w)) wrong = wrong + 1;
      if (first >= 0) differ = differ | (r ^ adc_word(ch, first + w));
    end
    $display("INFO CH%0d signal path: first word = clock %0d of the pin history, %0d of %0d samples wrong, wrong bits %b",
             ch + 1, first, wrong, ADC_WORDS, differ);
    chk(first >= 0, ch ? "CH2 signal path: the words read do not follow the CH2 pins"
                       : "CH1 signal path: the words read do not follow the CH1 pins");
    chk(wrong == 0, ch ? "CH2 signal path: a sample on the bus is not the code at the pins"
                       : "CH1 signal path: a sample on the bus is not the code at the pins");
    chk(&was1 && &was0, ch ? "CH2 signal path: a sample bit never changes"
                           : "CH1 signal path: a sample bit never changes");
  end endtask

  integer adc_first1, adc_first2;
  task adc_rows; begin
    // front end neutral: offset 0, limits -128 .. 127, gain 1024 / 1024, DC coupling (code 1)
    wr(`R_ADC_OFS_A, 16'h0000); wr(`R_OVER_THR_A, 16'h007F); wr(`R_UNDER_THR_A, 16'hFF80); wr(`R_CLAMP_VALS_A, 16'h7F80);
    wr(`R_ADC_OFS_B, 16'h0000); wr(`R_OVER_THR_B, 16'h007F); wr(`R_UNDER_THR_B, 16'hFF80); wr(`R_CLAMP_VALS_B, 16'h7F80);
    wr(`R_GAIN_A, 16'd1024); wr(`R_GND_POS_A, 16'h0000); wr(`R_FE_CH1, 16'h0001);
    wr(`R_GAIN_B, 16'd1024); wr(`R_GND_POS_B, 16'h0000); wr(`R_FE_CH2, 16'h0001);
    // both channels, every sample (interval 1 clock, no averaging), record of 1024 elements around the trigger
    // (lengths as the MCU firmware sets them: half the depth + 15 before, + 17 after)
    wr(`R_CH_ENABLE, 16'h0003);
    wr(`R_SAMPLE_RELOAD_LO, 16'h0000); wr(`R_SAMPLE_RELOAD_HI, 16'h0000);
    wr(`R_INTERLEAVE, 16'h0000); wr(`R_PEAK, 16'h0000);
    wr(`R_DEPTH, 16'd1024); wr(`R_SEG_LOG2, 16'h0000);
    wr(`R_PRE_LEN_LO, 16'd527); wr(`R_PRE_LEN_HI, 16'h0000); wr(`R_POST_LEN_LO, 16'd529); wr(`R_POST_LEN_HI, 16'h0000);
    // edge trigger on CH1 at +-16 codes, single sweep: one record, then stop
    wr(`R_TRIG_HI_CH1, 16'h0010); wr(`R_TRIG_LO_CH1, 16'hFFF0);
    wr(`R_TRIG_LEVEL_MODE, 16'h0000); wr(`R_TRIG_SOURCE, 16'h0000); wr(`R_TRIG_SLOPE, 16'h0000); wr(`R_TRIG_SWEEP, 16'h0002);
    wr(`R_TRIG_TYPE, 16'h0000);
    // window: ADC_WORDS elements from the middle of the record, no reduction
    wr(`R_ZIP, 16'h0001); wr(`R_WIN_START, 16'd400); wr(`R_WIN_LEN, ADC_WORDS);
    adc_run = 1;
    wr(`R_SCAN, 16'h0000); wr(`R_STOP_REQ, 16'h0000); wr(`R_RUN, 16'h0001);
    wr(`R_CMD_RUN_HOLD, 16'h0001); wr(`R_CMD_ARM, 16'h0001);
    // the record ends by itself: status [0] stopped; the forced trigger only helps when no edge comes
    q = 0; k = 0;
    while (q[0] !== 1'b1 && k < 40) begin #1000; wr(`R_CMD_FORCE, 16'h0001); rd(`R_STATUS, q); k = k + 1; end
    chk(q[1:0] === 2'b11, "signal path: no finished record (status [0] stopped, [1] record there)");
    wr(`R_CMD_TAKE, 16'h0001);
    q = 0; k = 0;
    while (q[4] !== 1'b1 && k < 40) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    chk(q[4] === 1'b1, "signal path: the taken record is not ready (status [4])");
    for (k = 0; k < ADC_WORDS; k = k + 1) begin rd(`R_FIFO_A, q); adc_read[k] = q; end
    for (k = 0; k < ADC_WORDS; k = k + 1) begin rd(`R_FIFO_B, q); adc_read[ADC_WORDS + k] = q; end
    wr(`R_CMD_RELEASE, 16'h0001);
    adc_run = 0;
    adc_judge(1'b0, adc_first1);
    adc_judge(1'b1, adc_first2);
    chk(adc_first1 >= 0 && adc_first1 == adc_first2, "signal path: CH1 and CH2 do not have the same latency");
  end endtask
`endif
`endif
`endif
  initial begin
    #3000;                                           // PLL lock (model: 2 reference edges) + synchronisers
`ifdef DEBUG_ROWS
    for (k = 1; k <= 8; k = k + 1) begin rd(8'h90 + k, q); c0[k] = ungray(q); end
`endif
    chk(n_pclk > 10 && n_adc > 200, "clocks: lcd_pclk / adc_clk0 not running");
    chk(n_dac == 0, "dac_clk runs with gen_on = 0");
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 fpga_ready != 1"); $display("INFO 0x49 = %h", q);
    rd(`R_IMAGE_ID, q); chk(q === `IMAGE_ID, "0xBE image ID"); $display("INFO 0xBE = %h", q);
    // boot reads the fw checks before it trusts an image
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "0x04 map_rev = regmap_v3.MAP_REV");
`ifdef UT
    rd(`R_CAPS, q); chk(q === `CAPS_UNIT, "0x05 caps = regmap_v3.image_caps(reduced)");
`elsif TEST
    rd(`R_CAPS, q); chk(q === `CAPS_TEST, "0x05 caps = regmap_v3.image_caps(test flag) = CAPS_TEST");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`else
    rd(`R_CAPS, q); chk(q === `CAPS_PRODUCT, "0x05 caps = regmap_v3.image_caps(product)");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`endif
    // multiboot (clk_io MultibootTrigger, regmap_v3.RELOAD_SLOTS): the pad-order keys do not
    // reboot; key A -> rebootn low pulse + address 0x00; key B -> pulse + address 0x10, held across the release (0)
    // until the next key
    wr(`R_IMAGE_ID, 16'hB007); wr(`R_IMAGE_ID, 16'h0000); wr(`R_IMAGE_ID, 16'hB00B); wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(`MBOOT.reboots == 0, "0xB007 / 0xB00B (pad-order keys) rebooted");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY); #200;
`ifndef NETLIST
    chk(`MBOOT.reboots == 1, "slot A key did not reboot");
    chk(`MBOOT.addr === `RELOAD_ADDR_A, "slot A key: MBOOT address != slot A");
`endif
    wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(`MBOOT.rebootn === 1'b1 && `MBOOT.addr === `RELOAD_ADDR_A,
        "slot A release: rebootn not high / address moved");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); #200;
`ifndef NETLIST
    chk(`MBOOT.reboots == 2 && `MBOOT.rebootn === 1'b0,
        "slot B key did not start a rebootn pulse");
    chk(`MBOOT.addr === `RELOAD_ADDR_B, "slot B key: MBOOT address != slot B");
`endif
    wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(`MBOOT.rebootn === 1'b1 && `MBOOT.reboots == 2,
        "slot B release: rebootn not high");
    chk(`MBOOT.addr === `RELOAD_ADDR_B, "slot B release: MBOOT address left slot B");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, 16'h0000); #200;   // leave the trigger at slot A
`ifndef NETLIST
    chk(`MBOOT.addr === `RELOAD_ADDR_A && `MBOOT.reboots == 3,
        "slot A key after B: address != slot A");
`endif
    chk(out46 === 1'b0, "out46 offset PWM high at offset_ch1 = 0");
    wr(`R_OFFSET_CH1, 16'hFFFF); #1000;
    chk(out46 === 1'b1, "out46 offset PWM low at offset_ch1 = FFFF");
    wr(`R_GEN_ON, 16'h0001); #1000;
    chk(n_dac > 50, "dac_clk stopped with gen_on = 1");
    // sleep 0xB9 (clk_io SleepLatch): 0b011 holds adc_clk0 and dac_clk
    // low (no edge in 1 us, pads 0), 0b111 the same (bit 2 core clock stop DEFERRED: the core still answers); the 0xBE
    // trigger latches hold through the 0xB9 writes (shared enable mb_dec); a write of 0 restores both pad clocks at the
    // dac_clk vs adc_clk0 phase of before the sleep (gated by ODDR data only, the PLL outputs never stop)
    adc_edge; t_slp = $realtime; dac_edge; slp_off0 = $realtime - t_slp;
    wr(`R_SLEEP, 16'h0003); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc == n_adc_s && n_dac == n_dac_s && adc_clk0 === 1'b0 && dac_clk === 1'b0, "sleep 0b011: adc_clk0 / dac_clk not held low");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "sleep 0b011: core read (0x04) failed");
    wr(`R_SLEEP, 16'h0007); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc == n_adc_s && n_dac == n_dac_s && adc_clk0 === 1'b0 && dac_clk === 1'b0, "sleep 0b111: adc_clk0 / dac_clk not held low");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "sleep 0b111: core read (0x04) failed (bit 2 deferred: core runs)");
`ifndef NETLIST
    chk(`MBOOT.addr === `RELOAD_ADDR_A && `MBOOT.reboots == 3 &&
        `MBOOT.rebootn === 1'b1, "sleep writes moved the 0xBE trigger latches");
`endif
    wr(`R_SLEEP, 16'h0000); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc - n_adc_s > 100 && n_dac - n_dac_s > 100, "sleep 0: adc_clk0 / dac_clk not restored");
    adc_edge; t_slp = $realtime; dac_edge; slp_off1 = $realtime - t_slp;
    $display("INFO sleep: dac_clk vs adc_clk0 %0.4f ns before, %0.4f ns after wake", slp_off0, slp_off1);
    chk(slp_off1 - slp_off0 > -0.001 && slp_off1 - slp_off0 < 0.001, "sleep 0: dac_clk vs adc_clk0 phase changed");
    // PLL0 absolute phase stepper (contract row 0xD0/0xD1): 0xD0 = absolute value,
    // pulses = |new - old| position; one step per PS_GAP 8 ps clocks = 64 ns
    wr(`R_CAP_PHASE, 16'h0005); wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 5 && ps_net == 5, "psstep pulses != 0xD0 = 5 / net +5"); $display("INFO psstep pulses = %0d", n_step);
`endif
    wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 5, "bare 0xD1 re-apply: 0 pulses");
`endif
    wr(`R_CAP_PHASE, 16'h0103); wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 13 && ps_net == -3, "0x103: +5 -> -3 = 8 down");
`endif
    wr(`R_CAP_PHASE, 16'h01FB); wr(`R_CMD_CAP_PHASE, 16'h0001); #17000;
`ifndef NETLIST
    chk(n_step == 261 && ps_net == -251, "0x1FB: -3 -> -251 = 248 down");
`endif
    wr(`R_CAP_PHASE, 16'h0008); wr(`R_CMD_CAP_PHASE, 16'h0001); #17500;
`ifndef NETLIST
    chk(n_step == 520 && ps_net == 8, "0x008: -251 -> +8 = 259 up");
`endif
    wr(`R_CAP_PHASE, 16'h0010); wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 528 && ps_net == 16, "0x010: +8 -> +16 = 8 up");
`endif
    wr(`R_CAP_PHASE, 16'h0000); wr(`R_CMD_CAP_PHASE, 16'h0001); wr(`R_OFFSET_CH1, 16'h0000); #1500;
`ifndef NETLIST
    chk(n_step == 544 && ps_net == 0, "0x000: +16 -> 0 = 16 down");
`endif
    chk(out46 === 1'b0, "write right after cmd_cap_phase lost (offset_ch1 = 0: out46 low)");
    $display("INFO psstep pulses total = %0d", n_step);
    chk(lcd_18 === 1'b0, "lcd_18 high before 1000 px after power-up");   // low ~1000 pixel clocks (154 us), then high
`ifdef DEBUG_ROWS
    // unit test bank (fpga/hds307s/unittest.py, docs/44): read-only 0x91..0x9F on the strobe path (caps page1)
    #(103000 - $time);                               // 100 us after the first counter reads
    for (k = 1; k <= 8; k = k + 1) begin
      rd(8'h90 + k, q); dt = ungray(q) - c0[k]; $display("INFO bank 0x%h counter delta %0d (x4096 edges / 100 us)", 8'h90 + k, dt);
      if (k == 2 || k == 3 || k == 7 || k == 8) chk(dt >= 2 && dt <= 4, "bank 125 MHz counter");
    end
    rd(8'h99, q); chk(q === 16'h0003, "bank PLL locks != 3"); $display("INFO bank 0x99 locks = %h", q);
    rd(8'h9B, q); chk(ungray(q) == 544, "bank psstep count != 544"); $display("INFO bank 0x9B psstep = %0d", ungray(q));
    rd(8'h9A, q); chk(ungray(q) == 545, "bank psdone count != 544 + 1 (idle high)"); $display("INFO bank 0x9A psdone = %0d", ungray(q));
    rd(8'h9C, q); chk(q === 16'h0001, "bank BRAM probe not done/ok"); $display("INFO bank 0x9C probe = %h", q);
    rd(8'h9D, q); chk(q === 16'h0000, "bank BRAM init mismatches");
    rd(8'h9E, q); chk(q === 16'hF405 || q === 16'hA5C3, "bank BRAM rdw word"); $display("INFO bank 0x9E rdw = %h", q);
    rd(8'h9F, q); chk(q === 16'hA5C3, "bank BRAM write readback"); $display("INFO bank 0x9F = %h", q);
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 on the strobe path");
`endif
    // mid-run retarget: 0x1FB (-251) then 0x005 within 1 us -> walk turns back, ends at +5 net
    ps_min = 0; ca = n_step;
    wr(`R_CAP_PHASE, 16'h01FB); wr(`R_CMD_CAP_PHASE, 16'h0001); #600;
    wr(`R_CAP_PHASE, 16'h0005); wr(`R_CMD_CAP_PHASE, 16'h0001); #3000;
`ifndef NETLIST
    chk(ps_net == 5 && ps_min < 0 && ps_min > -251 && n_step - ca == 5 - 2 * ps_min,
        "mid-run retarget 0x1FB -> 0x005: net +5 after a partial down walk");
`endif
    $display("INFO retarget: down to %0d, net %0d, pulses %0d", ps_min, ps_net, n_step - ca);
`ifdef DEBUG_ROWS   // BW-2 rows 0xA6-0xA8 (caps bw2)
    // ---- R1 (clk_io 'R1'): 0xAF = absolute DAC (C2) target, own position counter; capture (C1) untouched.
    // Pin rows: dac_clk edge vs adc_clk0 (PLL3, fixed) moves by 125 ps per DAC step and returns exactly at 0xAF = 0.
    dac_offset(off0);
`ifndef NETLIST
    // C1 is compared relative to its position here (FW position +5 after the retarget row; pos1 counts every step since sim start)
    c1z = pos1 - 5;
    $display("INFO R1 start: C1 position %0d", pos1);
`endif
    dt_r = wrap8(off0 - slp_off1);
    chk(dt_r > -0.001 && dt_r < 0.001, "R1 default: the 0xD0/0xD1 steps so far moved dac_clk");
    wr(`R_ETS_DAC_PHASE, 16'h0005); #2000;
    dac_offset(off1); dt_r = wrap8(off1 - off0 - 0.625);
    $display("INFO R1 0xAF=5: dac_clk vs adc_clk0 %0.4f -> %0.4f ns", off0, off1);
    chk(dt_r > -0.01 && dt_r < 0.01, "R1 0xAF = 5: dac_clk 625 ps later vs adc_clk0");
`ifndef NETLIST
    chk(pos1 - c1z == 5, "R1 0xAF = 5: C1 unchanged");
`endif
    wr(`R_CAP_PHASE, 16'h0103); wr(`R_CMD_CAP_PHASE, 16'h0001); #2000;           // FW capture walk while the DAC sits at +5
    dac_offset(off2); dt_r = wrap8(off2 - off1);
    chk(dt_r > -0.01 && dt_r < 0.01, "R1 capture walk does not move dac_clk");
`ifndef NETLIST
    chk(pos1 - c1z == -3, "R1 0xD0 = 0x103 with DAC +5: C1 -3");
`endif
    wr(`R_ETS_DAC_PHASE, 16'h0108); wr(`R_CAP_PHASE, 16'h0002); wr(`R_CMD_CAP_PHASE, 16'h0001); #4000;   // both walks at once (interleaved steps)
    dac_offset(off2); dt_r = wrap8(off2 - off0 + 1.0);
    chk(dt_r > -0.01 && dt_r < 0.01, "R1 both at once: dac_clk 1 ns earlier (8 steps) vs adc_clk0");
`ifndef NETLIST
    chk(pos1 - c1z == 2, "R1 both at once: C1 +2");
`endif
    wr(`R_ETS_DAC_PHASE, 16'h0000); wr(`R_CAP_PHASE, 16'h0005); wr(`R_CMD_CAP_PHASE, 16'h0001); #4000;   // restore
    dac_offset(off3); dt_r = wrap8(off3 - off0);
    $display("INFO R1 restore: dac_clk vs adc_clk0 %0.4f ns (start %0.4f)", off3, off0);
    chk(dt_r > -0.001 && dt_r < 0.001, "R1 0xAF = 0: dac_clk phase restored exactly");
`ifndef NETLIST
    chk(pos1 - c1z == 5, "R1 restore: C1 +5");
    chk(ps_sel_moved == 0, "R1: psclksel never changed within 4 ps clocks after a psstep");
    $display("INFO R1 steps: total %0d, psclksel glitches %0d", n_step, ps_sel_moved);
`endif
    // ---- R2 (clk_io 'R2'): out38 toggler, dac domain; off = fectl value; bursts end on their own; run 0 stops
    b38 = out38; n38 = 0; n39 = 0; t38_dac = 0; #2000;
    chk(n38 == 0 && n39 == 0, "R2 default: out38 / out39 static (toggler off)");
    wr(`R_TOGGLE_HALF, 16'h0004); #500;                                  // half period 4 DAC clocks; run still 0
    chk(n38 == 0, "R2 half-period write alone does not start");
    t38_0 = 0; wr(`R_TOGGLE_CTL, 16'h0031); #2000;                     // 3 periods, run
    $display("INFO R2 burst 3 x 64 ns: %0d edges, first half %0.3f ns", n38, t38_1 - t38_0);
    chk(n38 == 6 && n39 == 0 && out38 === b38, "R2 burst 3 periods: 6 out38 edges, out39 none, ends at the fectl value");
    chk(t38_1 - t38_0 > 31.99 && t38_1 - t38_0 < 32.01, "R2 inverted half = 4 DAC clocks (32 ns)");
    $display("INFO R2 out38 edge offset after dac_clk posedge %0.3f ns", t38_off);
    chk(t38_dac == 0, "R2 out38 edges at one fixed offset after dac_clk (DAC clock grid)");
    n38 = 0; #2000; chk(n38 == 0, "R2 burst end: no more edges");
    wr(`R_TOGGLE_CTL, 16'h0000); wr(`R_TOGGLE_HALF, 16'h0000); #500; n38 = 0; wr(`R_TOGGLE_CTL, 16'h0001); #40000;   // default half 1024 (8.192 us), continuous
    $display("INFO R2 default half, continuous: %0d edges in 40 us, first half %0.3f ns", n38, t38_1 - t38_0);
    chk(n38 == 5 && t38_1 - t38_0 > 8191.99 && t38_1 - t38_0 < 8192.01, "R2 default half period 1024 DAC clocks, continuous");
    wr(`R_TOGGLE_CTL, 16'h0000); #100; n38 = 0; #20000;
    chk(n38 == 0 && out38 === b38, "R2 run 0 stops at once, out38 = fectl value");
    dac_offset(off2); dt_r = wrap8(off2 - off0);
    chk(dt_r > -0.001 && dt_r < 0.001, "R2 does not move the DAC phase");
`else   // product: BW-2 rows absent (caps bw2 clear): writes ignored, no DAC phase step, out38 never toggles
`ifndef NETLIST
    ca = n_step;
`endif
    b38 = out38; n38 = 0; n39 = 0; dac_offset(off0);
    wr(`R_ETS_DAC_PHASE, 16'h0005); wr(`R_TOGGLE_HALF, 16'h0004); wr(`R_TOGGLE_CTL, 16'h0031); #4000;
`ifndef NETLIST
    chk(n_step == ca, "product: 0xA6 write ignored (no PLL0 step)");
`endif
    dac_offset(off1); dt_r = wrap8(off1 - off0);
    chk(dt_r > -0.001 && dt_r < 0.001, "product: 0xA6 write ignored (dac_clk vs adc_clk0 unchanged)");
    chk(n38 == 0 && n39 == 0 && out38 === b38, "product: 0xA7 / 0xA8 writes ignored (out38 static = fectl value)");
    wr(`R_ETS_DAC_PHASE, 16'h0000); wr(`R_TOGGLE_CTL, 16'h0000); wr(`R_TOGGLE_HALF, 16'h0000);
`endif
`ifdef UT   // unit-test image (HDS_REDUCED=1 emit, docs/44): pull probe + TDC rows (regmap_v3.TEST_ROWS), no test PLLs
    rd(`R_UT_REV, q); chk(q === `UT_REV, "0xB0 ut_rev = regmap_v3.UNIT_REV (chip_map.vh)");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "unit image: map_rev = regmap_v3.MAP_REV");
    rd(`R_CAPS, q); chk(q[8] === 1'b1 && q[9] === 1'b1, "unit image: caps unit_bank [8] + pull_probe [9]");
    // pull probe: levels follow the pads (2 FF in ps), 'changed' stays 0 before arm, sticky after
    probe = {9'h1A5, 64'hDEADBEEF_0123ABCD}; #200;
    rd(`R_UT_PROBE_LEVEL_0, q); chk(q === 16'hABCD, "level 0 = balls 0..15"); rd(`R_UT_PROBE_LEVEL_1, q); chk(q === 16'h0123, "level 1 = balls 16..31");
    rd(`R_UT_PROBE_LEVEL_2, q); chk(q === 16'hBEEF, "level 2 = balls 32..47"); rd(`R_UT_PROBE_LEVEL_3, q); chk(q === 16'hDEAD, "level 3 = balls 48..63");
    rd(`R_UT_PROBE_LEVEL_4, q); chk(q === 16'h01A5, "level 4 = balls 64..72");
    rd(`R_UT_PROBE_CHANGED_0, q); chk(q === 16'h0000, "changed 0: none before arm (pads moved before arm)");
    `UT_BANK.ut_arm_cnt = 25'h0FFFFF0; #300;          // arm now (2^24 ps clocks in silicon)
    rd(`R_UT_TDC_STATUS, q); chk(q[4] === 1'b1, "tdc_status bit 4 armed");
    probe[5] = ~probe[5]; probe[70] = ~probe[70]; #200; probe[5] = ~probe[5]; #200;   // a pulse on ball 5, a step on 70
    rd(`R_UT_PROBE_CHANGED_0, q); chk(q === 16'h0020, "changed 0 = ball 5 only"); rd(`R_UT_PROBE_CHANGED_1, q); chk(q === 16'h0000, "changed 1 none");
    rd(`R_UT_PROBE_CHANGED_2, q); chk(q === 16'h0000, "changed 2 none"); rd(`R_UT_PROBE_CHANGED_3, q); chk(q === 16'h0000, "changed 3 none");
    rd(`R_UT_PROBE_CHANGED_4, q); chk(q === 16'h0040, "changed 4 = ball 70 (bit 6)");
    rd(`R_UT_PROBE_LEVEL_4, q); chk(q === 16'h01E5, "level 4: ball 70 now 1");
    probe[17] = ~probe[17]; probe[34] = ~probe[34]; probe[51] = ~probe[51]; #200;      // one ball per word: a word swap
    probe[17] = ~probe[17]; probe[34] = ~probe[34]; probe[51] = ~probe[51]; #200;      // or a dead word reads wrong
    rd(`R_UT_PROBE_CHANGED_1, q); chk(q === 16'h0002, "changed 1 = ball 17 (bit 1)"); rd(`R_UT_PROBE_CHANGED_2, q); chk(q === 16'h0004, "changed 2 = ball 34 (bit 2)");
    rd(`R_UT_PROBE_CHANGED_3, q); chk(q === 16'h0008, "changed 3 = ball 51 (bit 3)");
    // TDC (zero-delay sim): A1..A4 keep the launch polarity and sample the reference instant -> hold 0; A0 (falling edge)
    // is all-or-nothing per phase (0 or 32768); a polarity slip reads 32768 on A1..A4, an uncounted capture 32767
    rd(`R_UT_TDC_STATUS, q); cc = q[3:0]; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(((q[3:0] - cc) & 15) >= 2, "tdc_status sequence advanced >= 2 windows in 600 us");
    $display("INFO TDC seq %0d -> %0d", cc, q[3:0]);
    rd(`R_UT_TDC_HOLD_HALF, q); chk(q === 16'h0000 || q === 16'h8000, "A0 half: 0 or 32768 in zero-delay sim"); $display("INFO A0 = %0d", q);
    rd(`R_UT_TDC_HOLD_LUT, q); chk(q === 16'h0000, "A1 lut hold 0 (polarity kept)");
    rd(`R_UT_TDC_HOLD_CARRY, q); chk(q === 16'h0000, "A2 carry hold 0 (armed: carry out = launch)");
    rd(`R_UT_TDC_HOLD_FAN, q); chk(q === 16'h0000, "A3 fan hold 0");
    rd(`R_UT_TDC_HOLD_BRAM, q); chk(q === 16'h0000, "A4 bram hold 0 (do[0] = launch)");
    rd(`R_UT_TDC_HOLD_DSP, q); chk(q === 16'h0000, "A5 dsp hold 0 (p[0] = launch two clocks later)");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h0000, "A6 ocv hold 0 (every capture pair = launch)");
    // A6 index + mux: pair 37 selected for >= 2 whole windows; inverting pair 38 must not show, pair 37 must
    `UT_BANK.ut_ocv_idx = 6'd37; `UT_BANK.ut_ocv_dwell = 0; inv_ocv38 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] = A6 index 37 latched with the hold");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h0000, "A6 pair 37 hold 0 while pair 38 is inverted (mux index exact)");
    inv_ocv38 = 0; release `UT_BANK.ut_ocv_cap_38;
    `UT_BANK.ut_ocv_dwell = 0; inv_ocv37 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] still 37");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h8000, "A6 pair 37 counts 32768 when inverted"); $display("INFO A6 pair 37 inverted = %0d", q);
    inv_ocv37 = 0; release `UT_BANK.ut_ocv_cap_37;
    // negative: an inverted A1 chain reads 32768 = catches a dead counter or a collapsed chain; A3 unaffected.
    // Re-forced on every launch edge (iverilog freezes a force whose right side is in another module: it read 16384)
    inv_a1 = 1; force `UT_BANK.ut_tdc_lut7 = ~`UT_BANK.ut_tdc_launch; #600000;
    rd(`R_UT_TDC_HOLD_LUT, q); chk(q === 16'h8000, "A1 counts 32768 when inverted"); $display("INFO A1 inverted = %0d", q);
    rd(`R_UT_TDC_HOLD_FAN, q); chk(q === 16'h0000, "A3 unaffected");
    rd(`R_UT_TDC_HOLD_DSP, q); chk(q === 16'h0000, "A5 unaffected (a dsp hold wired to A1 reads 32768)");
    inv_a1 = 0; release `UT_BANK.ut_tdc_lut7;
    // the bank answers its rows only: the rev-9 addresses (v3 rows now) and the free window ends are not bank reads
    rd_ut(8'h52, q, h); chk(h === 1'b0, "0x52 (v3 win_len) not a bank read");
    rd_ut(8'h5E, q, h); chk(h === 1'b0, "0x5E (v3 fifo_a) not a bank read");
    rd_ut(8'h0F, q, h); chk(h === 1'b0, "0x0F (v3 events) not a bank read");
    rd_ut(8'hB9, q, h); chk(h === 1'b0, "0xB9 (free) not a bank read"); rd_ut(8'hDA, q, h); chk(h === 1'b0, "0xDA (free) not a bank read");
    rd_ut(`R_UT_TDC_HOLD_OCV, q, h); chk(h === 1'b1, "0xB8 is a bank read"); rd_ut(`R_UT_PROBE_CHANGED_4, q, h); chk(h === 1'b1, "0xD9 is a bank read");
`else
`ifndef NETLIST
    rd(`R_UT_REV, q); chk(q === 16'h0000, "full: 0xB0 absent, reads 0");
    rd(`R_UT_PROBE_LEVEL_0, q); chk(q === 16'h0000, "full: 0xD0 absent, reads 0");
`ifdef TEST
    rd(`R_UT_CLK_PLL0REF, q); chk(q !== 16'h0000 && ^q !== 1'bx, "test: 0x92 page 1 answers (125 MHz counter not 0)");
`else
    adc_rows;
    // product image: page 1 (0x91-0x9F) and 0xA6-0xA8 are absent and read 0; 0x49 / 0xBE answer without them
    rd(`R_UT_CLK_PLL0REF, q); chk(q === 16'h0000, "product: 0x92 page 1 absent, reads 0");
    rd(`R_UT_BRAM_STATUS, q); chk(q === 16'h0000, "product: 0x9C BRAM probe absent: reads 0");
    rd(`R_ETS_DAC_PHASE, q); chk(q === 16'h0000, "product: 0xA6 ets_dac_phase absent: reads 0");
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "product: 0x49 = 1 without the bank");
    rd(`R_IMAGE_ID, q); chk(q === `IMAGE_ID, "product: 0xBE image ID without the bank");
`endif
    rd(8'h90, q); chk(q === 16'h0000, "full: 0x90 reads 0");
    // interface v3 status / events from the blocks (docs/46 §3; top.py wiring): span_ptr 0 + one span_data word + the
    // swap strobe -> status [6] span_pending until the next LCD frame start (polled, <= one frame), then events [2]
    // span_swap (W1C); overlay_ptr 19200 (past its stream) -> events [4] stream_overrun
    wr(`R_EVENTS, 16'hFFFF);
    wr(`R_SPAN_PTR, 16'h0000); wr(`R_SPAN_DATA, 16'h0A05); wr(`R_CMD_SPAN_SWAP, 16'h0001); #200;
    rd(`R_STATUS, q); chk(q[6] === 1'b1, "status [6] span_pending after span_ptr + span_data + cmd_span_swap");
    k = 0; while (q[6] === 1'b1 && k < 1800) begin #10000; rd(`R_STATUS, q); k = k + 1; end
    $display("INFO span swap after %0d x 10 us", k);
    chk(q[6] === 1'b0, "status [6] span_pending cleared at the next LCD frame start");
    rd(`R_EVENTS, q); chk(q[2] === 1'b1, "events [2] span_swap set by the swap");
    wr(`R_EVENTS, 16'h0004); rd(`R_EVENTS, q); chk(q[2] === 1'b0, "events [2] span_swap cleared by W1C");
    wr(`R_OVERLAY_PTR, 16'd19200); #200;
    rd(`R_EVENTS, q); chk(q[4] === 1'b1, "events [4] stream_overrun after overlay_ptr 19200");
    wr(`R_EVENTS, 16'hFFFF);
`ifdef TEST
    // screenshot path (caps shotbuf, docs/39), right after the span swap (a frame start just passed), window at pixel 6090;
    // the pixel values are judged by v3stim ui_shot (UISHOT). 0xA4 is 0 while the capture is open, then 1.
    wr(`R_SHOT_ENABLE, 16'h0001); wr(`R_SHOT_ADDR_LO, 16'd6090); wr(`R_SHOT_ADDR_HI, 16'h0000); wr(`R_SHOT_STROBE, 16'h0001);
    rd(`R_SHOT_READY, q); chk(q === 16'h0000, "test: 0xA4 0 right after the 0xA0 strobe (capture open)");
    k = 0; while (q !== 16'h0001 && k < 1800) begin #10000; rd(`R_SHOT_READY, q); k = k + 1; end
    $display("INFO shot ready after %0d x 10 us", k);
    chk(q === 16'h0001, "test: 0xA4 ready within one LCD frame");
    rd(`R_SHOT_FIFO, q); rd(`R_SHOT_FIFO, q);   // the pixel values = v3stim ui_shot (UISHOT); here: two pops, then no underrun
    rd(`R_EVENTS, q); chk(q[3] === 1'b0, "test: no FIFO underrun on the shot reads");
    wr(`R_SHOT_ENABLE, 16'h0000);
`else
    // screenshot path (caps shotbuf, docs/39), right after the span swap (a frame start just passed), window at pixel 6090;
    // the pixel values are judged by v3stim ui_shot (UISHOT). 0xA4 is 0 while the capture is open, then 1.
    wr(`R_SHOT_ENABLE, 16'h0001); wr(`R_SHOT_ADDR_LO, 16'd6090); wr(`R_SHOT_ADDR_HI, 16'h0000); wr(`R_SHOT_STROBE, 16'h0001);
    rd(`R_SHOT_READY, q); chk(q === 16'h0000, "product: shot path answers: 0xA4 0 right after the 0xA0 strobe (capture open)");
    k = 0; while (q !== 16'h0001 && k < 1800) begin #10000; rd(`R_SHOT_READY, q); k = k + 1; end
    $display("INFO product shot ready after %0d x 10 us", k);
    chk(q === 16'h0001, "product: shot path answers: 0xA4 ready within one LCD frame");
    rd(`R_SHOT_FIFO, q); rd(`R_SHOT_FIFO, q);   // the pixel values = v3stim ui_shot (UISHOT); here: two pops, then no underrun
    rd(`R_EVENTS, q); chk(q[3] === 1'b0, "product: shot path answers: no FIFO underrun on the shot reads");
    wr(`R_SHOT_ENABLE, 16'h0000);
`endif
`endif
`endif
    while (lcd_18 !== 1'b1 && $realtime < 400000) #1000;
    $display("INFO lcd_18 on at %0t (power-up preset)", t_on);
    chk(lcd_18 === 1'b1 && t_on > 150000 && t_on < 400000, "lcd_18 on >= 1000 px after power-up");
    $display("RESULT ok=%0d bad=%0d", ok, bad); $finish;
  end
  initial begin #`TB_END; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line
endmodule
