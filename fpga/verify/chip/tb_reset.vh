  // Reset generator (clocks.py): PLL3 stable for 2048 reference clocks of 100 ns -> PLL0 starts; both stable for 2048
  // more -> every domain is released, about 411 us after power-up. The unit run drops the PLL3 lock at 50 us, so both
  // steps come 50 us later. The force is on the synchronized lock: one on pll3_lock reaches extlock in the PLL model and
  // stops its clocks. The bus is free for these rows until 540 us.
  reg [15:0] q_rst;
  integer held_core = 0, held_dac = 0, held_lcd = 0;       // clock edges while the domain is held
  integer early_core = 0, early_lcd = 0;                   // ... with a register that is not at its power-up value
  always @(negedge dut.u_clocks.clk_cap125_ps) if (dut.u_clocks.running === 1'b0) begin
    held_core = held_core + 1;
    if (dut.u_core.timebase !== 0 || dut.u_core.fectl.aux_cnt !== 0) early_core = early_core + 1;
  end
  always @(negedge dut.u_clocks.clk_dac125_ps) if (dut.u_clocks.running === 1'b0) held_dac = held_dac + 1;
  always @(negedge dut.u_clocks.clk_lcd_pix) if (dut.u_clocks.running === 1'b0) begin
    held_lcd = held_lcd + 1;
    if (dut.u_pads.lcd_on_left !== 1000) early_lcd = early_lcd + 1;
  end
  initial begin
    #5; rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0000, "0x49 reads 0 before the PLLs lock");
    #1000; chk(dut.u_clocks.pll0_reset === 1'b1, "PLL0 reset high until PLL3 is stable");
`ifdef UT
    #(50000 - $realtime); force dut.u_clocks.pll3_locked = 1'b0;
    #300; release dut.u_clocks.pll3_locked;
    #(240000 - $realtime); chk(dut.u_clocks.pll0_reset === 1'b1, "PLL0 reset: a gap in the PLL3 lock starts the count again");
`else
    #(200000 - $realtime); chk(dut.u_clocks.pll0_reset === 1'b1, "PLL0 reset high until 2048 clocks of PLL3 lock");
`endif
    #(270000 - $realtime); chk(dut.u_clocks.pll0_reset === 1'b0, "PLL0 reset low after its start");
    #(400000 - $realtime);
    chk(dut.u_clocks.running === 1'b0, "reset: held until 2048 clocks of both locks");
    chk(held_core > 1000 && held_dac > 1000 && held_lcd > 1000, "reset: core, dac and lcd are clocked while they are held");
    chk(early_core == 0, "reset: no state change in core before release");
    chk(early_lcd == 0, "reset: no state change in lcd before release");
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0000, "0x49 reads 0 before the release");
    #(500000 - $realtime);
    chk(dut.u_clocks.core_released === 1'b1 && dut.u_clocks.dac_released === 1'b1 && dut.u_clocks.lcd_released === 1'b1 &&
        dut.u_clocks.ps_released === 1'b1, "reset: every domain is released");
    chk(dut.u_core.timebase !== 0 && dut.u_pads.lcd_on_left !== 1000, "reset: core and lcd run after the release");
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0001, "0x49 reads 1 after the release");
    rd(`R_PLL_LOCK_LOST, q_rst); chk(q_rst === 16'h0000, "0x4A reads 0 after a start with both locks");
  end
