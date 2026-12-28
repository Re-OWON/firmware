// xy block (take port, plane writes) with the real store, against the XY reader of the record model
// and the dot formula of docs/47 section 11. Steps of bench.txt (made by ../model/readers.py),
// numbers are hexadecimal:
//   clock TOGGLE SETTINGS DONE RECORD WANT KIND XY FRONT
//                          one clock with these inputs, TOGGLE = 1: `frame` changes its level. After its edge: `want`, `kind`
//                          (if `want` is 1), `xy` and `front`
//   idle CLOCKS            nothing happens: `want`, `kind`, `xy` and `front` as before
//   draw LIMIT PERIOD ROW*200
//                          comes in the clock after the grant. `want` falls within LIMIT clocks; meanwhile a frame toggle every
//                          PERIOD clocks (0 = none); the shown plane does not change. Then the plane that is not shown: bit b of
//                          ROW r = the bit at xy_addr 100 * r + b
// The bench keeps both planes as compose does. Before each draw all bits of the hidden one are
// unknown: each must be written. Settings and record hold random values in each clock in which the
// block has no reason to look at them. In every clock: no plane write and no store read while
// `want` is 0 or before the grant; xy_addr is at most 19999.
`timescale 1ns/1ps
module tb_xy;
  `include "ports.vh"
  `include "reader_bench.vh"
  reg frame = 0, done = 0; reg [`SETTINGS_W-1:0] settings = 0; reg [`RECORD_W-1:0] record = 0;
  wire want, xy, front, xy_we, xy_bit; wire [1:0] kind; wire [15:0] xy_addr;
  xy dut(.clk(clk), .rst(rst), .settings(settings),
    .take__want(want), .take__kind(kind), .take__done(done), .take__record(record),
    .plane__frame(frame), .plane__xy(xy), .plane__front(front), .plane__xy_we(xy_we), .plane__xy_addr(xy_addr),
    .plane__xy_bit(xy_bit),
    .rd__valid(rd_valid), .rd__ready(rd_ready), .rd__addr(rd_addr), .rd__rvalid(rd_rvalid), .rd__rdata(rd_rdata));

  reg plane [0:39999];                          // address {xy_addr, plane}
  reg granted = 0;                              // the request has its record
  always @(negedge clk) begin
    if (rd_valid !== 0 && !(want === 1 && granted)) fail("store read", rd_valid, 0);
    if (xy_we !== 0) begin
      if (!(want === 1 && granted)) fail("plane write", xy_we, 0);
      if ((xy_addr < 20000) === 1'b1) plane[{xy_addr, ~front}] = xy_bit; else fail("xy_addr", xy_addr, 19999);
    end
    granted = want === 1 && (granted || done);
  end

  task noise;
    begin settings = {$random, $random, $random, $random}; record = {$random, $random}; end
  endtask

  // the outputs of one clock; `good` stays 1 if all are right
  reg good, next_want, next_xy, next_front; reg [1:0] next_kind;
  task outputs;
    begin
      if (want !== next_want) begin good = 0; fail("want", want, next_want); end
      if (next_want && kind !== next_kind) begin good = 0; fail("kind", kind, next_kind); end
      if (xy !== next_xy) begin good = 0; fail("xy", xy, next_xy); end
      if (front !== next_front) begin good = 0; fail("front", front, next_front); end
    end
  endtask

  reg toggle; reg [31:0] clocks, period; integer waited, r, b, wrong; reg [99:0] dots, plane_row;
  initial begin
    open_bench;
    next_step;
    while (op != "end") begin
      good = 1;
      case (op)
        "row": ;
        "clock": begin
          got = $fscanf(file, "%h %h %h %h %h %h %h %h", toggle, settings, done, record, next_want, next_kind, next_xy, next_front);
          expect_fields(8);
          frame = frame ^ toggle;
          tick;
          done = 0; noise;
          outputs;
          if (good) ok = ok + 1;
        end
        "idle": begin
          got = $fscanf(file, "%h", clocks); expect_fields(1);
          repeat (clocks) begin tick; noise; outputs; end
          if (good) ok = ok + 1;
        end
        "draw": begin
          got = $fscanf(file, "%h %h", clocks, period); expect_fields(2);
          for (k = 0; k < 20000; k = k + 1) plane[2 * k + (1 - next_front)] = 1'bx;
          for (waited = 0; want !== 0 && waited < clocks; waited = waited + 1) begin
            if (period != 0 && waited % period == period - 1) frame = ~frame;
            tick; noise;
            if (want !== 0) outputs;            // `kind`, `xy` and `front` stay
          end
          check("no end", want, 0);
          // the clock in which `want` fell (nothing is checked there by the loop): the shown plane
          // is unchanged until the next frame toggle (xy.py new_frame), so `xy` and `front` are
          // still the values of the whole draw
          check("xy at finish", xy, next_xy);
          check("front at finish", front, next_front);
          next_want = 0; wrong = 0;
          for (r = 0; r < 200; r = r + 1) begin
            got = $fscanf(file, "%h", dots); expect_fields(1);
            for (b = 0; b < 100; b = b + 1) plane_row[b] = plane[2 * (100 * r + b) + (1 - next_front)];
            if (plane_row !== dots) wrong = wrong + 1;
          end
          check("plane", wrong, 0);             // the value of a failure = plane rows that differ
        end
        default: unknown_step;
      endcase
      next_step;
    end
    finish_bench;
  end
endmodule
