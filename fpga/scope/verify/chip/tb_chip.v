// Testbench of the whole chip: the emitted top hds307s_fpga on its pins, with models of the PLLs
// and the other hard blocks (toolchain/sim). Run by fpga/scope/verify/chip/verify.sh; damages.tsv lists
// the faults it must catch. Board side: a 10 MHz oscillator, the MCU bus (GD32 EXMC, extended mode
// A at 120 MHz; the board swaps data bits 13 and 14 on the way to the pads) and, in the product
// image, the two analog-to-digital converters. One image per define (regmap_v3.IMAGE_KINDS): none =
// product, -DTEST = debug rows, -DUT = unit-test bank, -DNETLIST = netlist after place and route
// (pin and bus rows only); +adc_bit_stuck: the pad of CH1 bit 3 stays 0. Last line RESULT
// ok=<checks passed> bad=<checks failed>, or TIMEOUT for a void run. More: chip/README.md.
`timescale 1ns/1ps
module tb;
  reg clk_in = 0;
  always #50 clk_in = ~clk_in;                       // 10 MHz board oscillator
  reg ncs = 1, nwe = 1, noe = 1, drv = 0;
  reg [7:0] addr = 0;
  reg [15:0] wdata = 0;
  wire [15:0] bus = drv ? wdata : 16'hzzzz;          // MCU side, MCU bit order
// decoded post-route netlist (hds_s7pnr_s<S>.v from flow/pnr.sh, flat, no hierarchy)
`ifdef NETLIST
  `ifdef UT       // -> pin/bus rows only; ok/bad compared with the RTL run under the same define
    initial begin $display("BAD NETLIST + UT unsupported"); $finish; end
  `endif
`endif
`ifdef UT
  // page 1 present (debug and unit image); the screenshot rows are in every image
  `define DEBUG_ROWS
  `define TB_END 12000000  // forced arm + 8 waits of 600 us for the TDC windows (2^15 x 8 ns)
`elsif TEST
  `define DEBUG_ROWS
  // an undamaged run ends by itself at half of it; the rest is for the span and screenshot rows of
  // a
  `define TB_END 60000000
`else
  // damaged run, each up to 18.2 ms (one LCD frame = 375 x 264 pixel clocks at 6.49 MHz = 15.3 ms)
  `define TB_END 60000000
  `define SIGNAL_PATH      // task adc_rows, on the RTL and on the netlist
`endif
  integer ok = 0, bad = 0;
  wire lcd_pclk, adc_clk0, adc_clk1, dac_clk, lcd_18;
  // lcd_<n> pads (lcd_18 = the LCD-on flag, wire lcd_18; lcd_pad[18] unused)
  wire [19:0] lcd_pad;
  wire [13:0] dac_pad;                               // dac_d<n> pads
  wire out0, out2, out16, out18, out19, out20, out26, out28, out29, out30, out31, out32, out33, out34, out35, out36, out37,
       out38, out39, out40, out41, out42, out43, out44, out45, out46, out47;   // board pads
  // The two analog-to-digital converters: one 8-bit code per channel, wired to the pads as on the
  // board (table 'ADC input stage' of the board notes): bits 0..7 of CH1 = adc_d8 .. adc_d15, bits
  // 0..7 of CH2 = adc_d7 d6 d5 d4 d3 d2 d0 d1.
  reg [7:0] adc_ch1 = 0, adc_ch2 = 0;
  wire [15:0] adc_d;
  // damage run: a dead pad, the codes of the pin history stay as they were
  reg adc_bit_stuck = 0;
  assign adc_d[15:8] = adc_ch1 & (adc_bit_stuck ? 8'hF7 : 8'hFF);
  assign {adc_d[1], adc_d[0], adc_d[2], adc_d[3], adc_d[4], adc_d[5], adc_d[6], adc_d[7]} = adc_ch2;
  // lcd_18: last rising edge, number of rising edges
  realtime t_on = 0; integer n_on = 0;
  // the reset generator releases all domains (tb_reset.vh)
  realtime t_release = 438000;
`ifndef NETLIST
  always @(posedge dut.u_clocks.running) t_release = $realtime;
`endif
  always @(posedge lcd_18) begin t_on = $realtime; n_on = n_on + 1; end
  `define B13 bus[14]
  `define B14 bus[13]
  hds307s_fpga dut (
    .clk_in(clk_in), .cfg_cclk(1'b0), .cfg_csi_b(1'b1), .cfg_cso_b(1'b1), .cfg_din(1'b0),
    .adc_d0(adc_d[0]), .adc_d1(adc_d[1]), .adc_d2(adc_d[2]), .adc_d3(adc_d[3]), .adc_d4(adc_d[4]), .adc_d5(adc_d[5]),
    .adc_d6(adc_d[6]), .adc_d7(adc_d[7]), .adc_d8(adc_d[8]), .adc_d9(adc_d[9]), .adc_d10(adc_d[10]),
    .adc_d11(adc_d[11]), .adc_d12(adc_d[12]), .adc_d13(adc_d[13]), .adc_d14(adc_d[14]), .adc_d15(adc_d[15]),
    .exmc_a16(addr[0]), .exmc_a17(addr[1]), .exmc_a18(addr[2]), .exmc_a19(addr[3]), .exmc_a20(addr[4]), .exmc_a21(addr[5]),
    .exmc_a22(addr[6]), .exmc_a23(addr[7]), .exmc_ne0(ncs), .exmc_nwe(nwe), .exmc_noe(noe),
    .exmc_d0(bus[0]), .exmc_d1(bus[1]), .exmc_d2(bus[2]), .exmc_d3(bus[3]), .exmc_d4(bus[4]), .exmc_d5(bus[5]), .exmc_d6(bus[6]),
    .exmc_d7(bus[7]), .exmc_d8(bus[8]), .exmc_d9(bus[9]), .exmc_d10(bus[10]), .exmc_d11(bus[11]), .exmc_d12(bus[12]),
    .exmc_d13(`B13), .exmc_d14(`B14), .exmc_d15(bus[15]),
    .lcd_pclk(lcd_pclk), .adc_clk0(adc_clk0), .adc_clk1(adc_clk1), .dac_clk(dac_clk), .lcd_18(lcd_18),
    .lcd_0(lcd_pad[0]), .lcd_1(lcd_pad[1]), .lcd_2(lcd_pad[2]), .lcd_3(lcd_pad[3]), .lcd_4(lcd_pad[4]), .lcd_5(lcd_pad[5]), .lcd_6(lcd_pad[6]), .lcd_7(lcd_pad[7]), .lcd_8(lcd_pad[8]), .lcd_9(lcd_pad[9]), .lcd_10(lcd_pad[10]), .lcd_11(lcd_pad[11]), .lcd_12(lcd_pad[12]), .lcd_13(lcd_pad[13]), .lcd_14(lcd_pad[14]), .lcd_15(lcd_pad[15]), .lcd_16(lcd_pad[16]), .lcd_17(lcd_pad[17]), .lcd_19(lcd_pad[19]),
    .dac_d0(dac_pad[0]), .dac_d1(dac_pad[1]), .dac_d2(dac_pad[2]), .dac_d3(dac_pad[3]), .dac_d4(dac_pad[4]), .dac_d5(dac_pad[5]), .dac_d6(dac_pad[6]), .dac_d7(dac_pad[7]), .dac_d8(dac_pad[8]), .dac_d9(dac_pad[9]), .dac_d10(dac_pad[10]), .dac_d11(dac_pad[11]), .dac_d12(dac_pad[12]), .dac_d13(dac_pad[13]),
    .out0(out0), .out2(out2), .out16(out16), .out18(out18), .out19(out19), .out20(out20), .out26(out26), .out28(out28), .out29(out29), .out30(out30), .out31(out31), .out32(out32), .out33(out33), .out34(out34), .out35(out35), .out36(out36), .out37(out37), .out38(out38), .out39(out39), .out40(out40), .out41(out41), .out42(out42), .out43(out43), .out44(out44), .out45(out45), .out46(out46), .out47(out47));
  // Internal signals of the chip. Every other expectation is at a pin or on the bus; these have no
  // pin:
  //   PLL_*    the phase step interface of the capture / DAC PLL. The capture clock leaves the chip
  //            nowhere, so its position is the count of the steps the PLL takes; the PLL also needs
  //            a stable output select for 4 clocks after a step, a rule at its inputs.
  //   MBOOT    the multiboot block: its inputs start a configuration, which the simulation does
  //            not model.
  //   UT_BANK  unit-test image only. Read here: whether the bank or the core drives a read (both
  //            can hold 0). Written here: counters (to save 2^24 clocks and whole windows) and
  //            faults on nets that no pin reaches.
`ifndef NETLIST
  `define PLL_STEP dut.u_clocks.pll0_psstep
  `define PLL_DOWN dut.u_clocks.pll0_psdown
  `define PLL_OUTPUT dut.u_clocks.pll0_psclksel
  `define PLL_STEP_CLK dut.u_clocks.clk_125_pll0ref
  `define MBOOT dut.u_pads.u_mboot.mboot
  `define UT_BANK dut.u_testbank
`endif
  // Writes faster than the firmware's own: the fastest timing that was measured on the unit
  // (docs/developer/41-facade.md): extended mode A, address setup 5 HCLK (41.7 ns), data phase 6 HCLK, idle 1
  // HCLK. NWE is low for the data phase - 1 = 5 HCLK (41.7 ns), NE0 one HCLK longer (GD32F30x user
  // manual Rev 2.9, figure 21-9). The firmware's normal data phase is 10 HCLK.
  task wr(input [7:0] a, input [15:0] d); begin
    addr = a; ncs = 0; wdata = d; drv = 1; #41.667 nwe = 0; #41.667 nwe = 1; #8.333 ncs = 1; drv = 0; #8.333;
  end endtask
// R_<NAME> = interface v3 addresses + IMAGE_ID (chip/mk_map_vh.py from regmap_v3)
`include "chip_map.vh"
  // Reads of the firmware (mcu/fw/src/fpga_bus.rs SNTCFG0_READ), extended mode A: address setup 3
  // HCLK (25 ns) with NOE high, data phase 12 HCLK (100 ns) with NOE low, data taken at its end;
  // bus latency 2 HCLK (16.7 ns) before the next access. The MCU holds NOE low 2 HCLK longer
  // (figure 21-8); the bench ends the strobe with the data phase.
  task rd(input [7:0] a, output [15:0] q); begin
    addr = a; ncs = 0; #25.0 noe = 0; #100.0 q = bus; noe = 1; ncs = 1; #16.667;
  end endtask
`ifdef UT
  // rd; h = the unit-test bank drives this read
  task rd_ut(input [7:0] a, output [15:0] q, output h); begin
    addr = a; ncs = 0; #25.0 noe = 0; #100.0 q = bus; h = `UT_BANK.rd; noe = 1; ncs = 1; #16.667;
  end endtask
`endif
`ifndef NETLIST
  // Reload trigger 0xBE: number of falls of rebootn and the address at the multiboot cell at the
  // last one
  integer reload_n = 0, reload_k = 0; reg [7:0] reload_at = 8'hxx;
  always @(negedge `MBOOT.rebootn) begin #0.1; reload_n = reload_n + 1; reload_at = `MBOOT.addr; end
  // a write of d with 4 ns of `other` on the data bus, starting t ns after NWE falls (NWE is low
  // for 41.667 ns)
  task wr_spike(input [7:0] a, input [15:0] d, input [15:0] other, input real t); begin
    addr = a; ncs = 0; wdata = d; drv = 1; #41.667 nwe = 0; #t wdata = other; #4 wdata = d; #(37.667 - t) nwe = 1;
    #8.333 ncs = 1; drv = 0; #8.333;
  end endtask
  // a write of d to address a with NE0 at level `ne0` (0 = selected); `twice`: NWE rises a second
  // time 4 ns after the first rise (a runt low pulse of 4 ns between them), the address, NE0 and
  // data stay as in a normal write
  task wr_edge(input [7:0] a, input [15:0] d, input ne0, input twice); begin
    addr = a; ncs = ne0; wdata = d; drv = 1; #41.667 nwe = 0; #41.667 nwe = 1;
    if (twice) begin #4 nwe = 0; #4 nwe = 1; end
    #8.333 ncs = 1; drv = 0; #8.333;
  end endtask
  // one reload by `key` (address `at`) with the other slot's key on the bus for 4 ns, once in the
  // key write and once in the release write
  task reload_spike(input [15:0] key, input [7:0] at, input [15:0] other, input real t); begin
    // selects the slot (the caller comes from the other one)
    wr(`R_IMAGE_ID, key);
    reload_k = reload_n;
    wr_spike(`R_IMAGE_ID, key, other, t); #100;
    chk(reload_n == reload_k + 1 && reload_at === at && `MBOOT.rebootn === 1'b0, "reload: other key for 4 ns in the key write");
    wr_spike(`R_IMAGE_ID, 16'h0000, other, t); #100;
    chk(reload_n == reload_k + 1 && `MBOOT.addr === at && `MBOOT.rebootn === 1'b1, "reload: other key for 4 ns in the release write");
  end endtask
`endif
  task chk(input c, input [8*80-1:0] what); begin
    if (c) ok = ok + 1; else begin bad = bad + 1; $display("BAD %0s", what); end
  end endtask
  // a check of a signal inside the chip, by its name in the emitted design: none on a netlist
`ifdef NETLIST
  `define chk_rtl(COND, WHAT)
`else
  `define chk_rtl(COND, WHAT) chk(COND, WHAT)
`endif
  integer n_pclk = 0, n_adc = 0, n_adc1 = 0, n_dac = 0, n_step = 0, n_p0, n_a0, n_b0;
  // sleep row: edge counts at the start of a window
  integer n_adc_s = 0, n_dac_s = 0;
  realtime t_slp = 0, slp_off0 = 0, slp_off1 = 0;
  always @(posedge lcd_pclk) n_pclk = n_pclk + 1;
  always @(posedge adc_clk0) n_adc = n_adc + 1;
  // input register of the DAC: the code it took last, its clock edges, and how often it took the
  // mid code. An edge counts if the pad is still high 0.1 ns later: the ODDR model of the
  // simulation gives a pulse of no length at the first falling edge of the core clock after its
  // data has gone to 0 (its output shows the old value until its register has loaded), so each stop
  // of dac_clk would count one edge more than the chip makes
  reg [13:0] dac_taken = 14'h0; integer n_dac_mid = 0;
  always @(posedge dac_clk) begin
    #0.1;
    if (dac_clk === 1'b1) begin
      n_dac = n_dac + 1; dac_taken = dac_pad; if (dac_pad === dac_pads_of(14'h2000)) n_dac_mid = n_dac_mid + 1;
    end
  end
  always @(posedge adc_clk1) n_adc1 = n_adc1 + 1;
`ifndef NETLIST
  always @(posedge `PLL_STEP) n_step = n_step + 1;
`endif
  // signed net position (psdown sampled at psstep, as the PLL takes it) = the cap_phase target, not
  // only a count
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
  reg [15:0] c0 [1:7];
  function [15:0] ungray(input [15:0] g); integer i; begin
    ungray[15] = g[15]; for (i = 14; i >= 0; i = i - 1) ungray[i] = ungray[i + 1] ^ g[i];
  end endfunction
  integer k, dt, ca, cc;
  // move the capture phase and wait until the stepper rests: no step for 1.6 us = three times the
  // step distance. More than 200 us (a move has at most 510 steps, the longest one here 259 = 133
  // us) is a BAD row. A netlist has no step count: a fixed wait for the longest move
  integer n_last, n_wait;
  task phase_move(input [15:0] value); begin
    wr(`R_CAP_PHASE, value); wr(`R_CMD_CAP_PHASE, 16'h0001); phase_rest;
  end endtask
  task phase_rest; begin
`ifdef NETLIST
    #135000;
`else
    n_last = n_step - 1;
    for (n_wait = 0; n_wait < 125 && n_last != n_step; n_wait = n_wait + 1) begin n_last = n_step; #1600; end
    if (n_last != n_step) chk(1'b0, "capture phase stepper still moving after 200 us");
`endif
  end endtask
  // phase of dac_clk vs adc_clk0 around capture phase steps and sleep, steps per PLL output,
  // psclksel hold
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
`ifndef NETLIST
  integer ps_sel_moved = 0;
  integer c1z = 0;
  reg [2:0] sel_at_step;
  // signed step position of output 1, the capture clock, which is also the dac_clk pin
  integer pos1 = 0;
  always @(posedge `PLL_STEP) begin
    #0.1; sel_at_step = `PLL_OUTPUT;
    if (sel_at_step == 3'd1) pos1 = pos1 + (`PLL_DOWN ? -1 : 1);
    repeat (4) begin @(posedge `PLL_STEP_CLK); #0.1; if (`PLL_OUTPUT !== sel_at_step) ps_sel_moved = ps_sel_moved + 1; end
  end
`endif
`ifdef UT
  // negative row: A1 chain output = not launch while set
  reg inv_a1 = 0;
  always @(`UT_BANK.ut_tdc_launch)
    if (inv_a1) force `UT_BANK.ut_tdc_lut7 = ~`UT_BANK.ut_tdc_launch;
  // A2 .. A5 negatives: the capture of the arm takes not launch while set
  reg [3:0] inv_arm = 0;
  // A6 negatives: capture 37 / 38 takes not launch while set
  reg inv_ocv37 = 0, inv_ocv38 = 0;
  // after the edge: a force at the edge races the flip-flop that
  always @(posedge `UT_BANK.ut_core_clk) begin
    #1;                                              // samples it and reads half the samples
    if (inv_arm[0]) force `UT_BANK.ut_tdc_cap_carry = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_arm[1]) force `UT_BANK.ut_tdc_cap_fan = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_arm[2]) force `UT_BANK.ut_tdc_cap_bram = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_arm[3]) force `UT_BANK.ut_tdc_cap_dsp = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_ocv37) force `UT_BANK.ut_ocv_cap_37 = ~`UT_BANK.ut_tdc_cap_ref;
    if (inv_ocv38) force `UT_BANK.ut_ocv_cap_38 = ~`UT_BANK.ut_tdc_cap_ref;
  end
`endif
`ifdef SIGNAL_PATH
  // ---- Signal path: ADC pins -> capture -> front end -> recorder -> read-out -> bus (product
  // image, task adc_rows).
  // Both converters give a new pseudo-random code at every rising edge of adc_clk0. With both
  // channels on, the chip captures the pads half a period (4 ns, plus the capture phase setting)
  // later, so the data never changes at the capture edge. adc_log holds what was at the pins: {CH2
  // code, CH1 code} of clock n. A record of consecutive samples read over the bus must be the same
  // codes in the same order: one FIFO word {CH2, CH1} per clock (docs/developer/47-record-contract.md).
  // clocks of pin history (both records end before), words per channel
  localparam ADC_LOG = 40960, ADC_WORDS = 64;
  reg adc_run = 0;
  reg [15:0] adc_next;
  reg [15:0] adc_log [0:ADC_LOG - 1];
  reg [7:0] adc_read [0:2 * ADC_WORDS - 1];          // samples from the bus: CH1, then CH2
  integer adc_n = 0, adc_seed = 1;
  // >= 0: CH1 is 0xC0 until this clock, 0x40 at it, random after; CH2 0
  integer adc_step_at = -1;
  always @(posedge adc_clk0) if (adc_run) begin
    adc_next = $random(adc_seed);
    if (adc_next[7:0] == adc_ch1) adc_next[7:0] = ~adc_ch1;         // a new code in every clock
    if (adc_next[15:8] == adc_ch2) adc_next[15:8] = ~adc_ch2;
    if (adc_step_at >= 0) begin
      if (adc_n < adc_step_at) adc_next[7:0] = 8'hC0; else if (adc_n == adc_step_at) adc_next[7:0] = 8'h40;
      adc_next[15:8] = 8'h00;
    end
    {adc_ch2, adc_ch1} = adc_next;
    if (adc_n < ADC_LOG) adc_log[adc_n] = adc_next;
    adc_n = adc_n + 1;
  end

  // the byte a sample must read as: the code at the pins (ch 0 = CH1, 1 = CH2)
  function [7:0] adc_word(input ch, input integer n); adc_word = ch ? adc_log[n][15:8] : adc_log[n][7:0]; endfunction
  // number of code bits that differ between the first `words` words read of channel ch and the pin
  // history from clock n on
  function integer adc_differ(input ch, input integer n, input integer words); integer w, b; reg [7:0] x; begin
    adc_differ = 0;
    for (w = 0; w < words; w = w + 1) begin
      x = adc_read[ch * ADC_WORDS + w] ^ adc_word(ch, n + w);
      for (b = 0; b < 8; b = b + 1) if (x[b] !== 1'b0) adc_differ = adc_differ + 1;
    end
  end endfunction
  // Clock of the pin history where the words read of channel ch begin = the first with less than a
  // quarter of the bits different; -1 = none. Unrelated codes differ in half of the bits; a wrong
  // or dead bit keeps 7 of 8 bits right, so the rows after this one can tell a wrong bit from a
  // wrong channel.
  function integer adc_first(input ch, input integer words); integer n; begin
    adc_first = -1; n = 0;
    while (adc_first < 0 && n + words <= ADC_LOG && n + words <= adc_n) begin
      if (adc_differ(ch, n, words) < words * 8 / 4) adc_first = n;
      n = n + 1;
    end
  end endfunction

  // Clock of the pin history where the words read of channel ch begin, all bits equal; -1 = none
  function integer adc_exact(input ch, input integer words); integer n; begin
    adc_exact = -1; n = 0;
    while (adc_exact < 0 && n + words <= ADC_LOG && n + words <= adc_n) begin
      if (adc_differ(ch, n, words) == 0) adc_exact = n;
      n = n + 1;
    end
  end endfunction

  // the rows of one channel; first = where its words begin in the pin history
  task adc_judge(input ch, output integer first); integer w, wrong; reg [7:0] was1, was0, differ, r; begin
    first = adc_first(ch, ADC_WORDS); wrong = 0; was1 = 0; was0 = 0; differ = 0;
    for (w = 0; w < ADC_WORDS; w = w + 1) begin
      r = adc_read[ch * ADC_WORDS + w]; was1 = was1 | r; was0 = was0 | ~r;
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

  // a new record with the settings as they are: the run / hold event, then the restart, which also
  // applies the waiting rows
  task record_start; begin wr(`R_CMD_RUN_HOLD, 16'h0001); wr(`R_CMD_ARM, 16'h0001); end endtask
  // wait for the end of the record, at most `us` microseconds: status [0] stopped, [1] a record is
  // there
  task record_wait(input integer us); begin
    q = 0; k = 0; while (q[0] !== 1'b1 && k < us) begin #1000; rd(`R_STATUS, q); k = k + 1; end
  end endtask
  // take the record, wait until the window is in the FIFO (status [4])
  task record_take; begin
    wr(`R_CMD_TAKE, 16'h0001); q = 0; k = 0;
    while (q[4] !== 1'b1 && k < 40) begin #1000; rd(`R_STATUS, q); k = k + 1; end
  end endtask
  // the next `words` words of the FIFO: {CH2, CH1}
  task fifo_read(input integer words); integer w; begin
    for (w = 0; w < words; w = w + 1) begin rd(`R_RECORD_FIFO, q); {adc_read[ADC_WORDS + w], adc_read[w]} = q; end
  end endtask

  // Records of both channels at every sample (DUAL, 2 bytes per element). Ring size n = 4: the
  // smallest ring, 2048 elements. `pre` elements at least before the trigger element and exactly
  // `post` after it. The window is placed from the trigger sample on.
  localparam RING_LOG2 = 4, RING = 2048, PRE = 487, POST = 536;
  integer adc_first1, adc_first2;
  task adc_rows; begin
    // front end neutral: offset 0, limits -128 .. 127, gain 1024 / 1024, DC coupling (code 1)
    wr(`R_ADC_OFS_A, 16'h0000); wr(`R_OVER_THR_A, 16'h007F); wr(`R_UNDER_THR_A, 16'hFF80); wr(`R_CLAMP_VALS_A, 16'h7F80);
    wr(`R_ADC_OFS_B, 16'h0000); wr(`R_OVER_THR_B, 16'h007F); wr(`R_UNDER_THR_B, 16'hFF80); wr(`R_CLAMP_VALS_B, 16'h7F80);
    wr(`R_GAIN_A, 16'd1024); wr(`R_GND_POS_A, 16'h0000); wr(`R_FE_CH1, 16'h0001);
    wr(`R_GAIN_B, 16'd1024); wr(`R_GND_POS_B, 16'h0000); wr(`R_FE_CH2, 16'h0001);
    // both channels, every sample (interval 1 clock, no averaging)
    wr(`R_CH_ENABLE, 16'h0003);
    wr(`R_SAMPLE_RELOAD_LO, 16'h0000); wr(`R_SAMPLE_RELOAD_HI, 16'h0000);
    wr(`R_INTERLEAVE, 16'h0000); wr(`R_PEAK, 16'h0000);
    wr(`R_SEQUENCE, 16'h0000); wr(`R_RING_LOG2, RING_LOG2); wr(`R_PRE, PRE); wr(`R_POST, POST);
    // edge trigger on CH1 at +-16 codes, single sweep: one record, then stop
    wr(`R_TRIG_HI_CH1, 16'h0010); wr(`R_TRIG_LO_CH1, 16'hFFF0);
    wr(`R_TRIG_LEVEL_MODE, 16'h0000); wr(`R_TRIG_SOURCE, 16'h0000); wr(`R_TRIG_SLOPE, 16'h0000); wr(`R_TRIG_SWEEP, 16'h0002);
    wr(`R_TRIG_TYPE, 16'h0000);
    // window: ADC_WORDS samples that end 24 samples before the trigger sample, no reduction
    wr(`R_ZIP_M1, 16'h0000); wr(`R_WIN_OFFSET, -87); wr(`R_WIN_WORDS, ADC_WORDS);
    adc_run = 1;
    wr(`R_ROLL, 16'h0000); wr(`R_STOP_REQ, 16'h0000); wr(`R_RUN, 16'h0001); record_start;
    // the record ends by itself at an edge of the random codes: status [0] stopped (no force: a
    // dead trigger stays armed)
    record_wait(40);
    chk(q[1:0] === 2'b11, "signal path: no finished record (status [0] stopped, [1] record there)");
    wr(`R_EVENTS, 16'hFFFF); rd(`R_EVENTS, q);
    chk(q[1] === 1'b0, "signal path: events [1] record_ready before a take");
    record_take;
    chk(q[4] === 1'b1, "signal path: the taken record is not ready (status [4])");
    rd(`R_EVENTS, q); chk(q[1] === 1'b1, "signal path: events [1] record_ready not set by the taken record");
    fifo_read(ADC_WORDS);
    rd(`R_EVENTS, q); chk(q[3] === 1'b0, "signal path: FIFO underrun in the window");
    wr(`R_CMD_RELEASE, 16'h0001);
    adc_run = 0;
    adc_judge(1'b0, adc_first1);
    adc_judge(1'b1, adc_first2);
    chk(adc_first1 >= 0 && adc_first1 == adc_first2, "signal path: CH1 and CH2 do not have the same latency");
  end endtask

  // ---- Trigger rows: quiet input, no force except in the last row. CH1 sits at 0xC0 (-64, below
  // the -16 level, so the
  // hysteresis state is defined) until clock adc_step_at, then one step to 0x40 (above the +16
  // level) and random codes. Row 1: the edge stops the record by itself. The trigger sample is the
  // step, whatever the latency of the trigger path: a window from 32 samples before it on holds the
  // step as word 32, with word 31 = 0xC0. The clock of the first word follows from the pin history.
  // The record ends POST elements after the step: by the rows of the taken record, and by its
  // samples: a window around the newest element is the pins up to clock STEP_CLOCK + POST, and
  // behind it, once round the full ring, the oldest elements, RING - 1 clocks before that. Row 2:
  // constant input never triggers; one force ends the record.
  localparam STEP_CLOCK = 3000, TRIG_WIN = 32, NEWEST = STEP_CLOCK + POST;
  integer trig_first, trig_wrong, trig_len, trig_after;
  task trig_rows; begin
    wr(`R_WIN_OFFSET, -TRIG_WIN);
    adc_n = 0; adc_step_at = STEP_CLOCK; adc_run = 1;
    // the step comes after 24 us, the record ends 4.3 us later
    record_start; record_wait(80);
    adc_run = 0;
    chk(q[1:0] === 2'b11, "trigger: a CH1 step did not stop the record without a force");
    record_take; fifo_read(ADC_WORDS);
    trig_first = adc_exact(1'b0, ADC_WORDS);
    rd(`R_TAKE_LEN, q); trig_len = q;
    rd(`R_TAKE_START, q); trig_after = q + trig_len - 1;
    rd(`R_TAKE_REF, q); trig_after = (trig_after - q[14:0]) & (RING - 1);
    $display("INFO trigger: the CH1 step is clock %0d, the trigger sample clock %0d; record of %0d elements, %0d after the trigger element, triggered %b",
             STEP_CLOCK, trig_first + TRIG_WIN, trig_len, trig_after, q[15]);
    chk(trig_first >= 0 && trig_first + TRIG_WIN == STEP_CLOCK, "trigger: the trigger sample is not the CH1 step");
    chk(adc_read[31] === 8'hC0 && adc_read[32] === 8'h40, "trigger: words 31 / 32 are not the quiet level 0xC0 and the step 0x40");
    chk(q[15] === 1'b1 && trig_len == RING && trig_after == POST,
        "trigger: take_len / start / ref are not a full ring, POST after the trigger");
    wr(`R_WIN_OFFSET, POST - 31); wr(`R_CMD_REWINDOW, 16'h0001);
    q = 0; k = 0; while (q[4] !== 1'b1 && k < 40) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    fifo_read(ADC_WORDS); trig_wrong = 0;
    for (k = 0; k < ADC_WORDS; k = k + 1)
      if (adc_read[k] !== adc_word(1'b0, NEWEST - 31 + k - (k > 31 ? RING : 0))) trig_wrong = trig_wrong + 1;
    chk(trig_wrong == 0, "trigger: the record does not end POST elements after the CH1 step");
    wr(`R_CMD_RELEASE, 16'h0001);
    adc_n = 0; adc_step_at = 1 << 30; adc_run = 1;   // quiet input: no edge, no trigger
    record_start;
    #40000; rd(`R_STATUS, q);
    chk(q[0] === 1'b0, "trigger: the record stopped on a quiet input without a trigger event");
    wr(`R_CMD_FORCE, 16'h0001); record_wait(80);
    adc_run = 0; adc_step_at = -1;
    chk(q[1:0] === 2'b11, "trigger: one force did not end the record on a quiet input");
  end endtask

  // ---- A record of 32768 elements over the whole sample store, right after adc_rows (its
  // settings stay). An element is
  // one sample of both channels = 2 bytes: element bit 0 and the channel select the column, bits
  // 12:1 are the address of the block RAM, bits 14:13 its row (store.py: 4 x 4 block RAMs of 32
  // Kbit). Read back: windows of 16 elements at k * 8192 and k * 8192 + 2^b, k = 0 .. 3, b = 4 ..
  // 12, and the last 16 elements. Where the record begins in the store is not visible on the bus
  // and does not matter: + 2^b turns element bit b over, k * 8192 takes the same place in each row,
  // and 16 elements have both values of bits 3:0. So every one of the 16 RAMs is read with both
  // values of each of its address bits. Not read: the elements between the windows (656 of 32768
  // are read). The ring is full, so element 0, the oldest, is RING_DEEP - 1 - DEEP_POST samples
  // before the trigger sample.
  localparam DEEP_WORDS = 16, RING_DEEP = 32768, DEEP_POST = 16384, DEEP_PRE = RING_DEEP - 1 - DEEP_POST;
  integer deep_first1, deep_first2, deep_wrong1, deep_wrong2, deep_late, deep_n, deep_k, deep_b;
  realtime t_deep;
  // the 16 elements from `start` of the taken record on: words of both channels against the pin
  // history
  task deep_window(input integer start); integer w, wrong1, wrong2; begin
    wr(`R_WIN_OFFSET, start - DEEP_PRE); wr(`R_CMD_REWINDOW, 16'h0001);
    q = 0; w = 0;
    while (q[4] !== 1'b1 && w < 200) begin #200; rd(`R_STATUS, q); w = w + 1; end
    if (q[4] !== 1'b1) deep_late = deep_late + 1;
    fifo_read(DEEP_WORDS);
    if (deep_n == 0) begin deep_first1 = adc_first(1'b0, DEEP_WORDS); deep_first2 = adc_first(1'b1, DEEP_WORDS); end
    wrong1 = 0; wrong2 = 0;
    for (w = 0; w < DEEP_WORDS; w = w + 1) begin
      if (deep_first1 < 0 || adc_read[w] !== adc_word(1'b0, deep_first1 + start + w)) wrong1 = wrong1 + 1;
      if (deep_first2 < 0 || adc_read[ADC_WORDS + w] !== adc_word(1'b1, deep_first2 + start + w)) wrong2 = wrong2 + 1;
    end
    if (wrong1 + wrong2 != 0) $display("INFO 32K record, window at element %0d: CH1 %0d, CH2 %0d of %0d samples wrong",
                                       start, wrong1, wrong2, DEEP_WORDS);
    deep_wrong1 = deep_wrong1 + wrong1; deep_wrong2 = deep_wrong2 + wrong2; deep_n = deep_n + 1;
  end endtask
  task deep_rows; begin
    t_deep = $realtime; deep_wrong1 = 0; deep_wrong2 = 0; deep_late = 0; deep_n = 0;
    wr(`R_RING_LOG2, 16'h0000); wr(`R_PRE, DEEP_PRE); wr(`R_POST, DEEP_POST); wr(`R_WIN_WORDS, DEEP_WORDS);
    adc_n = 0; adc_run = 1;
    record_start; record_wait(400);                  // 32800 clocks = 262 us
    adc_run = 0;
    chk(q[1:0] === 2'b11, "32K record: no finished record (status [0] stopped, [1] record there)");
    record_take;
    if (q[4] !== 1'b1) deep_late = deep_late + 1;
    for (deep_k = 0; deep_k < 4; deep_k = deep_k + 1) begin
      deep_window(deep_k * 8192);
      for (deep_b = 4; deep_b <= 12; deep_b = deep_b + 1) deep_window(deep_k * 8192 + (1 << deep_b));
    end
    deep_window(RING_DEEP - DEEP_WORDS);
    wr(`R_CMD_RELEASE, 16'h0001);
    $display("INFO 32K record: first element = clock %0d (CH1), %0d (CH2) of the pin history, %0d windows, wrong samples CH1 %0d CH2 %0d, %0.1f us",
             deep_first1, deep_first2, deep_n, deep_wrong1, deep_wrong2, ($realtime - t_deep) / 1000.0);
    chk(deep_late == 0, "32K record: a window is not ready (status [4])");
    chk(deep_first1 >= 0 && deep_first1 == deep_first2, "32K record: the first window does not follow the pins of both channels");
    chk(deep_wrong1 == 0, "32K record: a CH1 sample is not the code at the pins");
    chk(deep_wrong2 == 0, "32K record: a CH2 sample is not the code at the pins");
  end endtask

  // ---- Packed SINGLE (one channel, interleave on, slow rate, no peak): the record holds group a
  // of the converter pair only, and so must the trigger (docs/developer/32-frontend.md,
  // docs/developer/47-record-contract.md). CH1 pins = group a, CH2 pins = group b. The groups are different
  // ramps: a chip that records and triggers on b would still show a ramp (the window is placed
  // relative to the trigger), only the shape tells a from b. Group a: one code per PK_RUN = 3
  // intervals (PK_STEP clocks). Group b: one code per PK_RUN_B = 2 intervals, so b reaches the
  // level first (a trigger that also judges b fires early). PK_RUN = 3 puts the code steps at every
  // position of a word, not only at its start, so a low / high byte swap or a sample in both bytes
  // changes a sample. The trigger sample is the interval where group a reaches the level 16. The
  // window has PK_WIN samples and begins PK_TRIG samples before it, so sample j reads 16 + floor((j
  // - PK_TRIG) / PK_RUN) (pk_a; group b: pk_b): sample PK_TRIG reads 16, the one before it 15. The
  // element = two intervals (docs/developer/47-record-contract.md): word w holds the samples 2w (low byte)
  // and 2w + 1.
  localparam PK_RUN = 3, PK_RUN_B = 2, PK_STEP = 4 * PK_RUN, PK_STEP_B = 4 * PK_RUN_B;
  localparam PK_WIN = 64, PK_TRIG = 32, PK_PRE = 64, PK_POST = 64;
  reg pk_run = 0;
  integer pk_n = 0, pk_first, pk_wrong, pk_on_b, pk_swap, pk_unknown;
  reg [7:0] pk_s [0:PK_WIN - 1];
  function [7:0] pk_a(input integer j);
    pk_a = 8'h10 + ((j - PK_TRIG + PK_RUN * PK_WIN) / PK_RUN - PK_WIN);
  endfunction
  function [7:0] pk_b(input integer j);
    pk_b = 8'h10 + ((j - PK_TRIG + PK_RUN_B * PK_WIN) / PK_RUN_B - PK_WIN);
  endfunction
  always @(posedge adc_clk0) if (pk_run) begin
    // -96 up: a reaches the level 336 intervals on, b 224; both stay below the low level -16 while
    // the record fills
    adc_ch1 = 8'hA0 + pk_n / PK_STEP;
    adc_ch2 = 8'hA0 + pk_n / PK_STEP_B;
    pk_n = pk_n + 1;
  end
  task packed_rows; integer j; begin
    wr(`R_CH_ENABLE, 16'h0001); wr(`R_INTERLEAVE, 16'h0001); wr(`R_PEAK, 16'h0000);
    // an interval of 4 clocks
    wr(`R_SAMPLE_RELOAD_LO, 16'h0003); wr(`R_SAMPLE_RELOAD_HI, 16'h0000);
    wr(`R_SEQUENCE, 16'h0000); wr(`R_RING_LOG2, RING_LOG2); wr(`R_PRE, PK_PRE); wr(`R_POST, PK_POST);
    wr(`R_TRIG_HI_CH1, 16'h0010); wr(`R_TRIG_LO_CH1, 16'hFFF0);
    wr(`R_TRIG_LEVEL_MODE, 16'h0000); wr(`R_TRIG_SOURCE, 16'h0000); wr(`R_TRIG_SLOPE, 16'h0000); wr(`R_TRIG_SWEEP, 16'h0002);
    wr(`R_TRIG_TYPE, 16'h0000);
    wr(`R_ZIP_M1, 16'h0000); wr(`R_WIN_OFFSET, -PK_TRIG); wr(`R_WIN_WORDS, PK_WIN / 2);
    pk_n = 0; pk_run = 1;
    wr(`R_ROLL, 16'h0000); wr(`R_STOP_REQ, 16'h0000); wr(`R_RUN, 16'h0001); record_start;
    record_wait(80);
    pk_run = 0;
    chk(q[1:0] === 2'b11, "packed SINGLE: no finished record without a force (status [0], [1])");
    record_take;
    chk(q[4] === 1'b1, "packed SINGLE: the taken record is not ready (status [4])");
    fifo_read(PK_WIN / 2);
    rd(`R_TAKE_REF, q); chk(q[15] === 1'b1, "packed SINGLE: the record is not triggered");
    wr(`R_CMD_RELEASE, 16'h0001);
    pk_first = -1; pk_wrong = 0; pk_on_b = 0; pk_swap = 0; pk_unknown = 0;
    for (j = 0; j < PK_WIN; j = j + 1) begin
      pk_s[j] = j[0] ? adc_read[ADC_WORDS + j / 2] : adc_read[j / 2];
      if (pk_first < 0 && pk_s[j] >= 8'h10 && pk_s[j] < 8'h80) pk_first = j;
      if ((^pk_s[j]) === 1'bx) pk_unknown = pk_unknown + 1;       // a bit that is x or z
      if (pk_s[j] !== pk_a(j)) pk_wrong = pk_wrong + 1;
      if (pk_s[j] === pk_b(j)) pk_on_b = pk_on_b + 1;
    end
    for (j = 0; j < PK_WIN; j = j + 2)                      // the right bytes the wrong way round
      if (pk_a(j) !== pk_a(j + 1) && pk_s[j] === pk_a(j + 1) && pk_s[j + 1] === pk_a(j))
        pk_swap = pk_swap + 1;
    $display("INFO packed SINGLE: sample %0d reads %0d, the one before it %0d, first at the level %0d, %0d off the ramp of a, %0d on the ramp of b, %0d swapped words, %0d with x or z",
             PK_TRIG, pk_s[PK_TRIG], pk_s[PK_TRIG - 1], pk_first, pk_wrong, pk_on_b, pk_swap, pk_unknown);
    chk(pk_unknown == 0, "packed SINGLE: a sample of the window reads x or z");
    chk(pk_on_b != PK_WIN, "packed SINGLE: the record holds group b, not group a");
    chk(pk_swap == 0, "packed SINGLE: the low and high byte of a word are swapped");
    chk(pk_wrong == 0, "packed SINGLE: the samples are not the ramp of group a");
    chk(pk_s[PK_TRIG] === 8'h10 && pk_s[PK_TRIG - 1] === 8'h0F,
        "packed SINGLE: the trigger sample is not where group a reaches the level");
    wr(`R_CH_ENABLE, 16'h0003); wr(`R_INTERLEAVE, 16'h0000);
    wr(`R_SAMPLE_RELOAD_LO, 16'h0000); wr(`R_SAMPLE_RELOAD_HI, 16'h0000);
  end endtask
`endif
`ifndef NETLIST
`include "tb_reset.vh"
`include "tb_phase.vh"
`endif

`ifndef UT
  // ---- LCD pads, sampled at the falling pixel clock edge. The pad order of RGB565 bit 0 .. 15 is
  // typed here: B0..B4 = lcd_3 lcd_4 lcd_8 lcd_7 lcd_14, G0..G5 = lcd_15 lcd_17 lcd_16 lcd_0 lcd_19
  // lcd_2, R0..R4 = lcd_1 lcd_6 lcd_10 lcd_5 lcd_9; hsync lcd_12, vsync lcd_11, data enable lcd_13
  // (docs/developer/43-top.md, pin table). The frame of the graticule is drawn in 0x4A69; its top edge is a
  // run of 302 pixels in a line. Every line is judged (hsync period and width, 320 pixels of data
  // enable from 49 clocks after the rising hsync edge on); on the RTL the pad colour must equal the core colour at every pixel of the picture.
  wire [15:0] lcd_rgb = {lcd_pad[9], lcd_pad[5], lcd_pad[10], lcd_pad[6], lcd_pad[1], lcd_pad[2], lcd_pad[19], lcd_pad[0],
                         lcd_pad[16], lcd_pad[17], lcd_pad[15], lcd_pad[14], lcd_pad[7], lcd_pad[8], lcd_pad[4], lcd_pad[3]};
  wire lcd_hs = lcd_pad[12], lcd_vs = lcd_pad[11], lcd_de = lcd_pad[13];
  integer lcd_pix = 0, lcd_run = 0, lcd_run_max = 0, lcd_hs_high = 0, lcd_hs_len = 0, lcd_hs_t = 0, lcd_hs_period = 0;
  integer lcd_hs_bad = 0, lcd_hs_lines = 0, lcd_core_bad = 0;
  integer lcd_de_run = 0, lcd_de_bad = 0, lcd_de_lines = 0, lcd_vs_cnt = 0, lcd_vs_len = 0;
  reg lcd_hs_q = 0, lcd_de_q = 0, lcd_vs_q = 0;
  // colour bits seen at 1 / at 0 on a pixel of the picture
  reg [15:0] lcd_seen1 = 16'h0000, lcd_seen0 = 16'h0000;
  always @(negedge lcd_pclk) begin
    lcd_pix = lcd_pix + 1;
    if (lcd_de === 1'b1 && lcd_rgb === 16'h4A69) begin
      lcd_run = lcd_run + 1; if (lcd_run > lcd_run_max) lcd_run_max = lcd_run;
    end else lcd_run = 0;
    if (lcd_de === 1'b1) begin
      lcd_seen1 = lcd_seen1 | lcd_rgb; lcd_seen0 = lcd_seen0 | ~lcd_rgb;
`ifndef NETLIST
      if (lcd_rgb !== dut.lcd__rgb) lcd_core_bad = lcd_core_bad + 1;
`endif
    end
    if (lcd_hs === 1'b1) lcd_hs_high = lcd_hs_high + 1;
    if (lcd_hs_q === 1'b0 && lcd_hs === 1'b1) begin               // hsync rises: one line
      lcd_hs_period = lcd_pix - lcd_hs_t; lcd_hs_t = lcd_pix; if (lcd_vs === 1'b1) lcd_vs_cnt = lcd_vs_cnt + 1;
      if (lcd_hs_lines > 0 && lcd_hs_period != 375) lcd_hs_bad = lcd_hs_bad + 1;
      // lines are judged from the first rise on
      lcd_hs_high = 1; lcd_hs_lines = lcd_hs_lines + 1;
    end
    if (lcd_hs_q === 1'b1 && lcd_hs === 1'b0 && lcd_hs_lines > 0) begin
      lcd_hs_len = lcd_hs_high; lcd_hs_high = 0; if (lcd_hs_len != 4) lcd_hs_bad = lcd_hs_bad + 1;
    end
    // vsync rises: count the lines it stays high
    if (lcd_vs_q === 1'b0 && lcd_vs === 1'b1) lcd_vs_cnt = 0;
    if (lcd_vs_q === 1'b1 && lcd_vs === 1'b0) lcd_vs_len = lcd_vs_cnt;
    if (lcd_de_q === 1'b0 && lcd_de === 1'b1 && lcd_pix - lcd_hs_t != 49) lcd_de_bad = lcd_de_bad + 1;
    if (lcd_de === 1'b1) lcd_de_run = lcd_de_run + 1;
    if (lcd_de_q === 1'b1 && lcd_de === 1'b0) begin
      if (lcd_de_run != 320) lcd_de_bad = lcd_de_bad + 1; else lcd_de_lines = lcd_de_lines + 1;
      lcd_de_run = 0;
    end
    lcd_hs_q = lcd_hs; lcd_de_q = lcd_de; lcd_vs_q = lcd_vs;
  end
  // Five overlay colours (codes 3 .. 7 = palette_0 .. 4) in 20 pixels of picture row 100, set early
  // so that the first frame shows them: colour bit k is 1 in colour j when bit j of k + 1 is set,
  // so every one of the 16 colour bits has its own non-zero pattern over the five colours and the
  // black around them, and any two swapped pads differ on screen.
  integer lc_j, lc_k;
  reg [15:0] lc_colour;
  task lcd_colours; begin
    for (lc_j = 0; lc_j < 5; lc_j = lc_j + 1) begin
      for (lc_k = 0; lc_k < 16; lc_k = lc_k + 1) lc_colour[lc_k] = ((lc_k + 1) >> lc_j) & 1;
      wr(`R_PALETTE_0 + lc_j, lc_colour);
    end
    wr(`R_OVERLAY_PTR, 16'd8000);                    // word 8000 = pixel 32000 = row 100, column 0
    for (lc_j = 0; lc_j < 5; lc_j = lc_j + 1) wr(`R_OVERLAY_DATA, {4{lc_j[3:0] + 4'd3}});
  end endtask
  // Judged when the picture of the first frame is complete: the last of its 240 lines ends about
  // 15 ms after the release, the first line of the second frame ends after 16 ms. A wait that ends
  // by the limit is a failed check; a complete picture counts no check here
  task picture_wait; begin
    while (lcd_de_lines < 240 && $realtime < t_release + 16000000) #10000;
    if (lcd_de_lines < 240) chk(1'b0, "LCD picture: 240 lines not complete 16 ms after the reset release");
  end endtask
  task lcd_rows; begin
    $display("INFO LCD pads: frame colour run %0d, hsync high %0d clocks every %0d (%0d off), %0d lines of 320 (%0d off), vsync high %0d lines, colour bits seen 1 %b 0 %b, off the core colour %0d",
             lcd_run_max, lcd_hs_len, lcd_hs_period, lcd_hs_bad, lcd_de_lines, lcd_de_bad, lcd_vs_len, lcd_seen1, lcd_seen0,
             lcd_core_bad);
    chk(lcd_run_max == 302, "LCD pads: no run of the frame colour 4A69 in the board pad order");
    chk(lcd_hs_lines > 0 && lcd_hs_bad == 0 && lcd_hs_len == 4 && lcd_hs_period == 375,
        "LCD hsync pad: not 4 pixel clocks high every 375");
    chk(lcd_de_bad == 0 && lcd_de_lines == 240, "LCD data enable pad: not 240 lines of 320 pixels, 49 clocks after hsync");
    chk(lcd_vs_len == 4, "LCD vsync pad: not high for 4 lines");
    chk(&lcd_seen1 && &lcd_seen0, "LCD pads: a colour bit pad is stuck, not seen at 0 and at 1");
`ifndef NETLIST
    chk(lcd_core_bad == 0, "LCD pads: the pad colour is not the core colour on every pixel");
`endif
  end endtask
`endif

  // ---- Pad rows. Every pad order below is typed here from the board wiring (docs/09 pin names),
  // not read from the design.
  // DAC: code bit k leaves on pad dac_d<n>, k = 0 .. 13 -> n = 0 1 7 13 6 10 5 12 4 9 3 8 2 11
  function [13:0] dac_pads_of(input [13:0] code); begin
    dac_pads_of = 14'h0;
    dac_pads_of[0] = code[0];  dac_pads_of[1] = code[1];  dac_pads_of[7] = code[2];  dac_pads_of[13] = code[3];
    dac_pads_of[6] = code[4];  dac_pads_of[10] = code[5]; dac_pads_of[5] = code[6];  dac_pads_of[12] = code[7];
    dac_pads_of[4] = code[8];  dac_pads_of[9] = code[9];  dac_pads_of[3] = code[10]; dac_pads_of[8] = code[11];
    dac_pads_of[2] = code[12]; dac_pads_of[11] = code[13];
  end endfunction
  // Four constant codes (gain 0: code = 8192 + offset, whatever the table holds): bit k is set in
  // code j when bit j of k + 1 is set, so every code bit has its own pattern over the four codes
  // and any two swapped pads differ in one.
  integer d_j, d_k, dac_bad;
  reg [13:0] d_code;
  task dac_rows; begin
    wr(`R_CMD_GEN_RESTART, 16'h0001);
    // the table must be complete before the DAC leaves mid code
    for (d_k = 0; d_k < 1024; d_k = d_k + 1) wr(`R_GEN_DATA, 16'h0000);
    wr(`R_GEN_GAIN, 16'h0000); wr(`R_GEN_ON, 16'h0001); dac_bad = 0;
    for (d_j = 0; d_j < 4; d_j = d_j + 1) begin
      d_code = 14'h0; for (d_k = 0; d_k < 14; d_k = d_k + 1) d_code[d_k] = ((d_k + 1) >> d_j) & 1;
      wr(`R_GEN_OFFSET, {2'b00, d_code ^ 14'h2000}); wr(`R_CMD_GEN_APPLY, 16'h0001); #3000;
      if (dac_pad !== dac_pads_of(d_code)) begin dac_bad = dac_bad + 1; $display("INFO DAC code %h: pads %b", d_code, dac_pad); end
    end
    chk(dac_bad == 0, "DAC pads: a code word is not on dac_d0 .. dac_d13 in the board pad order");
    // generator off, as the firmware does it for an upload: the row alone changes nothing; with the
    // apply command the DAC takes the mid code 6 times (gen.py DAC_CLK_HOLD - 1) before its clock
    // stops, and keeps it while the table is written
    d_k = n_dac_mid; wr(`R_GEN_ON, 16'h0000); #1000; d_j = n_dac; #200;
    chk(n_dac > d_j && dac_taken === dac_pads_of(d_code), "mid code is clocked into the DAC at switch-off: the row alone stops the clock");
    wr(`R_CMD_GEN_APPLY, 16'h0001); #1000; d_j = n_dac;
    $display("INFO DAC switch-off: %0d clock edges with the mid code", n_dac_mid - d_k);
    chk(dac_taken === dac_pads_of(14'h2000) && n_dac_mid - d_k == 6, "mid code is clocked into the DAC at switch-off");
    wr(`R_CMD_GEN_RESTART, 16'h0001); for (d_k = 0; d_k < 1024; d_k = d_k + 1) wr(`R_GEN_DATA, 16'h3FFF);
    chk(n_dac == d_j && dac_taken === dac_pads_of(14'h2000) && dac_pad === dac_pads_of(14'h2000),
        "mid code is held by the DAC during an upload");
    wr(`R_GEN_ON, 16'h0001); wr(`R_CMD_GEN_APPLY, 16'h0001); #3000;
    chk(dac_taken === dac_pads_of(d_code), "the generator plays again after the upload");
  end endtask

  // Board pads (BOARD_PINS of board_pins.py are not read): counters of the pads that switch
  integer n16 = 0, n18 = 0, n20 = 0, n35 = 0, c16, c18, c20, c35, b_bad;
  always @(out16) n16 = n16 + 1;
  always @(out18) n18 = n18 + 1;
  always @(out20) n20 = n20 + 1;
  always @(out35) n35 = n35 + 1;
  // fe row: coupling [1:0] (the pin is bit 0), atten [2], bw_limit [3], gain [6:4]. The 12 pads, in
  // this order (bit i of a 12-bit vector): CH1 coupling out45, attenuator out40, bandwidth limit
  // out43, gain bit 0..2 out42 out41 out44; CH2 coupling out31, attenuator out32, bandwidth limit
  // out33, gain bit 0..2 out37 out36 out34. Four patterns: pad i has the signature FE_SIG[i] = i +
  // 1 (4 bits, never 0, all different) and carries bit j of it in pattern j, so a pad that is
  // swapped with another one, stuck low or stuck high is wrong in at least one pattern.
  localparam [47:0] FE_SIG = {4'd12, 4'd11, 4'd10, 4'd9, 4'd8, 4'd7, 4'd6, 4'd5, 4'd4, 4'd3, 4'd2, 4'd1};
  integer fe_i;
  reg [11:0] fe_want, fe_got;
  task fe_pads(input integer j); begin
    for (fe_i = 0; fe_i < 12; fe_i = fe_i + 1) fe_want[fe_i] = FE_SIG[4 * fe_i + j];
    wr(`R_FE_CH1, {9'h0, fe_want[5:1], 1'b0, fe_want[0]});
    wr(`R_FE_CH2, {9'h0, fe_want[11:7], 1'b0, fe_want[6]}); #500;
    fe_got = {out34, out36, out37, out33, out32, out31, out44, out41, out42, out43, out40, out45};
    if (fe_got !== fe_want) begin
      b_bad = b_bad + 1; $display("INFO FE pattern %0d: pads %b, want %b", j, fe_got, fe_want);
    end
  end endtask
  // out38 = not CH2 on, out39 = not CH1 on. The clocks of the two converters: adc_clk0 rises with
  // adc_clk1 while both channels are on, and half a clock (4 ns) away from it with one channel,
  // where both converters sample the same input in turn
  integer clk_bad;
  realtime t_adc0 = 0, t_adc1 = 0;                   // last rising edges
  real clk_off;
  always @(posedge adc_clk0) t_adc0 = $realtime;
  always @(posedge adc_clk1) t_adc1 = $realtime;
  task ch_pads(input [1:0] en, input [1:0] want); begin
    wr(`R_CH_ENABLE, {14'h0, en}); #500; if ({out38, out39} !== want) b_bad = b_bad + 1;
    // 2 ns: between two edges
    adc_edge; #2 clk_off = wrap8(t_adc0 - t_adc1); if (clk_off < 0) clk_off = -clk_off;
    $display("INFO ch_enable %b: adc_clk0 is %0.3f ns away from adc_clk1", en, clk_off);
    if (en == 2'b11 ? clk_off > 0.5 : clk_off < 3.5) clk_bad = clk_bad + 1;
  end endtask
  // PWM pads {out20 backlight, out47 offset CH2, out28 band word, out29 band ref, out30 gen_off};
  // gen_off is 1 while gen_output is 0 (generator disconnected)
  integer pwm_k, pwm_i;
  reg [4:0] pwm_bad, pwm_want, pwm_got;
  task pwm_step(input integer k); begin
    wr(`R_BACKLIGHT, k == 1 ? 16'hFFFF : 16'h0000); wr(`R_OFFSET_CH2, k == 2 ? 16'hFFFF : 16'h0000);
    wr(`R_GEN_BAND_WORD, k == 3 ? 16'hFFFF : 16'h0000); wr(`R_GEN_BAND_REF, k == 4 ? 16'hFFFF : 16'h0000);
    wr(`R_GEN_OUTPUT, k == 5 ? 16'h0001 : 16'h0000); #130000;
    pwm_want = 5'b00001;
    if (k >= 1 && k <= 4) pwm_want[5 - k] = 1'b1; else if (k == 5) pwm_want[0] = 1'b0;
    pwm_got = {out20, out47, out28, out29, out30};
    for (pwm_i = 0; pwm_i < 5; pwm_i = pwm_i + 1) if (pwm_got[pwm_i] !== pwm_want[pwm_i]) pwm_bad[pwm_i] = 1'b1;
    if (pwm_got !== pwm_want) $display("INFO PWM step %0d: pads %b, want %b", k, pwm_got, pwm_want);
  end endtask
  task board_rows; reg bl_bad, ofs_bad, band_bad, off_bad, aux_bad, bz_bad, tg_bad; begin
    b_bad = 0; fe_pads(0); fe_pads(1); fe_pads(2); fe_pads(3); wr(`R_FE_CH1, 16'h0000); wr(`R_FE_CH2, 16'h0000);
    chk(b_bad == 0, "FE pads: a relay, attenuator, bandwidth or gain pad does not follow its row");
    b_bad = 0; clk_bad = 0; ch_pads(2'b01, 2'b10); ch_pads(2'b10, 2'b01); ch_pads(2'b11, 2'b00); ch_pads(2'b00, 2'b11);
    chk(b_bad == 0, "out38 / out39 do not follow ch_enable (out38 = not CH2, out39 = not CH1)");
    chk(clk_bad == 0, "adc_clk0 / adc_clk1: not in phase with both channels or not 4 ns apart with one");
    // PWM pads at their ends (the period of each is under 130 us), one register per step: step 1 ..
    // 4 sets backlight, CH2 offset, band word, band ref to FFFF with the others 0, step 5 sets
    // gen_output (out30 = not gen_output); step 0 has all registers 0. Only the pad of the set
    // register may differ from the step 0 level.
    pwm_bad = 5'b0; for (pwm_k = 0; pwm_k < 6; pwm_k = pwm_k + 1) pwm_step(pwm_k);
    wr(`R_GEN_OUTPUT, 16'h0000); wr(`R_GEN_BAND_REF, 16'hFFFF);
    bl_bad = pwm_bad[4]; ofs_bad = pwm_bad[3]; band_bad = |pwm_bad[2:1]; off_bad = pwm_bad[0];
    // running pads: backlight 500 of 1001, aux power, buzzer on for 700 us
    c16 = n16; c18 = n18; c20 = n20; c35 = n35;
    wr(`R_BACKLIGHT, 16'd500); wr(`R_DMM_AUX, 16'h0001); wr(`R_BUZZER, 16'h0001); #700000;
    bl_bad = bl_bad | (n20 - c20 < 10); aux_bad = (n18 - c18 < 10) | (out19 !== 1'b0);
    bz_bad = n16 - c16 < 2; tg_bad = n35 - c35 < 1;
    // all off: no pad moves for 260 us (half a tone period) and all rest low; aux pattern bit on
    // out19
    wr(`R_BACKLIGHT, 16'h0000); wr(`R_DMM_AUX, 16'h0002); wr(`R_BUZZER, 16'h0000); #5000;
    c16 = n16; c18 = n18; c20 = n20; #260000;
    bl_bad = bl_bad | (n20 != c20) | (out20 !== 1'b0);
    aux_bad = aux_bad | (n18 != c18) | (out18 !== 1'b0) | (out19 !== 1'b1);
    bz_bad = bz_bad | (n16 != c16) | (out16 !== 1'b0);
    wr(`R_DMM_AUX, 16'h0000);
    chk(!bl_bad, "out20 backlight PWM: not high at FFFF, low at 0 or not switching at 500");
    chk(!ofs_bad, "out47 offset PWM CH2: not high at FFFF or low at 0");
    chk(!band_bad, "out28 / out29 band PWMs: pad order or levels (word FFFF/ref 0, then swapped)");
    chk(!off_bad, "out30 gen_off: not low with gen_output 1 or high with 0");
    chk(!aux_bad, "out18 / out19 aux switch: gated clock on out18, pattern bit on out19");
    chk(!bz_bad, "out16 buzzer: no tone with buzzer 1 or a tone / high level with 0");
    chk(!tg_bad, "out35 does not toggle");
  end endtask
  // Serial receiver of the display controller (data sheet ST7272A, serial interface): select out26
  // low, 16 bits first to last at the rising edges of the clock out0, data on out2. Counted as a
  // fault: not 16 clocks in a frame; data or select less than 50 ns stable before or after a rising
  // edge; clock faster than 312.5 kHz (10 ns allowed); select high for less than 400 ns.
  integer dsp_n = 0, dsp_want_n = 0, dsp_bits = 0, dsp_fault = 0, dsp_edges = 0, dsp_wrong, dsp_i;
  reg [15:0] dsp_shift, dsp_got [0:63], dsp_want [0:63];
  realtime t_dsp_rise = 0, t_dsp_data = 0, t_dsp_low = 0, t_dsp_high = 0;
  always @(out0 or out2 or out26) dsp_edges = dsp_edges + 1;
  always @(out2) begin
    t_dsp_data = $realtime; if (out26 === 1'b0 && dsp_bits > 0 && $realtime - t_dsp_rise < 50) dsp_fault = dsp_fault + 1;
  end
  always @(posedge out0) if (out26 === 1'b0) begin
    if ($realtime - t_dsp_data < 50 || $realtime - t_dsp_low < 50) dsp_fault = dsp_fault + 1;
    if (dsp_bits > 0 && $realtime - t_dsp_rise < 3190) dsp_fault = dsp_fault + 1;
    t_dsp_rise = $realtime; dsp_shift = {dsp_shift[14:0], out2}; dsp_bits = dsp_bits + 1;
  end
  always @(negedge out26) begin
    t_dsp_low = $realtime; dsp_bits = 0; if ($realtime - t_dsp_high < 400) dsp_fault = dsp_fault + 1;
  end
  always @(posedge out26) begin
    t_dsp_high = $realtime; if (dsp_bits != 16 || $realtime - t_dsp_rise < 50) dsp_fault = dsp_fault + 1;
    if (dsp_n < 64) dsp_got[dsp_n] = dsp_shift;
    dsp_n = dsp_n + 1;
  end
  // one word, and the time of its frame
  task dsp_word(input [15:0] word); begin
    dsp_want[dsp_want_n] = word; dsp_want_n = dsp_want_n + 1; wr(`R_DISPLAY_WORD, word); #60000;
  end endtask
  task dsp_judge(input [8*80-1:0] what); begin
    dsp_wrong = (dsp_n != dsp_want_n) || (dsp_fault != 0);
    for (dsp_i = 0; dsp_i < dsp_want_n; dsp_i = dsp_i + 1) if (dsp_got[dsp_i] !== dsp_want[dsp_i]) dsp_wrong = dsp_wrong + 1;
    $display("INFO display bus: %0d frames of %0d, %0d timing faults, last word %h", dsp_n, dsp_want_n, dsp_fault, dsp_shift);
    chk(dsp_wrong == 0, what);
  end endtask
  localparam [16*21-1:0] DSP_SETUP = {
    16'h1009, 16'h1140, 16'h1240, 16'h137F, 16'h1441, 16'h1540, 16'h1640, 16'h172B, 16'h180C, 16'h19E0, 16'h1B0C,
    16'h1C38, 16'h1C38, 16'h4041, 16'h4100, 16'h4440, 16'h4500, 16'h4600, 16'h4700, 16'h4904, 16'h4A00};
  integer dsp_k;
`ifndef NETLIST
`ifndef UT
  `define DSP_ALL_WORDS
`endif
`endif
  task display_rows; begin
    dsp_n = 0; dsp_want_n = 0; dsp_fault = 0;
`ifdef DSP_ALL_WORDS                                 // product and test image, RTL
    for (dsp_k = 20; dsp_k >= 0; dsp_k = dsp_k - 1) dsp_word(DSP_SETUP[16*dsp_k +: 16]);
    for (dsp_k = 0; dsp_k < 10; dsp_k = dsp_k + 1) dsp_word(16'h2000 + 16'h0100 * dsp_k);
    for (dsp_k = 0; dsp_k < 10; dsp_k = dsp_k + 1) dsp_word(16'h3000 + 16'h0100 * dsp_k);
    dsp_word(16'h0100); dsp_word(16'h0200); dsp_word(16'h0300); dsp_word(16'h0478); dsp_word(16'h0564);
`endif
    dsp_word(16'h1160); dsp_word(16'h1520); dsp_word(16'h1630); dsp_word(16'h3A56);
    dsp_word(16'h5F00);   // the last address below the one-time memory (0x60 to 0x7F)
    dsp_judge("display bus: a word does not arrive as its frame");
    dsp_edges = 0;
    wr(`R_DISPLAY_WORD, 16'h6044); #60000; wr(`R_DISPLAY_WORD, 16'h6500); #60000; wr(`R_DISPLAY_WORD, 16'h7F00); #60000;
    wr(`R_DISPLAY_WORD, 16'h9040); #60000;
    chk(dsp_edges == 0 && {out0, out2, out26} === 3'b111, "display bus: a refused word moves a pin");
    // a second word 20 us after the first
    dsp_want[dsp_want_n] = 16'h1555; dsp_want_n = dsp_want_n + 1;
    wr(`R_DISPLAY_WORD, 16'h1555); #20000; wr(`R_DISPLAY_WORD, 16'h2AAA); #120000;
    dsp_judge("display bus: a write inside a frame changes it or is sent");
  end endtask
  // the bus pads are released when no read cycle is on: after one, and for a read strobe with NE0
  // high at the image ID and at a register answered by the core
  task bus_release_rows; begin
    chk(bus === 16'hzzzz, "bus pads still driven after a read cycle");
    addr = `R_IMAGE_ID; ncs = 1; noe = 0; #50; chk(bus === 16'hzzzz, "bus pads driven by a read strobe with NE0 high"); noe = 1; #20;
    addr = `R_STATUS; ncs = 1; noe = 0; #50; chk(bus === 16'hzzzz, "bus pads driven by a status read strobe with NE0 high"); noe = 1; #20;
  end endtask
  // Power-up: the pads during the reset, the clocks after it, the first clocks of the DAC
  task powerup_rows; begin
    #1; chk(out30 === 1'b1, "generator output connected before the PLL lock");   // out30 = gen_off
    #99999; chk(lcd_18 === 1'b0, "lcd_18 high during the reset");
    // PLL3 lock, 2048 clocks, PLL0 lock, 2048 clocks (clocks.py)
    #440000;
    // 10 us: 64.9 pixel clocks at 6.4935 MHz, 1250 at 125 MHz
    n_p0 = n_pclk; n_a0 = n_adc; n_b0 = n_adc1; #10000;
    chk(n_pclk - n_p0 >= 64 && n_pclk - n_p0 <= 66 && n_adc - n_a0 >= 1248 && n_adc - n_a0 <= 1252 &&
        n_adc1 - n_b0 >= 1248 && n_adc1 - n_b0 <= 1252, "clocks: lcd_pclk / adc_clk0 / adc_clk1 not at their frequency");
    // the DAC takes the mid code a few times after the release (at least 6, gen.py DAC_CLK_HOLD),
    // then its clock stands. A clock that also ran during the reset would give thousands of edges
    $display("INFO DAC after power-up: %0d clock edges, %0d with the mid code", n_dac, n_dac_mid);
    chk(n_dac >= 6 && n_dac < 20 && n_dac_mid == n_dac && dac_taken === dac_pads_of(14'h2000),
        "power-up: dac_clk does not clock the mid code in a few times and stop");
  end endtask
  // What the firmware reads before it trusts an image, and the bus pads between two accesses
  task identity_rows; begin
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 fpga_ready != 1"); $display("INFO 0x49 = %h", q);
    rd(`R_IMAGE_ID, q); chk(q === `IMAGE_ID, "0xBE image ID"); $display("INFO 0xBE = %h", q);
    bus_release_rows;
    // boot reads the fw checks before it trusts an image
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "0x04 map_rev = regmap_v3.MAP_REV");
`ifdef UT
    rd(`R_IMAGE_KIND, q); chk(q === `KIND_UNIT, "0x05 image_kind: not the unit image");
`elsif TEST
    rd(`R_IMAGE_KIND, q); chk(q === `KIND_DEBUG, "0x05 image_kind: not the debug image");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`else
    rd(`R_IMAGE_KIND, q); chk(q === `KIND_PRODUCT, "0x05 image_kind: not the product image");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`endif
  end endtask
  // Reload trigger: both keys. A netlist gets the same writes; its multiboot cell prints each
  // reload (mboot_log_check.sh)
  task reload_rows; begin
    // multiboot (multiboot.py MultibootTrigger, regmap_v3.RELOAD_SLOTS): the pad-order keys do not
    // reboot; key A -> rebootn low pulse + address 0x00; key B -> pulse + address 0x10, held across
    // the release (0) until the next key
    wr(`R_IMAGE_ID, 16'hB007); wr(`R_IMAGE_ID, 16'h0000); wr(`R_IMAGE_ID, 16'hB00B); wr(`R_IMAGE_ID, 16'h0000); #200;
    `chk_rtl(`MBOOT.reboots == 0, "0xB007 / 0xB00B (pad-order keys) rebooted");
    // slot A is selected at power-up: one write fires
    wr(`R_IMAGE_ID, `RELOAD_KEY); #200;
    `chk_rtl(`MBOOT.reboots == 1, "slot A key did not reboot");
    `chk_rtl(`MBOOT.addr === `RELOAD_ADDR_A, "slot A key: MBOOT address != slot A");
    wr(`R_IMAGE_ID, 16'h0000); #200;
    `chk_rtl(`MBOOT.rebootn === 1'b1 && `MBOOT.addr === `RELOAD_ADDR_A,
        "slot A release: rebootn not high / address moved");
    // the first selects slot B, the second fires
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, `RELOAD_KEY_B); #200;
    `chk_rtl(`MBOOT.reboots == 2 && `MBOOT.rebootn === 1'b0,
        "slot B key did not start a rebootn pulse");
    `chk_rtl(`MBOOT.addr === `RELOAD_ADDR_B, "slot B key: MBOOT address != slot B");
    wr(`R_IMAGE_ID, 16'h0000); #200;
    `chk_rtl(`MBOOT.rebootn === 1'b1 && `MBOOT.reboots == 2,
        "slot B release: rebootn not high");
    `chk_rtl(`MBOOT.addr === `RELOAD_ADDR_B, "slot B release: MBOOT address left slot B");
    // leave the trigger at slot A
    wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, 16'h0000); #200;
    `chk_rtl(`MBOOT.addr === `RELOAD_ADDR_A && `MBOOT.reboots == 3,
        "slot A key after B: address != slot A");
  end endtask
  // CH1 offset PWM pad at its ends; the generator clock starts
  task offset_rows; begin
    chk(out46 === 1'b0, "out46 offset PWM high at offset_ch1 = 0");
    wr(`R_OFFSET_CH1, 16'hFFFF); #1000;
    chk(out46 === 1'b1, "out46 offset PWM low at offset_ch1 = FFFF");
    wr(`R_GEN_ON, 16'h0001); wr(`R_CMD_GEN_APPLY, 16'h0001); #1000;
    chk(n_dac > 50, "dac_clk stopped with gen_on = 1");
  end endtask
  task sleep_rows; begin
    // sleep 0xB9 (settings row, gates in pads.py): 0b011 holds adc_clk0 and dac_clk
    // low (no edge in 1 us, pads 0), 0b111 the same (bit 2 core clock stop DEFERRED: the core still
    // answers); the 0xBE trigger holds through the 0xB9 writes; a write of 0 restores both pad
    // clocks at the dac_clk vs adc_clk0 phase of before the sleep (gated by ODDR data only, the PLL
    // outputs never stop)
    adc_edge; t_slp = $realtime; dac_edge; slp_off0 = $realtime - t_slp;
    wr(`R_SLEEP, 16'h0003); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc == n_adc_s && n_dac == n_dac_s && adc_clk0 === 1'b0 && dac_clk === 1'b0, "sleep 0b011: adc_clk0 / dac_clk not held low");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "sleep 0b011: core read (0x04) failed");
    wr(`R_SLEEP, 16'h0007); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc == n_adc_s && n_dac == n_dac_s && adc_clk0 === 1'b0 && dac_clk === 1'b0, "sleep 0b111: adc_clk0 / dac_clk not held low");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "sleep 0b111: core read (0x04) failed (bit 2 deferred: core runs)");
    `chk_rtl(`MBOOT.addr === `RELOAD_ADDR_A && `MBOOT.reboots == 3 &&
        `MBOOT.rebootn === 1'b1, "sleep writes moved the 0xBE trigger");
    wr(`R_SLEEP, 16'h0000); #200; n_adc_s = n_adc; n_dac_s = n_dac; #1000;
    chk(n_adc - n_adc_s > 100 && n_dac - n_dac_s > 100, "sleep 0: adc_clk0 / dac_clk not restored");
    adc_edge; t_slp = $realtime; dac_edge; slp_off1 = $realtime - t_slp;
    $display("INFO sleep: dac_clk vs adc_clk0 %0.4f ns before, %0.4f ns after wake", slp_off0, slp_off1);
    chk(slp_off1 - slp_off0 > -0.001 && slp_off1 - slp_off0 < 0.001, "sleep 0: dac_clk vs adc_clk0 phase changed");
  end endtask
  task phase_rows; begin
    // PLL0 absolute phase stepper (rows cap_phase / cmd_cap_phase): cap_phase = absolute value,
    // pulses = |new - old| position; the pace of the steps: tb_phase.vh
    phase_move(16'h0005);
    `chk_rtl(n_step == 5 && ps_net == 5, "psstep pulses != cap_phase = 5 / net +5"); $display("INFO psstep pulses = %0d", n_step);
    wr(`R_CMD_CAP_PHASE, 16'h0001); phase_rest;
    `chk_rtl(n_step == 5, "bare cmd_cap_phase re-apply: 0 pulses");
    phase_move(16'h0103);
    `chk_rtl(n_step == 13 && ps_net == -3, "0x103: +5 -> -3 = 8 down");
    phase_move(16'h01FB);
    `chk_rtl(n_step == 261 && ps_net == -251, "0x1FB: -3 -> -251 = 248 down");
    phase_move(16'h0008);
    `chk_rtl(n_step == 520 && ps_net == 8, "0x008: -251 -> +8 = 259 up");
    phase_move(16'h0010);
    `chk_rtl(n_step == 528 && ps_net == 16, "0x010: +8 -> +16 = 8 up");
    wr(`R_CAP_PHASE, 16'h0000); wr(`R_CMD_CAP_PHASE, 16'h0001); wr(`R_OFFSET_CH1, 16'h0000); phase_rest;
    `chk_rtl(n_step == 544 && ps_net == 0 && pos1 == 0, "0x000: +16 -> 0 = 16 down, back at 0 on output 1");
    chk(out46 === 1'b0, "write right after cmd_cap_phase lost (offset_ch1 = 0: out46 low)");
    $display("INFO psstep pulses total = %0d", n_step);
  end endtask
  task retarget_rows; begin
    // mid-run retarget: 0x1FB (-251) then 0x005 after a few steps -> walk turns back, ends at +5
    // net
    ps_min = 0; ca = n_step;
    wr(`R_CAP_PHASE, 16'h01FB); wr(`R_CMD_CAP_PHASE, 16'h0001); #2600;
    phase_move(16'h0005);
    `chk_rtl(ps_net == 5 && ps_min < 0 && ps_min > -251 && n_step - ca == 5 - 2 * ps_min,
        "mid-run retarget 0x1FB -> 0x005: net +5 after a partial down walk");
    $display("INFO retarget: down to %0d, net %0d, pulses %0d", ps_min, ps_net, n_step - ca);
    // the DAC clock is the capture clock: at position +5 it is 5 steps of 125 ps later than at the
    // wake-up, position 0 (dac_clk against adc_clk0 of the other PLL)
    dac_offset(off1); dt_r = wrap8(off1 - slp_off1);
    chk(dt_r > 0.624 && dt_r < 0.626, "capture phase steps move dac_clk with the capture clock");
    `chk_rtl(ps_sel_moved == 0, "psclksel never changes around a phase step");
  end endtask
`ifdef DEBUG_ROWS
  task bank_rows; begin
    // unit test bank (fpga/scope/testbank.py, docs/developer/44-unittest.md): read-only 0x91..0x9F on the
    // strobe path
    for (k = 1; k <= 7; k = k + 1) begin rd(8'h90 + k, q); c0[k] = ungray(q); end
    #100000;
    for (k = 1; k <= 7; k = k + 1) begin
      rd(8'h90 + k, q); dt = ungray(q) - c0[k]; $display("INFO bank 0x%h counter delta %0d (x4096 edges / 100 us)", 8'h90 + k, dt);
      if (k == 2 || k == 7) chk(dt >= 2 && dt <= 4, "bank 125 MHz counter");
      if (k == 3) chk(q === 16'h0000, "0x93 is no bank row: reads 0");
    end
    rd(8'h98, q); chk(q === 16'h0000, "0x98 is no bank row: reads 0");
    rd(8'h99, q); chk(q === 16'h0003, "bank PLL locks != 3"); $display("INFO bank 0x99 locks = %h", q);
    rd(8'h9B, q); chk(ungray(q) == 544, "bank psstep count != 544"); $display("INFO bank 0x9B psstep = %0d", ungray(q));
    rd(8'h9A, q); chk(ungray(q) == 545, "bank psdone count != 544 + 1 (idle high)"); $display("INFO bank 0x9A psdone = %0d", ungray(q));
    rd(8'h9C, q); chk(q === 16'h0001, "bank BRAM probe not done/ok"); $display("INFO bank 0x9C probe = %h", q);
    rd(8'h9D, q); chk(q === 16'h0000, "bank BRAM init mismatches");
    rd(8'h9F, q); chk(q === 16'hA5C3, "bank BRAM write readback"); $display("INFO bank 0x9F = %h", q);
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 on the strobe path");
  end endtask
`endif
`ifdef UT
  // One of the arms A2 .. A5 inverted for more than two windows: its row counts every capture, the
  // other three count none
  integer arm_k, arm_i;
  task arm_inverted(input integer arm); reg [15:0] arm_hold [0:3]; begin
    inv_arm = 4'b0001 << arm; #600000;
    rd(`R_UT_TDC_HOLD_CARRY, arm_hold[0]); rd(`R_UT_TDC_HOLD_FAN, arm_hold[1]);
    rd(`R_UT_TDC_HOLD_BRAM, arm_hold[2]); rd(`R_UT_TDC_HOLD_DSP, arm_hold[3]);
    inv_arm = 4'b0000; #1.5;
    release `UT_BANK.ut_tdc_cap_carry; release `UT_BANK.ut_tdc_cap_fan;
    release `UT_BANK.ut_tdc_cap_bram; release `UT_BANK.ut_tdc_cap_dsp;
    for (arm_i = 0; arm_i < 4; arm_i = arm_i + 1) begin
      $display("INFO A%0d inverted: A%0d = %0d", arm + 2, arm_i + 2, arm_hold[arm_i]);
      if (arm_i != arm) chk(arm_hold[arm_i] === 16'h0000, "A2 .. A5: a row counts while another arm is inverted");
      else case (arm)
        0: chk(arm_hold[arm_i] === 16'h8000, "A2 counts 32768 when inverted");
        1: chk(arm_hold[arm_i] === 16'h8000, "A3 counts 32768 when inverted");
        2: chk(arm_hold[arm_i] === 16'h8000, "A4 counts 32768 when inverted");
        default: chk(arm_hold[arm_i] === 16'h8000, "A5 counts 32768 when inverted");
      endcase
    end
  end endtask
  // Unit-test image (docs/developer/44-unittest.md): the rows of the time-to-digital stages
  // (regmap_v3.TEST_ROWS)
  task tdc_rows; begin
    rd(`R_UT_REV, q); chk(q === `UT_REV, "0x90 ut_rev = regmap_v3.UNIT_REV (chip_map.vh)");
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "unit image: map_rev = regmap_v3.MAP_REV");
    `UT_BANK.ut_arm_cnt = 25'h0FFFFF0; #300;          // arm now (2^24 ps clocks in silicon)
    rd(`R_UT_TDC_STATUS, q); chk(q[4] === 1'b1, "tdc_status bit 4 armed");
    // TDC (zero-delay sim): A1..A4 keep the launch polarity and sample the reference instant ->
    // hold 0; A0 (falling edge) is all-or-nothing per phase (0 or 32768); a polarity slip reads
    // 32768 on A1..A4, an uncounted capture 32767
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
    // A6 index + mux: pair 37 selected for >= 2 whole windows; inverting pair 38 must not show,
    // pair 37 must
    `UT_BANK.ut_ocv_idx = 6'd37; `UT_BANK.ut_ocv_dwell = 0; inv_ocv38 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] = A6 index 37 latched with the hold");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h0000, "A6 pair 37 hold 0 while pair 38 is inverted (mux index exact)");
    inv_ocv38 = 0; release `UT_BANK.ut_ocv_cap_38;
    `UT_BANK.ut_ocv_dwell = 0; inv_ocv37 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] still 37");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h8000, "A6 pair 37 counts 32768 when inverted"); $display("INFO A6 pair 37 inverted = %0d", q);
    inv_ocv37 = 0; release `UT_BANK.ut_ocv_cap_37;
    // negative: an inverted A1 chain reads 32768 = catches a dead counter or a collapsed chain; A3
    // unaffected. Re-forced on every launch edge (iverilog freezes a force whose right side is in
    // another module: it read 16384)
    inv_a1 = 1; force `UT_BANK.ut_tdc_lut7 = ~`UT_BANK.ut_tdc_launch; #600000;
    rd(`R_UT_TDC_HOLD_LUT, q); chk(q === 16'h8000, "A1 counts 32768 when inverted"); $display("INFO A1 inverted = %0d", q);
    rd(`R_UT_TDC_HOLD_FAN, q); chk(q === 16'h0000, "A3 unaffected");
    rd(`R_UT_TDC_HOLD_DSP, q); chk(q === 16'h0000, "A5 unaffected (a dsp hold wired to A1 reads 32768)");
    inv_a1 = 0; release `UT_BANK.ut_tdc_lut7;
    for (arm_k = 0; arm_k < 4; arm_k = arm_k + 1) arm_inverted(arm_k);
  end endtask
  task bank_address_rows; begin
    // the bank answers its rows only: addresses of other blocks and the free ones beside its rows
    // are not bank reads
    rd_ut(8'h52, q, h); chk(h === 1'b0, "0x52 (v3 win_words) not a bank read");
    rd_ut(8'h5E, q, h); chk(h === 1'b0, "0x5E (v3 record_fifo) not a bank read");
    rd_ut(8'h0F, q, h); chk(h === 1'b0, "0x0F (v3 events) not a bank read");
    rd_ut(8'hD7, q, h); chk(h === 1'b0, "0xD7 (free, between the xy rows and the TDC rows) not a bank read"); rd_ut(8'hE0, q, h); chk(h === 1'b0, "0xE0 (free, after the TDC rows) not a bank read");
    rd_ut(`R_UT_TDC_HOLD_OCV, q, h); chk(h === 1'b1, "0xDF is a bank read");
  end endtask
`endif
  // LCD-on flag: one rising edge since power-up, 1000 pixel clocks after the reset release
  task lcd_on_rows; begin
    while (lcd_18 !== 1'b1 && $realtime < t_release + 250000) #1000;
    $display("INFO lcd_18 on at %0t, reset release at %0t", t_on, t_release);
    chk(lcd_18 === 1'b1 && t_on - t_release > 150000 && t_on - t_release < 160000, "lcd_18 on 1000 px after the reset release");
    chk(n_on == 1, "lcd_18: not exactly one rising edge since power-up");
  end endtask
`ifndef NETLIST
`ifndef UT
  // Rows of the test bank in an image without them
  task absent_rows; begin
    rd(`R_UT_REV, q); chk(q === 16'h0000, "full: 0x90 absent, reads 0");
`ifdef TEST
    rd(`R_UT_CLK_PLL0REF, q); chk(q !== 16'h0000 && ^q !== 1'bx, "test: 0x92 page 1 answers (125 MHz counter not 0)");
`else
    // product image: page 1 (0x91-0x9F) is absent and reads 0; 0x49 / 0xBE answer without them
    rd(`R_UT_CLK_PLL0REF, q); chk(q === 16'h0000, "product: 0x92 page 1 absent, reads 0");
    rd(`R_UT_BRAM_STATUS, q); chk(q === 16'h0000, "product: 0x9C BRAM probe absent: reads 0");
`endif
  end endtask
  task span_rows; begin
    // interface v3 status / events from the blocks (docs/developer/46-register-map.md; top.py wiring):
    // span_ptr 0 + one span_data word + the swap strobe -> status [6] span_pending until the next
    // LCD frame start (polled, <= one frame), then events [2] span_swap (W1C); overlay_ptr 19200
    // (past its stream) -> events [4] stream_overrun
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
  end endtask
  task shot_rows; begin
    // screenshot path (docs/developer/39-compose.md), right after the span swap (a frame start just passed),
    // window at pixel 6090; the pixel values are judged by v3stim ui_shot (UISHOT). shot_ready is 0
    // while the capture is open, then 1.
    wr(`R_SHOT_ADDR_LO, 16'd6090); wr(`R_SHOT_ADDR_HI, 16'h0000); wr(`R_SHOT_STROBE, 16'h0001);
    rd(`R_SHOT_READY, q); chk(q === 16'h0000, "shot_ready 0 right after the shot_strobe (capture open)");
    k = 0; while (q !== 16'h0001 && k < 1800) begin #10000; rd(`R_SHOT_READY, q); k = k + 1; end
    $display("INFO shot ready after %0d x 10 us", k);
    chk(q === 16'h0001, "shot_ready within one LCD frame");
    // the pixel values = v3stim ui_shot (UISHOT); here: two pops, then no underrun
    rd(`R_SHOT_FIFO, q); rd(`R_SHOT_FIFO, q);
    rd(`R_EVENTS, q); chk(q[3] === 1'b0, "no FIFO underrun on the shot reads");
  end endtask
`endif
  task reload_fault_rows; begin
    // Reload trigger under data bus transients: each slot after the other one, early and late in
    // the write
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, 16'h0000); #100;     // select slot B
    reload_spike(`RELOAD_KEY, `RELOAD_ADDR_A, `RELOAD_KEY_B, 2.0);
    reload_spike(`RELOAD_KEY_B, `RELOAD_ADDR_B, `RELOAD_KEY, 2.0);
    reload_spike(`RELOAD_KEY, `RELOAD_ADDR_A, `RELOAD_KEY_B, 35.0);
    reload_spike(`RELOAD_KEY_B, `RELOAD_ADDR_B, `RELOAD_KEY, 35.0);
    // the other key without a release in between ends the pulse and starts none, it only selects
    // its slot
    reload_k = reload_n; wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, `RELOAD_KEY_B); #100;
    chk(reload_n == reload_k + 1 && reload_at === `RELOAD_ADDR_A && `MBOOT.addr === `RELOAD_ADDR_A && `MBOOT.rebootn === 1'b1,
        // it ends the pulse, the address does not move with it
        "reload: key B while key A is active");
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); #100;                       // a second key B selects slot B
    chk(reload_n == reload_k + 1 && `MBOOT.addr === `RELOAD_ADDR_B && `MBOOT.rebootn === 1'b1,
        "reload: the second key B selects slot B without a pulse");
    wr(`R_IMAGE_ID, 16'h0000);
    // slot B is selected, rebootn high. Writes that are no key write to 0xBE start nothing and
    // select nothing
    reload_k = reload_n;
    wr_edge(`R_IMAGE_ID, `RELOAD_KEY_B, 1'b1, 1'b0); wr_edge(`R_IMAGE_ID, `RELOAD_KEY_B, 1'b1, 1'b0);
    wr_edge(`R_IMAGE_ID, `RELOAD_KEY, 1'b1, 1'b0); wr_edge(`R_IMAGE_ID, `RELOAD_KEY, 1'b1, 1'b0); #100;
    chk(reload_n == reload_k && `MBOOT.addr === `RELOAD_ADDR_B && `MBOOT.rebootn === 1'b1, "reload: keys with NE0 high");
    wr(8'hBF, `RELOAD_KEY_B); wr(8'hBF, `RELOAD_KEY_B); wr(8'hBF, `RELOAD_KEY); wr(8'hBF, `RELOAD_KEY); #100;
    chk(reload_n == reload_k && `MBOOT.addr === `RELOAD_ADDR_B && `MBOOT.rebootn === 1'b1, "reload: keys at address 0xBF");
    // the same key three times: one fall of rebootn, it stays low
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, `RELOAD_KEY_B); #100;
    chk(reload_n == reload_k + 1 && `MBOOT.rebootn === 1'b0 && `MBOOT.addr === `RELOAD_ADDR_B,
        "reload: the same key three times falls once");
    wr(`R_IMAGE_ID, 16'h0000); #100;
    // a double rising edge of NWE inside one write = two writes of the same data: the key of the
    // selected slot fires, the release releases, the key of the other slot selects and fires
    wr_edge(`R_IMAGE_ID, `RELOAD_KEY_B, 1'b0, 1'b1); #100;
    chk(reload_n == reload_k + 2 && `MBOOT.rebootn === 1'b0 && `MBOOT.addr === `RELOAD_ADDR_B,
        "reload: key B with a double NWE edge");
    wr_edge(`R_IMAGE_ID, 16'h0000, 1'b0, 1'b1); #100;
    chk(reload_n == reload_k + 2 && `MBOOT.rebootn === 1'b1 && `MBOOT.addr === `RELOAD_ADDR_B,
        "reload: release with a double NWE edge");
    wr_edge(`R_IMAGE_ID, `RELOAD_KEY, 1'b0, 1'b1); #100;
    chk(reload_n == reload_k + 3 && `MBOOT.rebootn === 1'b0 && `MBOOT.addr === `RELOAD_ADDR_A,
        "reload: key A with a double NWE edge selects and fires");
    wr(`R_IMAGE_ID, 16'h0000);
  end endtask
  task lock_loss_rows; begin
    // PLL3 loses its lock (PLL0 is not reset, the core clock goes on): 0x49 reads 0, 0xBE still
    // starts a reload
    rd(`R_PLL_LOCK_LOST, q);
    chk(q === 16'h001E, "0x4A reads 0x1E before the forced lock loss");
    force dut.u_clocks.pll3_lock = 1'b0; #500;                 // 0x4A samples the locks at 10 MHz
    rd(`R_FPGA_READY, q); chk(q === 16'h0000, "0x49 reads 0 while PLL3 has no lock");
    rd(`R_PLL_LOCK_LOST, q); chk(q === 16'h001D, "0x4A reads 0x1D after PLL3 lost its lock");
    reload_k = reload_n; wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, `RELOAD_KEY_B); #100;
    chk(reload_n == reload_k + 1 && reload_at === `RELOAD_ADDR_B, "reload without the PLL3 lock");
    wr(`R_IMAGE_ID, 16'h0000);
    release dut.u_clocks.pll3_lock; #500;
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 reads 1 after the PLL3 lock is back");
    rd(`R_PLL_LOCK_LOST, q); chk(q === 16'h001F, "0x4A reads 0x1F after the PLL3 lock is back");
    // PLL3 loses its lock while the core clock stands still: 0x49 does not wait for a clock edge of
    // the core
    force dut.u_clocks.clk_cap125_ps = 1'b0; #100;
    force dut.u_clocks.pll3_lock = 1'b0; #100;
    rd(`R_FPGA_READY, q); chk(q === 16'h0000, "0x49 reads 0 on a PLL3 lock loss with the core clock stopped");
    release dut.u_clocks.pll3_lock; release dut.u_clocks.clk_cap125_ps; #200;
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 reads 1 after the core clock and the PLL3 lock are back");
    // only PLL0 without a lock
    force dut.u_clocks.pll0_lock = 1'b0; #100;
    rd(`R_FPGA_READY, q); chk(q === 16'h0000, "0x49 reads 0 while PLL0 has no lock");
    rd(`R_PLL_LOCK_LOST, q); chk(q === 16'h001B, "0x4A reads 0x1B while PLL0 has no lock");
    release dut.u_clocks.pll0_lock; #200;
    rd(`R_FPGA_READY, q); chk(q === 16'h0001, "0x49 reads 1 after the PLL0 lock is back");
    // every PLL output stands still: both slots can still be requested
    force dut.u_clocks.clk_10m = 1'b0; force dut.u_clocks.clk_125_pll0ref = 1'b0;
    force dut.u_clocks.clk_lcd_out = 1'b0; force dut.u_clocks.clk_lcd_pix = 1'b0; force dut.u_clocks.pll0_fb = 1'b0;
    force dut.u_clocks.clk_cap125_ps = 1'b0; #100;
    reload_k = reload_n; wr(`R_IMAGE_ID, `RELOAD_KEY_B); wr(`R_IMAGE_ID, `RELOAD_KEY_B); #100;
    chk(reload_n == reload_k + 1 && reload_at === `RELOAD_ADDR_B, "reload to slot B with all PLL clocks stopped");
    wr(`R_IMAGE_ID, 16'h0000); wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, `RELOAD_KEY); #100;
    chk(reload_n == reload_k + 2 && reload_at === `RELOAD_ADDR_A, "reload to slot A with all PLL clocks stopped");
    wr(`R_IMAGE_ID, 16'h0000); #100;
    chk(`MBOOT.rebootn === 1'b1, "reload: release with all PLL clocks stopped");
  end endtask
`endif
  initial begin
    powerup_rows; identity_rows;
`ifdef SIGNAL_PATH
    adc_bit_stuck = $test$plusargs("adc_bit_stuck");
    if (adc_bit_stuck) begin adc_rows; $display("RESULT ok=%0d bad=%0d", ok, bad); $finish; end
`endif
    reload_rows; offset_rows; dac_rows; board_rows; display_rows; sleep_rows; phase_rows;
`ifdef DEBUG_ROWS
    bank_rows;
`endif
    retarget_rows;
`ifdef UT
    tdc_rows; bank_address_rows;
`else
    lcd_colours;
`ifdef SIGNAL_PATH
    adc_rows; trig_rows; deep_rows; packed_rows;
`endif
`ifdef NETLIST
    picture_wait;                                    // no wait for a frame start on this path
    lcd_rows;
`else
    absent_rows; span_rows;
    // the span swap waited for the start of the second frame: an undamaged picture is complete
    picture_wait;
    lcd_rows;
    shot_rows;
`endif
`endif
    lcd_on_rows;
`ifndef NETLIST
    reload_fault_rows; lock_loss_rows;
`endif
    $display("RESULT ok=%0d bad=%0d", ok, bad); $finish;
  end
  initial begin #`TB_END; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line
endmodule
