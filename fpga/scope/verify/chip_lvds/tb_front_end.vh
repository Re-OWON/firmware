  // Front end lines: a row moves the lines of its own channel and no other. The pins are read by name
  // inside the chip; their balls (pins.csv): CH1 = relay M5, gain L4 N4 M4, coupling T6, bandwidth
  // M3; CH2 = relay C5, gain E6 E4 D5, coupling C6, bandwidth F7. A bandwidth ball is high for limit off.
  // A want word is {gain, bandwidth limit, relay, coupling}, the balls stand in the same order.
  wire [5:0] fe_balls_1 = {dut.gain_5, dut.gain_4, dut.gain_3, dut.bw_limit_0, dut.atten_1, dut.coupling_0};
  wire [5:0] fe_balls_2 = {dut.gain_2, dut.gain_1, dut.gain_0, dut.bw_limit_1, dut.atten_0, dut.coupling_1};
  function [15:0] fe_row(input [5:0] want); fe_row = {9'h0, want[5:1], 1'b0, want[0]}; endfunction
  integer fe_n;
  reg fe_relay, fe_gain, fe_coupling, fe_bandwidth;    // 1 = right in every step so far
  task fe_step(input [5:0] want1, input [5:0] want2); begin
    #200;
    fe_relay = fe_relay & (fe_balls_1[1] === want1[1]) & (fe_balls_2[1] === want2[1]);
    fe_gain = fe_gain & (fe_balls_1[5:3] === want1[5:3]) & (fe_balls_2[5:3] === want2[5:3]);
    fe_coupling = fe_coupling & (fe_balls_1[0] === want1[0]) & (fe_balls_2[0] === want2[0]);
    fe_bandwidth = fe_bandwidth & (fe_balls_1[2] === ~want1[2]) & (fe_balls_2[2] === ~want2[2]);
  end endtask
  task front_end_rows; begin
    chk(fe_balls_1 === 6'b000100 && fe_balls_2 === 6'b000100, "front end: levels before the first write");
    {fe_relay, fe_gain, fe_coupling, fe_bandwidth} = 4'b1111;
    // one bit at a time in one row while the other row is 0, then the same with the other row all 1
    for (fe_n = 0; fe_n < 6; fe_n = fe_n + 1) begin
      wr(`R_FE_CH2, fe_row(0)); wr(`R_FE_CH1, fe_row(6'd1 << fe_n)); fe_step(6'd1 << fe_n, 0);
      wr(`R_FE_CH2, fe_row(6'h3f)); fe_step(6'd1 << fe_n, 6'h3f);
      wr(`R_FE_CH1, fe_row(0)); wr(`R_FE_CH2, fe_row(6'd1 << fe_n)); fe_step(0, 6'd1 << fe_n);
      wr(`R_FE_CH1, fe_row(6'h3f)); fe_step(6'h3f, 6'd1 << fe_n);
    end
    chk(fe_relay, "front end: a row does not move the relay of its channel alone");
    chk(fe_gain, "front end: a row does not move the gain lines of its channel alone, bit 0 first");
    chk(fe_coupling, "front end: a row does not move the coupling of its channel alone");
    chk(fe_bandwidth, "front end: a bandwidth ball is not low for limit on and high for limit off");
    wr(`R_FE_CH1, 0); wr(`R_FE_CH2, 0);
  end endtask
