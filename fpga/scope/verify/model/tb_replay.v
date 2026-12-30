// A block of the recorder against the record model: replays bench.txt at the ports of the block and
// compares every output in every clock. The line format and the macros of ports.vh are described in
// `fpga/scope/verify/model/README.md`, "Files of the block benches". A row starts in the power-up state:
// the first one with the initial values, the others after a reset, which loads the same values. An
// output that floats is a difference. The checkers of port_rules/port_rules.v run along: the ports
// between slot manager and record writer, and the store write against the rings that readers own.
// Per row and field only the first difference is printed; all are counted.
`timescale 1ns/1ps
`include "ports.vh"
module tb_replay;
  reg clk = 0, rst = 0;
  reg [`IN_BITS-1:0] in = 0;
  wire [`OUT_BITS-1:0] out;
  reg [`OUT_BITS-1:0] want, undefined, before;
  `DUT

  `RULES
  wire [31:0] rule_errors = `RULE_ERRORS; reg [31:0] rule_errors_before = 0;

  integer ok = 0, bad = 0, file, got, clock;
  reg [8*48-1:0] row, next_row; reg [8*256-1:0] path;
  // per field: a difference of this row is printed. The last: input to output
  reg [`FIELDS:0] reported;

  task check(input integer field, input [8*40-1:0] name, input [63:0] value, input [63:0] expected,
             input [63:0] undef, input [63:0] all);
    if (undef !== all) begin                // a field without a defined bit is not compared
      if (((value ^ expected) & ~undef) === 64'd0) ok = ok + 1;      // z or x in `value` gives x
      else begin
        bad = bad + 1;
        if (!reported[field])
          $display("BAD %0s row %0s clock %0d: %h, expected %h, undefined bits %h", name, row, clock, value, expected, undef);
        reported[field] = 1;
      end
    end
  endtask

  task fail(input [8*40-1:0] name);
    begin bad = bad + 1; $display("BAD %0s row %0s clock %0d", name, row, clock); end
  endtask

  // `clock` is the one that began the next row, or the last of the file
  task end_row;
    begin
      if (`RULED) begin
        if (rule_errors === rule_errors_before) ok = ok + 1;
        else fail("port rules");
      end
      rule_errors_before = rule_errors;
    end
  endtask

  initial begin
    file = 0;
    if ($value$plusargs("vectors=%s", path)) file = $fopen(path, "r");
    if (file == 0) begin $display("BAD no vector file"); $finish; end
    row = 0; got = 5;
    while (got == 5) begin
      got = $fscanf(file, "%s %d", next_row, clock);
      if (got == 2 && clock == 0) begin
        reported = 0;
        if (row != 0) begin end_row; rst = 1; #2 clk = 1; #2 clk = 0; rst = 0; end
        row = next_row;
      end
      #1 before = out;
      if (got == 2) got = 2 + $fscanf(file, "%h %h %h", in, want, undefined);
      if (got == 5) begin
        #1;
        // docs/developer/47-record-contract.md, "Parts and their ports": an output is a register or logic
        // behind registers (`FOLLOW_MASK leaves out the table read)
        if ((out & `FOLLOW_MASK) === (before & `FOLLOW_MASK)) ok = ok + 1;
        else begin
          if (reported[`FIELDS]) bad = bad + 1; else fail("output follows an input");
          reported[`FIELDS] = 1;
        end
        `CHECKS
        #1 clk = 1; #2 clk = 0;
      end
    end
    if (row != 0) end_row;
    if (!$feof(file)) begin bad = bad + 1; $display("BAD vector file: a line is not complete"); $finish; end
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
