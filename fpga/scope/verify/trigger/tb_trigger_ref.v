// Trigger against its reference model: replays the seeded vectors of ref_model.py (every type x
// condition x DUAL / SINGLE, holdoff, arm / force) on the build with small counters and compares
// event, idx, lane and forced in every clock with the expectation of the model. The files
// ref_clk.hex, ref_set.hex and ref_n.vh and the clock convention: fpga/scope/verify/trigger/README.md.
// One "BAD" line per mismatch, RESULT at the end.
`timescale 1ns/1ps
`include "fields.vh"
`include "ref_n.vh"
module tb_trigger_ref;
  reg clk = 0, rst = 0, arm = 0, restart = 0, thresholds = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`CMD_W-1:0] cmd = 0;
  reg [16:0] ridx = 0; reg [7:0] la = 0, lb = 0; reg single = 0;
  wire ev, lane, forced; wire [16:0] tidx; wire [`STATUS_W-1:0] status;
  reg [7:0] tb_time = 0;
  always @(posedge clk) tb_time <= tb_time + 1'b1;
  reg [298:0] sv = 0;
  trigger dut(.clk(clk), .rst(rst), .raw__beat({2'b00, single, lb, la, ridx}), .trig__arm(arm), .settings(settings), .qualifier(sv[297:296]), .restart(restart), .thresholds_written(thresholds), .front_end_changed(1'b0),
              .cmd(cmd), .timebase(tb_time), .trig__event(ev), .trig__idx(tidx), .trig__lane(lane), .debug__forced(forced),
              .status(status));
  always #4 clk = ~clk;

  reg [39:0] C [0:`REF_CLOCKS-1]; reg [298:0] S [0:`REF_VECS-1];
  integer ok = 0, bad = 0, t, nev = 0;
  reg [7:0] shown = 0;   // [type]: a mismatch of this trigger type was printed
  reg [255:0] shown_group = 0;   // [group]: a mismatch of this check group was printed
  reg [39:0] w;
  task drive(input integer k);
    begin
      w = C[k];
      // a vector start = a write to a trigger row; S [298] = to threshold rows only
      restart = w[19] && !S[w[39:24]][298]; thresholds = w[19] && S[w[39:24]][298];
      if (w[19]) begin
        sv = S[w[39:24]];
        `F_TRIG_TYPE = sv[3:0]; `F_TRIG_TIME = sv[35:4]; `F_TRIG_HOLDOFF = sv[67:36];
        `F_TRIG_HI_CH1 = sv[75:68]; `F_TRIG_LO_CH1 = sv[83:76]; `F_TRIG_HI_CH2 = sv[91:84]; `F_TRIG_LO_CH2 = sv[99:92];
        `F_TRIG_SOURCE = sv[100]; `F_TRIG_SLOPE = sv[101];
        `F_SER_PATTERN = sv[191:128]; `F_SER_MASK = sv[255:192]; `F_SER_CFG = sv[270:256]; `F_TRIG_SWEEP = 1; `F_TRIG_LEVEL_MODE = 0; `F_CH_ENABLE = 3;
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
        // the first mismatch of each trigger type is always printed: damages.tsv names its rows by
        // type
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
      if (t == `REF_SER_START) begin rst = 1; @(negedge clk); rst = 0; end
      if (t < `REF_CLOCKS) drive(t);
    end
    if (nev < 100) begin bad = bad + 1; $display("BAD ref: only %0d expected events", nev); end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
