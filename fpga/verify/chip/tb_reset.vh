  // Reset generator (clocks.py): PLL3 stable for 2048 reference clocks of 100 ns -> PLL0 starts;
  // both stable for 2048 more -> every domain is released, about 438 us after power-up. A PLL of
  // the model locks 256 clocks of its reference after its reset: PLL3 after 25.6 us, PLL0 2 us
  // after its start. The unit run drops the synchronized PLL3 lock at 50 us, so both steps come
  // 25 us later. The bus is free for these rows until 540 us.
  reg [15:0] q_rst;
  // While a domain is held its clock runs, and every register of the core that is not read under a
  // valid bit must keep its start value: held_regs.vh (mk_held_vh.py), built from the design,
  // compares them on each clock and sets moved_<block>, or moved_scan for the registers in the
  // domain lcd. A register without a reset therefore passes only if it really holds. For that the
  // bench moves the pads during the reset: bus writes and reads, ADC data, a new picture frame, a
  // low psdone. Two registers beside the core are watched here: the LCD-on delay and the phase
  // stepper. Not watched, because they have no reset: the lock counter (domain ref), the pad
  // registers of the ADC, the reload trigger (clocked by NWE), the synchronizers beside the core
  // and the counters of the test bank, which are read as differences.
  integer held_core = 0, held_lcd = 0, held_ps = 0;      // clock edges while the domain is held
  reg moved_lcd_on = 0, moved_ps = 0;
  realtime t_pll0_lock = 0;                              // first lock of PLL0
  always @(posedge dut.u_clocks.pll0_lock) if (t_pll0_lock == 0) t_pll0_lock = $realtime;
  integer held_addr, held_seed = 1;
`include "held_regs.vh"
  always @(negedge dut.u_clocks.clk_cap125_ps) if (dut.u_clocks.running === 1'b0) begin
    held_core = held_core + 1;
  end
  always @(negedge dut.u_clocks.clk_lcd_pix) if (dut.u_clocks.running === 1'b0) begin
    held_lcd = held_lcd + 1;
    if (dut.u_pads.lcd_on_left !== 1000) moved_lcd_on = 1;                  // counter, down
  end
  always @(negedge `PLL_STEP_CLK) if (dut.u_clocks.running === 1'b0) begin
    held_ps = held_ps + 1;
    // follows the psdone forced below
    if (dut.u_clocks.ps_done_before !== 1) moved_ps = 1;
  end
  initial begin
    // the new picture frame as the event wire inside each block: a force on the port
    // xy.plane__frame runs back through the joined port nets into the synchronizer register that
    // drives it
    force dut.u_core.xy.frame_toggle = 1'b1; force dut.u_core.compose.frame_event = 1'b1; force dut.u_clocks.ps_done = 1'b0;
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
    // every address with a setting, a command or a data stream, not the test bank, the reload
    // trigger and 0xCE up
    for (held_addr = 0; held_addr < 8'hCE; held_addr = held_addr + 1)
      if (held_addr[7:4] != 4'h9 && held_addr != 8'hBE) begin
        {adc_ch2, adc_ch1} = $random(held_seed); wr(held_addr, 16'hFFFF);
        {adc_ch2, adc_ch1} = $random(held_seed); rd(held_addr, q_rst);
      end
    {adc_ch2, adc_ch1} = 16'h0000;
    #(400000 - $realtime);
    chk(dut.u_clocks.running === 1'b0, "reset: held until 2048 clocks of both locks");
    // must be lost; `wr` of the facade would follow within 8 core clocks
    wr(`R_GAIN_A, 16'hFFFF); #100;
    chk(held_core > 1000 && held_lcd > 1000 && held_ps > 1000,
        "reset: core, lcd and ps are clocked while they are held");
    chk(!moved_top, "reset: core top (timebase, release registers) changes before the release");
    chk(!moved_frontend, "reset: frontend changes before the release");
    chk(!moved_trigger, "reset: trigger changes before the release");
    chk(!moved_recorder, "reset: recorder changes before the release");
    chk(!moved_store, "reset: store changes before the release");
    chk(!moved_readout, "reset: readout changes before the release");
    chk(!moved_stats, "reset: stats changes before the release");
    chk(!moved_compose, "reset: compose changes before the release");
    chk(!moved_gen, "reset: gen changes before the release");
    chk(!moved_fectl, "reset: fectl changes before the release");
    chk(!moved_facade, "reset: facade changes before the release");
    chk(!moved_xy, "reset: xy changes before the release");
    chk(!moved_scan, "reset: lcd domain (compose scan) changes before the release");
    chk(!moved_lcd_on, "reset: lcd domain (LCD-on delay) changes before the release");
    chk(!moved_ps, "reset: ps domain (phase stepper) changes before the release");
    release dut.u_core.xy.frame_toggle; release dut.u_core.compose.frame_event; release dut.u_clocks.ps_done;
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0000, "0x49 reads 0 before the release");
    rd(`R_PLL_LOCK_LOST, q_rst); chk(q_rst === 16'h0016, "0x4A reads 0x16 before the release");
    #(500000 - $realtime);
    chk(dut.u_clocks.running === 1'b1 && dut.u_clocks.ps_released === 1'b1, "reset: released after 2048 clocks of both locks");
    // a count that starts with the reset of PLL0 instead of its lock ends 2 us too early
    chk(t_pll0_lock > 0 && t_release - t_pll0_lock > 204000, "reset: step 2 waits for the PLL0 lock");
    // Most settings registers have no reset (facade.py): only the reset of the write strobe keeps
    // the bus write above out
    chk(`FACADE_SETTINGS === 0, "reset: settings read 0 after the release");
    chk(dut.u_core.timebase !== 0 && dut.u_pads.lcd_on_left !== 1000, "reset: core and lcd run after the release");
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0001, "0x49 reads 1 after the release");
    rd(`R_PLL_LOCK_LOST, q_rst); chk(q_rst === 16'h001E, "0x4A reads 0x1E after a start with both locks");
  end
