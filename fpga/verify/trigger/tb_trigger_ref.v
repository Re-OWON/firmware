// trigger reference tb (S4-4 D6): replays the seeded random vectors of fpga/verify/trigger/ref_model.py (every type 0-5
// x condition x DUAL / SINGLE, holdoff, arm / force) on the tb build and compares event / idx / lane / forced every
// clock with the model's expectation. Clock entry t is driven before posedge t; the event register after posedge t is
// checked at the following negedge (beat t - (REF_LATENCY - 1) and its idx; REF_LATENCY comes from ref_model.py). Files from ref_model.py: ref_clk.hex
// ([7:0] lane a, [15:8] lane b, [16] single, [17] arm, [18] cmd_force, [19] vector start, [20] event, [21] lane,
// [22] forced, [39:24] vector; F4-MCU-A: 16 bit, was [31:24]), ref_set.hex (per vector: [3:0] trig_type, [35:4] time, [67:36] holdoff, hi1 lo1 hi2 lo2
// from bit 68 (8 bits each), [100] source, [101] slope, S4-8: [143:128] ser_pattern, [159:144] ser_mask, [170:160]
// ser_cfg; NI10-F4: [180:172] ser_cfg2, ni11 [182:172] (resync, slide), [239:192] ser_pattern [63:16], [287:240] ser_mask [63:16], [295:288] check group: 0 or the number of a group of
// rows with written-out expectations, ref_model.py G_*), ref_n.vh. One "BAD" line per mismatch, RESULT at the end. S4-8 D7: the type 6 vectors (from
// REF_SER_START on, after the LONG vectors) start from one rst clock (the model restarts from power-up there); LONG = 0
// skips from REF_SHORT_CLOCKS to them.
`timescale 1ns/1ps
`include "fields.vh"
`include "ref_n.vh"
module tb_trigger_ref;
  parameter LONG = 1;   // 0: without the last vectors of ~200k clocks each (item-4 D4: pulse T = 65535 .. 65537), REF_SHORT_CLOCKS
  reg clk = 0, rst = 0, arm = 0, restart = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`CMD_W-1:0] cmd = 0;
  reg [16:0] ridx = 0; reg [7:0] la = 0, lb = 0; reg single = 0;
  wire ev, lane, forced; wire [16:0] tidx; wire [`STATUS_W-1:0] status;
  reg [7:0] tb_time = 0;
  always @(posedge clk) tb_time <= tb_time + 1'b1;
  trigger dut(.clk(clk), .rst(rst), .raw__beat({single, lb, la, ridx}), .trig__arm(arm), .settings(settings), .restart(restart),
              .cmd(cmd), .timebase(tb_time), .trig__event(ev), .trig__idx(tidx), .trig__lane(lane), .trig__forced(forced),
              .status(status));
  always #4 clk = ~clk;

  reg [39:0] C [0:`REF_CLOCKS-1]; reg [295:0] S [0:`REF_VECS-1];
  integer ok = 0, bad = 0, t, nev = 0;
  reg [7:0] shown = 0;   // [type]: a mismatch of this trigger type was printed
  reg [255:0] shown_group = 0;   // [group]: a mismatch of this check group was printed
  reg [39:0] w; reg [295:0] sv;
  task drive(input integer k);
    begin
      w = C[k];
      restart = w[19];   // a vector start = a write to a trigger row
      if (w[19]) begin
        sv = S[w[39:24]];
        `F_TRIG_TYPE = sv[3:0]; `F_TRIG_TIME = sv[35:4]; `F_TRIG_HOLDOFF = sv[67:36];
        `F_TRIG_HI_CH1 = sv[75:68]; `F_TRIG_LO_CH1 = sv[83:76]; `F_TRIG_HI_CH2 = sv[91:84]; `F_TRIG_LO_CH2 = sv[99:92];
        `F_TRIG_SOURCE = sv[100]; `F_TRIG_SLOPE = sv[101];
        `F_SER_PATTERN = sv[143:128]; `F_SER_MASK = sv[159:144]; `F_SER_CFG = sv[170:160];
        `F_SER_CFG2 = sv[182:172]; `F_SER_PATTERN_1 = sv[207:192]; `F_SER_PATTERN_2 = sv[223:208]; `F_SER_PATTERN_3 = sv[239:224];
        `F_SER_MASK_1 = sv[255:240]; `F_SER_MASK_2 = sv[271:256]; `F_SER_MASK_3 = sv[287:272]; `F_TRIG_SWEEP = 1; `F_TRIG_LEVEL_MODE = 0; `F_CH_ENABLE = 3;
      end
      la = w[7:0]; lb = w[15:8]; single = w[16]; arm = w[17]; cmd[`C_CMD_FORCE] = w[18]; ridx = k;
    end
  endtask
  task check(input integer k);
    reg [16:0] ei;
    begin
      w = C[k]; ei = k - (`REF_LATENCY - 1);
      if (ev !== w[20] || (w[20] && (tidx !== ei || lane !== w[21] || forced !== w[22]))) begin
        bad = bad + 1;
        // the first mismatch of each trigger type is always printed: damages.tsv names its rows by type
        if (bad < 30 || !shown[`F_TRIG_TYPE & 7])
          $display("BAD ref type %0d cond %0d t %0d vec %0d ev %b exp %b idx %0d exp %0d lane %b exp %b forced %b exp %b",
                               `F_TRIG_TYPE & 4'd7, (`F_TRIG_TYPE >> 3) & 1'b1, k, w[39:24], ev, w[20], tidx, ei, lane, w[21], forced, w[22]);
        shown[`F_TRIG_TYPE & 7] = 1;
        if (sv[295:288] != 0 && !shown_group[sv[295:288]])
          $display("BAD group %0d : t %0d vec %0d ev %b exp %b", sv[295:288], k, w[39:24], ev, w[20]);
        shown_group[sv[295:288]] = 1;
      end else if (w[20]) ok = ok + 1;
      nev = nev + w[20];
    end
  endtask
  initial begin
    $readmemh("ref_clk.hex", C); $readmemh("ref_set.hex", S);
    t = 0; drive(0);
    while (t < `REF_CLOCKS) begin
      @(negedge clk); check(t);
      t = t + 1;
      if (!LONG && t == `REF_SHORT_CLOCKS) t = `REF_SER_START;
      if (t == `REF_SER_START) begin rst = 1; @(negedge clk); rst = 0; end
      if (t < `REF_CLOCKS) drive(t);
    end
    if (nev < 100) begin bad = bad + 1; $display("BAD ref: only %0d expected events", nev); end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
