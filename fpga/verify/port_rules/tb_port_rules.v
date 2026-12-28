// Driver of the checkers of port_rules.v on the port values of the record model
// (`fpga/verify/model/README.md`, "Port values of each clock"):
//   vvp tb_port_rules.vvp +lines=FILE
// FILE is written by port_rules_edit.py: one line per clock, the clock number and 18 signals in
// binary. The inputs of a line change at the time 8 * n and the rising edge that samples them comes
// at 8 * n + 4 (ns), n = the clock number of the line (the time that the checkers print). The file
// must be read to its end: a missing file, a read that stops before the end, a clock number that
// does not count up from 0 and a file with no line print BAD, so a check that ran on nothing never
// passes. Last line:
// `RESULT writer=<errors of port_rules> xy=<errors of owned_ring_rule> host=<the same> lines=<clock lines read>`.
`timescale 1ns/1ps
module tb_port_rules;
    reg  clk = 0;
    integer file, got, lines, clock;
    reg        start, drop, finish, busy, ended;
    reg [3:0]  ring;
    reg [4:0]  mode;
    reg [49:0] extent;
    reg        xy_want, xy_done, host_want, host_done, we;
    reg [1:0]  xy_kind, host_kind;
    reg [56:0] xy_record, host_record;
    reg [15:0] addr;
    wire [31:0] errors_writer, errors_xy, errors_host;
    reg  [8*256-1:0] path;

    port_rules rules (.clk(clk), .rst(1'b0), .start(start), .drop(drop), .finish(finish), .ring(ring), .mode(mode),
                      .busy(busy), .ended(ended), .extent(extent), .errors(errors_writer));
    owned_ring_rule own_xy (.clk(clk), .rst(1'b0), .want(xy_want), .kind(xy_kind), .done(xy_done), .record(xy_record),
                            .start(start), .we(we), .addr(addr), .errors(errors_xy));
    owned_ring_rule own_host (.clk(clk), .rst(1'b0), .want(host_want), .kind(host_kind), .done(host_done), .record(host_record),
                              .start(start), .we(we), .addr(addr), .errors(errors_host));

    task read_line;
        got = $fscanf(file, "%d %b %b %b %b %b %b %b %b %b %b %b %b %b %b %b %b %b %b",
                      clock, start, drop, finish, ring, mode, busy, ended, extent,
                      xy_want, xy_kind, xy_done, xy_record, host_want, host_kind, host_done, host_record, we, addr);
    endtask

    initial begin
        file = 0;
        if ($value$plusargs("lines=%s", path)) file = $fopen(path, "r");
        if (file == 0) begin
            $display("BAD no file"); $finish;
        end
        lines = 0;
        read_line;
        while (got == 19) begin
            if (clock != lines) $display("BAD clock %0d in line %0d", clock, lines);
            #4 clk = 1;
            #4 clk = 0;
            lines = lines + 1;
            read_line;
        end
        if (got > 0 || !$feof(file)) $display("BAD line %0d is not complete (fscanf returned %0d)", lines, got);
        if (lines == 0) $display("BAD no line");
        #1 $display("RESULT writer=%0d xy=%0d host=%0d lines=%0d", errors_writer, errors_xy, errors_host, lines);
        $finish;
    end
endmodule
