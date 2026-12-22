// Chip tb (docs/43 §4; run by fpga/verify/chip/verify.sh): the emitted chip hds307s_fpga on its pins with the PLL model
// clocks. The board wiring swaps MCU data bits 13/14 onto pads exmc_d14/d13 (damages.tsv wires them straight: the
// image ID and the 0xD007 reboot must fail). GD32 EXMC bus timing: extended mode A at 120 MHz HCLK for reads and
// writes (reads ASET 5 + DSET 10 = the stock setting, NOE only in the data phase, task rd; writes at the timing the MCU
// firmware uses, task wr). Images (chip/verify.sh emits each; caps = regmap_v3.image_caps): no define = product image (caps
// 0x68F3: the debug rows 0x91-0x9F page 1 and 0xA6-0xA8 BW-2 are absent: read 0, writes ignored; the screenshot rows
// 0xA0-0xA5 answer, RULES P10; 0x49 / 0xBE answer, Q-D6), -DTEST = test-flag image (HDS_TEST_FLAG=1 emit, caps CAPS_TEST: page 1, BW-2 R1 / R2 rows,
// screenshot path), -DUT = unit-test image rows (HDS_REDUCED=1 emit). -DNETLIST = decoded post-route netlist (pin/bus
// rows only; add -DTEST for a test-flag pnr). Last line RESULT ok= bad=.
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
  wire [113:0] o;                                    // unused outputs
  wire lcd_pclk, adc_clk0, dac_clk, out46, lcd_18;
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
    .adc_d0(1'b0), .adc_d1(1'b0), .adc_d2(1'b0), .adc_d3(1'b0), .adc_d4(1'b0), .adc_d5(1'b0), .adc_d6(1'b0), .adc_d7(1'b0),
    .adc_d8(1'b0), .adc_d9(1'b0), .adc_d10(1'b0), .adc_d11(1'b0), .adc_d12(1'b0), .adc_d13(1'b0), .adc_d14(1'b0), .adc_d15(1'b0),
    .exmc_a16(addr[0]), .exmc_a17(addr[1]), .exmc_a18(addr[2]), .exmc_a19(addr[3]), .exmc_a20(addr[4]), .exmc_a21(addr[5]),
    .exmc_a22(addr[6]), .exmc_a23(addr[7]), .exmc_ne0(ncs), .exmc_nwe(nwe), .exmc_noe(noe),
    .exmc_d0(bus[0]), .exmc_d1(bus[1]), .exmc_d2(bus[2]), .exmc_d3(bus[3]), .exmc_d4(bus[4]), .exmc_d5(bus[5]), .exmc_d6(bus[6]),
    .exmc_d7(bus[7]), .exmc_d8(bus[8]), .exmc_d9(bus[9]), .exmc_d10(bus[10]), .exmc_d11(bus[11]), .exmc_d12(bus[12]),
    .exmc_d13(`B13), .exmc_d14(`B14), .exmc_d15(bus[15]),
    .lcd_pclk(lcd_pclk), .adc_clk0(adc_clk0), .dac_clk(dac_clk), .out46(out46), .lcd_18(lcd_18));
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
`ifndef NETLIST
  task rd_ut(input [7:0] a, output [15:0] q, output h); begin   // rd + h = the unit bank drives this read (u_unittest.rd)
`ifdef DEBUG_ROWS
    addr = a; ncs = 0; #41.667 noe = 0; #83.333 q = bus; h = dut.u_clk_io.u_unittest.rd; noe = 1; ncs = 1; #16.667;
`else   // product image: the bank builds nothing (unittest.py, process-cut D4) and has no instance -> never drives a read
    addr = a; ncs = 0; #41.667 noe = 0; #83.333 q = bus; h = 1'b0; noe = 1; ncs = 1; #16.667;
`endif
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
  always @(posedge dut.u_clk_io.pll0_psstep) n_step = n_step + 1;
`endif
  // signed net position (psdown sampled at psstep, as the PLL takes it) = the 0xD0 target, not only a count
  integer ps_net = 0, ps_min = 0;
`ifndef NETLIST
  always @(posedge dut.u_clk_io.pll0_psstep) begin
    ps_net = ps_net + (dut.u_clk_io.pll0_psdown ? -1 : 1); if (ps_net < ps_min) ps_min = ps_net;
  end
`endif
  reg [15:0] q;
  reg h;                         // rd_ut: the unit bank drove the read
  reg [15:0] c0 [1:8];
  function [15:0] ungray(input [15:0] g); integer i; begin
    ungray[15] = g[15]; for (i = 14; i >= 0; i = i - 1) ungray[i] = ungray[i + 1] ^ g[i];
  end endfunction
  integer k, dt, ca, cb, cc, cd, ce;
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
  always @(dut.out38) begin
    if (n38 == 0) t38_0 = $realtime; if (n38 == 1) t38_1 = $realtime; n38 = n38 + 1;
    if (n38 == 1) t38_off = $realtime - t_dac;                              // first edge's offset after dac_clk
    if (n38 > 1 && ($realtime - t_dac - t38_off > 0.01 || $realtime - t_dac - t38_off < -0.01)) t38_dac = t38_dac + 1;
  end
  always @(dut.out39) n39 = n39 + 1;
`ifndef NETLIST
  integer ps_c1 = 0, ps_c2 = 0, ps_sel_moved = 0;
  integer c1z = 0;
  reg [2:0] sel_at_step;
  integer pos1 = 0, pos2 = 0;      // signed step positions per output (the model's dsh[k] is only the pending delta)
  always @(posedge dut.u_clk_io.pll0_psstep) begin
    #0.1; sel_at_step = dut.u_clk_io.pll0_psclksel;
    if (sel_at_step == 3'd1) begin ps_c1 = ps_c1 + 1; pos1 = pos1 + (dut.u_clk_io.pll0_psdown ? -1 : 1); end
    else if (sel_at_step == 3'd2) begin ps_c2 = ps_c2 + 1; pos2 = pos2 + (dut.u_clk_io.pll0_psdown ? -1 : 1); end
    repeat (4) begin @(posedge dut.u_clk_io.clk_125_pll0ref); #0.1; if (dut.u_clk_io.pll0_psclksel !== sel_at_step) ps_sel_moved = ps_sel_moved + 1; end
  end
`endif
`ifdef UT
  reg inv_a1 = 0;                                    // negative row: A1 chain output = not launch while set
  always @(dut.u_clk_io.u_unittest.ut_tdc_launch)
    if (inv_a1) force dut.u_clk_io.u_unittest.ut_tdc_lut7 = ~dut.u_clk_io.u_unittest.ut_tdc_launch;
  reg inv_ocv37 = 0, inv_ocv38 = 0;                  // A6 negatives: capture 37 / 38 takes not launch while set
  always @(posedge dut.u_clk_io.u_unittest.ut_core_clk) begin   // after the edge (a force at the edge races the _s FF
    #1;                                                         // and reads half the samples): not the
    if (inv_ocv37) force dut.u_clk_io.u_unittest.ut_ocv_cap_37 = ~dut.u_clk_io.u_unittest.ut_tdc_cap_ref;   // ref sample
    if (inv_ocv38) force dut.u_clk_io.u_unittest.ut_ocv_cap_38 = ~dut.u_clk_io.u_unittest.ut_tdc_cap_ref;
  end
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
    // boot reads the fw checks before it trusts an image (fpgamap slot::scope_image; G6 at v3 item (c))
    rd(`R_MAP_REV, q); chk(q === `MAP_REV, "0x04 map_rev = regmap_v3.MAP_REV");
`ifdef UT
    rd(`R_CAPS, q); chk(q === `CAPS_UNIT, "0x05 caps = regmap_v3.image_caps(reduced)");
`elsif TEST
    rd(`R_CAPS, q); chk(q === `CAPS_TEST, "0x05 caps = regmap_v3.image_caps(test flag) = CAPS_TEST");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`else
    rd(`R_CAPS, q); chk(q === `CAPS_PRODUCT, "0x05 caps = regmap_v3.image_caps(product) = 0x68F3");
    rd(`R_BUILD, q); chk(q === `BUILD, "0x06 build = env HDS_BUILD of the emit");
`endif
    // multiboot (clk_io MultibootTrigger, regmap_v3.RELOAD_SLOTS, row RELOAD-B-FPGA): the pad-order keys do not
    // reboot; key A -> rebootn low pulse + address 0x00; key B -> pulse + address 0x10, held across the release (0)
    // until the next key
    wr(`R_IMAGE_ID, 16'hB007); wr(`R_IMAGE_ID, 16'h0000); wr(`R_IMAGE_ID, 16'hB00B); wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.reboots == 0, "0xB007 / 0xB00B (pad-order keys) rebooted");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY); #200;
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.reboots == 1, "slot A key did not reboot");
    chk(dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_A, "slot A key: MBOOT address != slot A");
`endif
    wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.rebootn === 1'b1 && dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_A,
        "slot A release: rebootn not high / address moved");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY_B); #200;
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.reboots == 2 && dut.u_clk_io.u_mboot.mboot.rebootn === 1'b0,
        "slot B key did not start a rebootn pulse");
    chk(dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_B, "slot B key: MBOOT address != slot B");
`endif
    wr(`R_IMAGE_ID, 16'h0000); #200;
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.rebootn === 1'b1 && dut.u_clk_io.u_mboot.mboot.reboots == 2,
        "slot B release: rebootn not high");
    chk(dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_B, "slot B release: MBOOT address left slot B");
`endif
    wr(`R_IMAGE_ID, `RELOAD_KEY); wr(`R_IMAGE_ID, 16'h0000); #200;   // leave the trigger at slot A
`ifndef NETLIST
    chk(dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_A && dut.u_clk_io.u_mboot.mboot.reboots == 3,
        "slot A key after B: address != slot A");
`endif
    chk(out46 === 1'b0, "out46 offset PWM high at offset_ch1 = 0");
    wr(`R_OFFSET_CH1, 16'hFFFF); #1000;
    chk(out46 === 1'b1, "out46 offset PWM low at offset_ch1 = FFFF");
    wr(`R_GEN_ON, 16'h0001); #1000;
    chk(n_dac > 50, "dac_clk stopped with gen_on = 1");
    // sleep 0xB9 (clk_io SleepLatch, row NI10-F1, review 2026-12-20-ni10-fable D2): 0b011 holds adc_clk0 and dac_clk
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
    chk(dut.u_clk_io.u_mboot.mboot.addr === `RELOAD_ADDR_A && dut.u_clk_io.u_mboot.mboot.reboots == 3 &&
        dut.u_clk_io.u_mboot.mboot.rebootn === 1'b1, "sleep writes moved the 0xBE trigger latches");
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
    chk(dut.u_clk_io.pll0_psdown === 1'b0, "psdown != 0xD0 bit 8");
`endif
    wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 5, "bare 0xD1 re-apply: 0 pulses");
`endif
    wr(`R_CAP_PHASE, 16'h0103); wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 13 && ps_net == -3 && dut.u_clk_io.pll0_psdown === 1'b1, "0x103: +5 -> -3 = 8 down");
`endif
    wr(`R_CAP_PHASE, 16'h01FB); wr(`R_CMD_CAP_PHASE, 16'h0001); #17000;
`ifndef NETLIST
    chk(n_step == 261 && ps_net == -251 && dut.u_clk_io.pll0_psdown === 1'b1, "0x1FB: -3 -> -251 = 248 down");
`endif
    wr(`R_CAP_PHASE, 16'h0008); wr(`R_CMD_CAP_PHASE, 16'h0001); #17500;
`ifndef NETLIST
    chk(n_step == 520 && ps_net == 8 && dut.u_clk_io.pll0_psdown === 1'b0, "0x008: -251 -> +8 = 259 up");
`endif
    wr(`R_CAP_PHASE, 16'h0010); wr(`R_CMD_CAP_PHASE, 16'h0001); #1000;
`ifndef NETLIST
    chk(n_step == 528 && ps_net == 16, "0x010: +8 -> +16 = 8 up");
`endif
    wr(`R_CAP_PHASE, 16'h0000); wr(`R_CMD_CAP_PHASE, 16'h0001); wr(`R_XY_ON, 16'h0001); #1500;
`ifndef NETLIST
    chk(n_step == 544 && ps_net == 0 && dut.u_clk_io.pll0_psdown === 1'b1, "0x000: +16 -> 0 = 16 down");
`endif
`ifndef UT   // the reduced core (unit image) has no XY block
`ifndef NETLIST
    chk(dut.u_clk_io.u_core.\xy_settings.xy_on  === 1'b1, "xy_on right after cmd_cap_phase lost (v3 0x60 bit 0)");
`endif
`endif
    wr(`R_XY_ON, 16'h0000);                           // XY off again (bit 0 was only the write-not-lost marker)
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
    chk(ps_net == 5 && ps_min < 0 && ps_min > -251 && n_step - ca == 5 - 2 * ps_min && dut.u_clk_io.pll0_psdown === 1'b0,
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
    $display("INFO R1 start: C1 position %0d C2 position %0d", pos1, pos2);
    chk(pos2 == 0 && ps_c2 == 0,
        "R1 default: every FW 0xD0/0xD1 step moved C1 only (psclksel 1)");
    chk(dut.u_clk_io.pll0_psclksel === 3'd1, "R1 default: psclksel 1 at rest");
`endif
    wr(`R_ETS_DAC_PHASE, 16'h0005); #2000;
    dac_offset(off1); dt_r = wrap8(off1 - off0 - 0.625);
    $display("INFO R1 0xAF=5: dac_clk vs adc_clk0 %0.4f -> %0.4f ns", off0, off1);
    chk(dt_r > -0.01 && dt_r < 0.01, "R1 0xAF = 5: dac_clk 625 ps later vs adc_clk0");
`ifndef NETLIST
    chk(pos2 == 5 && pos1 - c1z == 5 && dut.u_clk_io.pll0_psclksel === 3'd1,
        "R1 0xAF = 5: C2 +5, C1 unchanged, psclksel back to 1");
`endif
    wr(`R_CAP_PHASE, 16'h0103); wr(`R_CMD_CAP_PHASE, 16'h0001); #2000;           // FW capture walk while the DAC sits at +5
    dac_offset(off2); dt_r = wrap8(off2 - off1);
    chk(dt_r > -0.01 && dt_r < 0.01, "R1 capture walk does not move dac_clk");
`ifndef NETLIST
    chk(pos1 - c1z == -3 && pos2 == 5, "R1 0xD0 = 0x103 with DAC +5: C1 -3, C2 still +5");
`endif
    wr(`R_ETS_DAC_PHASE, 16'h0108); wr(`R_CAP_PHASE, 16'h0002); wr(`R_CMD_CAP_PHASE, 16'h0001); #4000;   // both walks at once (interleaved steps)
`ifndef NETLIST
    chk(pos1 - c1z == 2 && pos2 == -8, "R1 both at once: C1 +2, C2 -8");
`endif
    wr(`R_ETS_DAC_PHASE, 16'h0000); wr(`R_CAP_PHASE, 16'h0005); wr(`R_CMD_CAP_PHASE, 16'h0001); #4000;   // restore
    dac_offset(off3); dt_r = wrap8(off3 - off0);
    $display("INFO R1 restore: dac_clk vs adc_clk0 %0.4f ns (start %0.4f)", off3, off0);
    chk(dt_r > -0.001 && dt_r < 0.001, "R1 0xAF = 0: dac_clk phase restored exactly");
`ifndef NETLIST
    chk(pos1 - c1z == 5 && pos2 == 0 && dut.u_clk_io.pll0_psclksel === 3'd1,
        "R1 restore: C1 +5, C2 0, psclksel 1");
    chk(ps_sel_moved == 0, "R1: psclksel never changed within 4 ps clocks after a psstep");
    $display("INFO R1 steps: C1 %0d C2 %0d, psclksel glitches %0d", ps_c1, ps_c2, ps_sel_moved);
`endif
    // ---- R2 (clk_io 'R2'): out38 toggler, dac domain; off = fectl value; bursts end on their own; run 0 stops
    b38 = dut.out38; n38 = 0; n39 = 0; t38_dac = 0; #2000;
    chk(n38 == 0 && n39 == 0, "R2 default: out38 / out39 static (toggler off)");
    wr(`R_TOGGLE_HALF, 16'h0004); #500;                                  // half period 4 DAC clocks; run still 0
    chk(n38 == 0, "R2 half-period write alone does not start");
    t38_0 = 0; wr(`R_TOGGLE_CTL, 16'h0031); #2000;                     // 3 periods, run
    $display("INFO R2 burst 3 x 64 ns: %0d edges, first half %0.3f ns", n38, t38_1 - t38_0);
    chk(n38 == 6 && n39 == 0 && dut.out38 === b38, "R2 burst 3 periods: 6 out38 edges, out39 none, ends at the fectl value");
    chk(t38_1 - t38_0 > 31.99 && t38_1 - t38_0 < 32.01, "R2 inverted half = 4 DAC clocks (32 ns)");
    $display("INFO R2 out38 edge offset after dac_clk posedge %0.3f ns", t38_off);
    chk(t38_dac == 0, "R2 out38 edges at one fixed offset after dac_clk (DAC clock grid)");
    n38 = 0; #2000; chk(n38 == 0, "R2 burst end: no more edges");
    wr(`R_TOGGLE_CTL, 16'h0000); wr(`R_TOGGLE_HALF, 16'h0000); #500; n38 = 0; wr(`R_TOGGLE_CTL, 16'h0001); #40000;   // default half 1024 (8.192 us), continuous
    $display("INFO R2 default half, continuous: %0d edges in 40 us, first half %0.3f ns", n38, t38_1 - t38_0);
    chk(n38 == 5 && t38_1 - t38_0 > 8191.99 && t38_1 - t38_0 < 8192.01, "R2 default half period 1024 DAC clocks, continuous");
    wr(`R_TOGGLE_CTL, 16'h0000); #100; n38 = 0; #20000;
    chk(n38 == 0 && dut.out38 === b38, "R2 run 0 stops at once, out38 = fectl value");
`ifndef NETLIST
    chk(pos2 == 0, "R2 does not move the DAC phase");
`endif
`else   // product: BW-2 rows absent (caps bw2 clear): writes ignored, no DAC phase step, out38 never toggles
`ifndef NETLIST
    ca = n_step;
`endif
    b38 = dut.out38; n38 = 0; n39 = 0;
    wr(`R_ETS_DAC_PHASE, 16'h0005); wr(`R_TOGGLE_HALF, 16'h0004); wr(`R_TOGGLE_CTL, 16'h0031); #4000;
`ifndef NETLIST
    chk(n_step == ca && ps_c2 == 0 && pos2 == 0 && dut.u_clk_io.pll0_psclksel === 3'd1,
        "product: 0xA6 write ignored (no PLL0 step, C2 position 0, psclksel 1)");
`endif
    chk(n38 == 0 && n39 == 0 && dut.out38 === b38, "product: 0xA7 / 0xA8 writes ignored (out38 static = fectl value)");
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
    dut.u_clk_io.u_unittest.ut_arm_cnt = 25'h0FFFFF0; #300;          // arm now (2^24 ps clocks in silicon)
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
    dut.u_clk_io.u_unittest.ut_ocv_idx = 6'd37; dut.u_clk_io.u_unittest.ut_ocv_dwell = 0; inv_ocv38 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] = A6 index 37 latched with the hold");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h0000, "A6 pair 37 hold 0 while pair 38 is inverted (mux index exact)");
    inv_ocv38 = 0; release dut.u_clk_io.u_unittest.ut_ocv_cap_38;
    dut.u_clk_io.u_unittest.ut_ocv_dwell = 0; inv_ocv37 = 1; #600000;
    rd(`R_UT_TDC_STATUS, q); chk(q[10:5] === 6'd37, "tdc_status[10:5] still 37");
    rd(`R_UT_TDC_HOLD_OCV, q); chk(q === 16'h8000, "A6 pair 37 counts 32768 when inverted"); $display("INFO A6 pair 37 inverted = %0d", q);
    inv_ocv37 = 0; release dut.u_clk_io.u_unittest.ut_ocv_cap_37;
    // negative: an inverted A1 chain reads 32768 = catches a dead counter or a collapsed chain; A3 unaffected.
    // Re-forced on every launch edge (iverilog freezes a force whose right side is in another module: it read 16384)
    inv_a1 = 1; force dut.u_clk_io.u_unittest.ut_tdc_lut7 = ~dut.u_clk_io.u_unittest.ut_tdc_launch; #600000;
    rd(`R_UT_TDC_HOLD_LUT, q); chk(q === 16'h8000, "A1 counts 32768 when inverted"); $display("INFO A1 inverted = %0d", q);
    rd(`R_UT_TDC_HOLD_FAN, q); chk(q === 16'h0000, "A3 unaffected");
    rd(`R_UT_TDC_HOLD_DSP, q); chk(q === 16'h0000, "A5 unaffected (a dsp hold wired to A1 reads 32768)");
    inv_a1 = 0; release dut.u_clk_io.u_unittest.ut_tdc_lut7;
    // the bank answers its rows only: the rev-9 addresses (v3 rows now) and the free window ends are not bank reads
    rd_ut(8'h52, q, h); chk(h === 1'b0, "0x52 (v3 win_len) not a bank read");
    rd_ut(8'h5E, q, h); chk(h === 1'b0, "0x5E (v3 fifo_a) not a bank read");
    rd_ut(8'h0F, q, h); chk(h === 1'b0, "0x0F (v3 events) not a bank read");
    rd_ut(8'hB9, q, h); chk(h === 1'b0, "0xB9 (free) not a bank read"); rd_ut(8'hDA, q, h); chk(h === 1'b0, "0xDA (free) not a bank read");
    rd_ut(`R_UT_TDC_HOLD_OCV, q, h); chk(h === 1'b1, "0xB8 is a bank read"); rd_ut(`R_UT_PROBE_CHANGED_4, q, h); chk(h === 1'b1, "0xD9 is a bank read");
`else
`ifndef NETLIST
    rd_ut(`R_UT_REV, q, h); chk(h === 1'b0 && q === 16'h0000, "full: 0xB0 no bank read, reads 0");
    rd_ut(`R_UT_PROBE_LEVEL_0, q, h); chk(h === 1'b0 && q === 16'h0000, "full: 0xD0 no bank read, reads 0");
`ifdef TEST
    rd_ut(`R_UT_CLK_10M, q, h); chk(h === 1'b1, "test: 0x91 page 1 is a bank read");
`else
    // product (caps 0x68F3 = CAPS_PRODUCT): page 1 and BW-2 rows absent -> no bank read, data 0; 0x49 / 0xBE answer (Q-D6);
    // the screenshot rows 0xA0-0xA5 answer (caps shotbuf, RULES P10: see "product: shot path answers" below)
    rd_ut(`R_UT_CLK_10M, q, h); chk(h === 1'b0 && q === 16'h0000, "product: 0x91 page 1 absent: no bank read, reads 0");
    rd_ut(`R_UT_BRAM_STATUS, q, h); chk(h === 1'b0 && q === 16'h0000, "product: 0x9C BRAM probe absent: reads 0");
    rd_ut(`R_ETS_DAC_PHASE, q, h); chk(h === 1'b0 && q === 16'h0000, "product: 0xA6 ets_dac_phase absent: reads 0");
    rd_ut(`R_FPGA_READY, q, h); chk(h === 1'b0 && q === 16'h0001, "product: 0x49 = 1 without the bank (Q-D6)");
    rd_ut(`R_IMAGE_ID, q, h); chk(h === 1'b0 && q === `IMAGE_ID, "product: 0xBE image ID without the bank (Q-D6)");
`endif
    rd_ut(8'h90, q, h); chk(h === 1'b0, "full: 0x90 not a bank read");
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
