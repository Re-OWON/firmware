// SPI trigger against the firmware's decoder: replays mcu/testdata/trigger_spi.txt (format: its
// head) on the tb build. Every hit of the file has to come as one event with the index of its beat,
// and no other event. trig_time and the idle count are driven with values the engine must not use.
// LONG = 0: only the clock periods up to 1 us.
`timescale 1ns / 1ps
`include "fields.vh"
`include "ref_n.vh"
module tb_trigger_spi;
  parameter LONG = 1;
  reg clk = 0, rst = 0, arm = 0, restart = 0;
  reg [`SETTINGS_W-1:0] settings = 0; reg [`CMD_W-1:0] cmd = 0;
  reg [16:0] ridx = 0; reg [7:0] la = 8'h9c, lb = 8'h9c;
  wire ev, lane, forced; wire [16:0] tidx; wire [`STATUS_W-1:0] status;
  reg [7:0] tb_time = 0;
  trigger dut(.clk(clk), .rst(rst), .raw__beat({3'b000, lb, la, ridx}), .trig__arm(arm), .settings(settings), .qualifier(2'b00), .restart(restart), .thresholds_written(1'b0), .front_end_changed(1'b0),
              .cmd(cmd), .timebase(tb_time), .trig__event(ev), .trig__idx(tidx), .trig__lane(lane), .debug__forced(forced),
              .status(status));
  always #4 clk = ~clk;

  integer hits [0:63];
  integer ok = 0, bad = 0, f, n, period = 0, beat = 0, want = 0, got = 0, vectors = 0, total = 0;
  integer a, b, c, i;
  reg [63:0] pat, msk; reg [15:0] cfg; reg [8*200-1:0] text; reg [7:0] kind; reg skip = 0;

  // one clock with the inputs set before it; the event belongs to the beat REF_LATENCY - 1 clocks
  // back
  task step; begin
    ridx = beat;
    @(negedge clk);
    if (ev) begin
      if (got < want && beat - (`REF_LATENCY - 1) == hits[got] && tidx === hits[got][16:0] && !forced) ok = ok + 1;
      else begin bad = bad + 1; if (bad < 30) $display("BAD SPI unexpected hit: vector %0d period %0d beat %0d", vectors, period, beat - (`REF_LATENCY - 1)); end
      while (got < want && hits[got] <= beat - (`REF_LATENCY - 1)) got = got + 1;
    end
    arm = !ev; restart = 0; beat = beat + 1;
  end endtask
  // the end of a vector: as many events as hits
  task finish_vector; begin
    if (vectors > 0 && !skip) begin
      if (ok + bad < total) begin bad = bad + 1; $display("BAD SPI hit missing: vector %0d period %0d", vectors, period); end
      total = ok + bad;
    end
  end endtask
  initial begin
    f = $fopen("mcu/testdata/trigger_spi.txt", "r");
    if (f == 0) begin $display("BAD SPI no mcu/testdata/trigger_spi.txt"); $finish; end
    `F_TRIG_TYPE = 6; `F_TRIG_HOLDOFF = 0; `F_TRIG_SOURCE = 0; `F_TRIG_SLOPE = 1; `F_TRIG_SWEEP = 1; `F_TRIG_LEVEL_MODE = 0;
    `F_CH_ENABLE = 3; `F_TRIG_HI_CH1 = 30; `F_TRIG_LO_CH1 = -30; `F_TRIG_HI_CH2 = 30; `F_TRIG_LO_CH2 = -30;
    kind = 0;
    while (kind != "E") begin
      n = $fscanf(f, " %c", kind);
      if (n != 1) begin bad = bad + 1; $display("BAD SPI vector file without its end"); kind = "E"; end
      case (kind)
        "#": n = $fgets(text, f);
        "V": begin
          finish_vector;
          n = $fscanf(f, "%d %d %h %h %h", period, a, pat, msk, cfg);
          skip = LONG == 0 && period > 125;
          `F_SER_PATTERN = pat; `F_SER_MASK = msk; `F_SER_CFG = cfg | 16'h1E00; `F_TRIG_TIME = 20 + a;
          beat = 0; want = 0; got = 0; restart = 1; arm = 0; vectors = vectors + 1;
        end
        "H": begin n = $fscanf(f, "%d %d %d", hits[want], b, c); want = want + 1; if (!skip) total = total + 1; end
        "R": begin
          n = $fscanf(f, "%d %d %d", a, b, c);
          la = a ? 100 : -100; lb = b ? 100 : -100;
          if (!skip) for (i = 0; i < c; i = i + 1) step;
        end
      endcase
    end
    finish_vector;
    if (vectors != 14) begin bad = bad + 1; $display("BAD SPI %0d vectors, not 14", vectors); end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
