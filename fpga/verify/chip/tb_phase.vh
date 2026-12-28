  // Pace of the PLL0 phase stepper (clocks.py): the next step follows the answer psdone of the PLL,
  // or comes 64 clocks after the last one when there is no answer. The two forces act on the
  // synchronized psdone during the move of 259 steps (task phase_move, steps 262 to 520); the test
  // bank counts psdone itself and is not touched.
  integer ps_gap = 0, ps_gap_last = 0, ps_early = 0, ps_k, ps_c;
  reg ps_answer = 1, ps_done_was = 1;
  always @(negedge `PLL_STEP_CLK) begin
    ps_gap = ps_gap + 1;
    if (`PLL_STEP === 1'b1) begin
      if (!ps_answer && ps_gap < 64) ps_early = ps_early + 1;
      ps_gap_last = ps_gap; ps_gap = 0; ps_answer = 0;
    end else if (dut.u_clocks.ps_done === 1'b1 && ps_done_was === 1'b0) ps_answer = 1;
    ps_done_was = dut.u_clocks.ps_done;
  end
  initial begin
    wait (n_step >= 300); @(negedge `PLL_STEP_CLK); #0.1;
    chk(ps_gap_last < 16, "phase step: follows the answer of the last step");
    // no answer at all
    force dut.u_clocks.ps_done = 1'b1; ps_k = n_step;
    for (ps_c = 0; ps_c < 400 && n_step < ps_k + 3; ps_c = ps_c + 1) @(negedge `PLL_STEP_CLK);
    #0.1; chk(n_step == ps_k + 3 && ps_gap_last == 64, "phase step: 64 clocks after the last one without an answer");
    release dut.u_clocks.ps_done;
    // an answer 40 clocks late
    wait (n_step >= 320); @(negedge `PLL_STEP_CLK); #0.1; ps_k = n_step;
    force dut.u_clocks.ps_done = 1'b0; repeat (40) @(negedge `PLL_STEP_CLK);
    #0.1; chk(n_step == ps_k, "phase step: none before a late answer");
    release dut.u_clocks.ps_done; repeat (4) @(negedge `PLL_STEP_CLK);
    #0.1; chk(n_step == ps_k + 1, "phase step: follows a late answer");
    wait (n_step >= 520); #100;
    chk(ps_early == 0, "phase step: none before the answer or the time limit");
  end
