// A block of the recorder against the record model (docs/47): replays bench.txt (replay.py) at the ports of the block and
// compares every output in every clock. A line = one clock: the inputs are driven, the outputs of the same line are
// compared, then comes the clock edge. A row starts in the power-up state: the first one with the initial values, the
// others after a reset, which loads the same values. Expected bits that are z are undefined and not compared.
// The checker recorder/port_rules.v watches the ports between the slot manager and the record writer in the same run.
// Per row and field only the first difference is printed; all are counted.
// ports.vh (replay.py): `IN_BITS, `OUT_BITS, `FIELDS, the block as `DUT, one check per output field as `CHECKS, and
// `WRITER = the path of the record writer.
`timescale 1ns/1ps
`include "ports.vh"
module tb_replay;
  reg clk = 0, rst = 0;
  reg [`IN_BITS-1:0] in = 0;
  wire [`OUT_BITS-1:0] out;
  reg [`OUT_BITS-1:0] want, before;
  `DUT

  wire [31:0] rule_errors; reg [31:0] rule_errors_before = 0;
  port_rules rules(.clk(clk), .rst(rst), .start(`WRITER.control__start), .drop(`WRITER.control__drop),
    .finish(`WRITER.control__finish), .ring(`WRITER.control__ring), .mode(`WRITER.control__mode),
    .busy(`WRITER.progress__busy), .ended(`WRITER.progress__ended), .extent(`WRITER.progress__extent), .errors(rule_errors));

  integer ok = 0, bad = 0, file, got, clock;
  reg [8*48-1:0] row, next_row; reg [8*256-1:0] path;
  reg [`FIELDS:0] reported;                 // per field: a difference of this row is printed. The last: input to output

  task check(input integer field, input [8*40-1:0] name, input [63:0] value, input [63:0] expected);
    if (expected[0] !== 1'bz)
      casez (expected)
        value: ok = ok + 1;
        default: begin
          bad = bad + 1;
          if (!reported[field]) $display("BAD %0s row %0s clock %0d: %h, expected %h", name, row, clock, value, expected);
          reported[field] = 1;
        end
      endcase
  endtask

  task end_row;
    begin
      if (rule_errors === rule_errors_before) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD port rules row %0s", row); end
      rule_errors_before = rule_errors;
    end
  endtask

  initial begin
    file = 0;
    if ($value$plusargs("vectors=%s", path)) file = $fopen(path, "r");
    if (file == 0) begin $display("BAD no vector file"); $finish; end
    row = 0; got = 4;
    while (got == 4) begin
      got = $fscanf(file, "%s %d", next_row, clock);
      if (got == 2 && clock == 0) begin
        reported = 0;
        if (row != 0) begin end_row; rst = 1; #2 clk = 1; #2 clk = 0; rst = 0; end
        row = next_row;
      end
      #1 before = out;
      if (got == 2) got = 2 + $fscanf(file, "%h %h", in, want);
      if (got == 4) begin
        #1;
        // section 4.2: an output is a register or logic behind registers
        if (out === before) ok = ok + 1;
        else begin
          bad = bad + 1;
          if (!reported[`FIELDS]) $display("BAD output follows an input, row %0s clock %0d", row, clock);
          reported[`FIELDS] = 1;
        end
        `CHECKS
        #1 clk = 1; #2 clk = 0;
      end
    end
    if (row != 0) end_row;
    if (!$feof(file)) begin bad = bad + 1; $display("BAD vector file: a line is not complete"); end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
