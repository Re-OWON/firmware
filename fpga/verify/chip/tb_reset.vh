  // Reset generator (clocks.py): PLL3 stable for 2048 reference clocks of 100 ns -> PLL0 starts; both stable for 2048
  // more -> every domain is released, about 411 us after power-up. The unit run drops the PLL3 lock at 50 us, so both
  // steps come 50 us later. The force is on the synchronized lock: one on pll3_lock reaches extlock in the PLL model and
  // stops its clocks. The bus is free for these rows until 540 us.
  reg [15:0] q_rst;
  // While a domain is held its clock runs, and one register per block is watched: it must keep its power-up value. Each one
  // would leave that value without the reset, whatever the other blocks do: a counter, or a register whose next value
  // differs from its power-up value while every other block is held. Three registers move only on an input, which the bench
  // gives during the reset: a bus write (facade), a new picture frame (xy), a low psdone (ps).
  // A register watched here must have a reset. If its block drops it for that register, watch another one of the block.
  // Not watched, because they have no reset: the lock counter (domain ref), the pad registers of the ADC, the reload trigger
  // (clocked by NWE), the synchronizers and the counters of the test bank, which are read as differences.
  integer held_core = 0, held_dac = 0, held_lcd = 0, held_ps = 0;      // clock edges while the domain is held
  reg moved_timebase = 0, moved_frontend = 0, moved_trigger = 0, moved_recorder = 0, moved_store = 0, moved_readout = 0,
      moved_stats = 0, moved_compose = 0, moved_gen = 0, moved_fectl = 0, moved_facade = 0, moved_xy = 0;
  reg moved_dac = 0, moved_scan = 0, moved_lcd_on = 0, moved_ps = 0;
  always @(negedge dut.u_clocks.clk_cap125_ps) if (dut.u_clocks.running === 1'b0) begin
    held_core = held_core + 1;
    if (dut.u_core.timebase !== 0) moved_timebase = 1;
    if (dut.u_core.frontend.lowpass.write_ptr !== 0) moved_frontend = 1;    // counter
    if (dut.u_core.trigger.tick !== 0) moved_trigger = 1;                   // 1 while the timebase is 0
    if (dut.u_core.recorder.all_unclaimed_q !== 0) moved_recorder = 1;      // 1 while no reader holds a record
    if (dut.u_core.store.turn !== 0) moved_store = 1;                       // toggle between the two readers
    if (dut.u_core.readout.fifo_space0 !== 0) moved_readout = 1;            // 1 while the CH1 FIFO is empty
    if (dut.u_core.stats.span_tick !== 0) moved_stats = 1;                  // counter, runs while the timebase is 0
    if (dut.u_core.compose.colour_index !== 0) moved_compose = 1;           // address 0 gives the first palette colour, 3
    if (dut.u_core.gen.band_cnt !== 0) moved_gen = 1;                       // counter
    if (dut.u_core.fectl.aux_cnt !== 0) moved_fectl = 1;                    // counter
    if (dut.u_core.facade.wr !== 0) moved_facade = 1;                       // the bus write below
    if (dut.u_core.xy.frame_seen !== 0) moved_xy = 1;                       // follows the frame toggle forced below
  end
  always @(negedge dut.u_clocks.clk_dac125_ps) if (dut.u_clocks.running === 1'b0) begin
    held_dac = held_dac + 1;
    if (dut.u_core.gen.timebase.burst_period_count !== 0) moved_dac = 1;    // counter
  end
  always @(negedge dut.u_clocks.clk_lcd_pix) if (dut.u_clocks.running === 1'b0) begin
    held_lcd = held_lcd + 1;
    if (dut.u_core.compose.hpos !== 0) moved_scan = 1;                      // counter
    if (dut.u_pads.lcd_on_left !== 1000) moved_lcd_on = 1;                  // counter, down
  end
  always @(negedge `PLL_STEP_CLK) if (dut.u_clocks.running === 1'b0) begin
    held_ps = held_ps + 1;
    if (dut.u_clocks.ps_done_before !== 1) moved_ps = 1;                    // follows the psdone forced below
  end
  initial begin
    force dut.u_core.xy.plane__frame = 1'b1; force dut.u_clocks.ps_done = 1'b0;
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
    wr(`R_GAIN_A, 16'hFFFF); #100;                   // must be lost; `wr` of the facade would follow within 8 core clocks
    chk(held_core > 1000 && held_dac > 1000 && held_lcd > 1000 && held_ps > 1000,
        "reset: core, dac, lcd and ps are clocked while they are held");
    chk(!moved_timebase, "reset: timebase counts before the release");
    chk(!moved_frontend, "reset: frontend changes before the release");
    chk(!moved_trigger, "reset: trigger changes before the release");
    chk(!moved_recorder, "reset: recorder changes before the release");
    chk(!moved_store, "reset: store changes before the release");
    chk(!moved_readout, "reset: readout changes before the release");
    chk(!moved_stats, "reset: stats changes before the release");
    chk(!moved_compose, "reset: compose changes before the release");
    chk(!moved_gen, "reset: gen changes before the release");
    chk(!moved_fectl, "reset: fectl changes before the release");
    chk(!moved_facade, "reset: facade takes a bus write before the release");
    chk(!moved_xy, "reset: xy changes before the release");
    chk(!moved_dac, "reset: dac domain (gen) changes before the release");
    chk(!moved_scan, "reset: lcd domain (compose scan) changes before the release");
    chk(!moved_lcd_on, "reset: lcd domain (LCD-on delay) changes before the release");
    chk(!moved_ps, "reset: ps domain (phase stepper) changes before the release");
    release dut.u_core.xy.plane__frame; release dut.u_clocks.ps_done;
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0000, "0x49 reads 0 before the release");
    #(500000 - $realtime);
    chk(dut.u_clocks.running === 1'b1 && dut.u_clocks.ps_released === 1'b1, "reset: released after 2048 clocks of both locks");
    // Most settings registers have no reset (facade.py): only the reset of the write strobe keeps the bus write above out
    chk(`FACADE_SETTINGS === 0, "reset: settings read 0 after the release");
    chk(dut.u_core.timebase !== 0 && dut.u_pads.lcd_on_left !== 1000, "reset: core and lcd run after the release");
    rd(`R_FPGA_READY, q_rst); chk(q_rst === 16'h0001, "0x49 reads 1 after the release");
    rd(`R_PLL_LOCK_LOST, q_rst); chk(q_rst === 16'h0000, "0x4A reads 0 after a start with both locks");
  end
