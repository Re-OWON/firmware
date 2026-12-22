// Slot manager and segment table (docs/47). Two parts:
//   replay  one instance per vector file of the record model: drives the inputs of each clock and compares every output of
//           both blocks in this clock (columns: verify.sh). A file starts with the power-up state, so each has its own blocks.
//           BAD vectors <output>: printed for the first clock of a file that differs; all differences are counted
//   rows    the two blocks with a small writer in front, for what the vectors hardly reach. The expected values come from
//           the rules of docs/47, not from the model
`timescale 1ns/1ps
`include "vectors.vh"

module replay #(parameter FILE = 0) (input clk, output reg finished, output integer ok, output integer bad);
  reg run, stop_req, restart, single_sweep, xy_want, host_want, busy, live, ended, event_;
  reg [4:0] mode; reg [3:0] seg_sel; reg [1:0] xy_kind, host_kind; reg [49:0] extent;
  // expected outputs, z = not defined in this clock
  reg start_x, drop_x, finish_x, stop_x, xy_done_x, host_done_x, stopped_x, done_any_x, record_done_x;
  reg [3:0] ring_x, rd_ring_x; reg [4:0] mode_x, seg_count_x; reg [49:0] rd_extent_x; reg [56:0] xy_record_x, host_record_x;
  reg [39:0] seg_time_x;
  wire start, drop, finish, stop, xy_done, host_done, stopped, done_any, record_done;
  wire [3:0] ring, rd_ring; wire [4:0] mode_w, seg_count; wire [49:0] rd_extent; wire [56:0] xy_record, host_record;
  wire [39:0] seg_time;
  wire [49:0] rd_extent_in = known(rd_extent_x); wire [3:0] rd_ring_in = known(rd_ring_x), ring_in = known(ring_x);
  // the inputs that another part drives come from the file, too, so a fault in one block does not reach the other
  slot_manager manager(.clk(clk), .rst(1'b0), .run(run), .stop_req(stop_req), .restart(restart), .mode(mode),
    .single_sweep(single_sweep), .seg_sel(seg_sel), .take_xy__want(xy_want), .take_xy__kind(xy_kind),
    .take_host__want(host_want), .take_host__kind(host_kind), .progress__busy(busy), .progress__live(live),
    .progress__ended(ended), .progress__extent(extent), .progress__event(event_), .table__rd_extent(rd_extent_in),
    .take_xy__done(xy_done), .take_xy__record(xy_record), .take_host__done(host_done), .take_host__record(host_record),
    .writer__start(start), .writer__drop(drop), .writer__finish(finish), .writer__stop(stop), .writer__ring(ring),
    .writer__mode(mode_w), .table__rd_ring(rd_ring), .stopped(stopped), .done_any(done_any),
    .seg_count(seg_count), .record_done(record_done));
  segment_table segments(.clk(clk), .rst(1'b0), .access__rd_ring(rd_ring_in),
    .access__rd_extent(rd_extent), .progress__busy(busy), .progress__live(live), .progress__ended(ended),
    .progress__extent(extent), .progress__event(event_), .finish(finish_x), .ring(ring_in), .seg_sel(seg_sel),
    .seg_count(seg_count_x), .seg_time(seg_time));

  // undefined digits as 1
  function [49:0] known(input [49:0] value);
    integer i;
    for (i = 0; i < 50; i = i + 1) known[i] = value[i] !== 1'b0;
  endfunction

  reg shown;                                    // a clock with a difference has been printed
  reg differs;
  integer file, clock;
  task compare(input [8*11-1:0] name, input [56:0] expected, input [56:0] got);
    casez (expected)                            // z in `expected` fits any value, x in `got` only that
      got: ok = ok + 1;
      default: begin
        bad = bad + 1; differs = 1;
        if (!shown) $display("BAD vectors %0s: file %0d clock %0d expected %h got %h", name, FILE, clock, expected, got);
      end
    endcase
  endtask

  reg [8*256-1:0] path;
  initial begin
    ok = 0; bad = 0; shown = 0; finished = 0;
    $sformat(path, "%0s/%0d.vec", `VECTORS, FILE);
    file = $fopen(path, "r");
    if (file == 0) begin $display("BAD vectors open: %0s", path); bad = 1; end
    else while ($fscanf(file, "%d %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h %h",
        clock, run, stop_req, restart, mode, single_sweep, seg_sel, xy_want, xy_kind, host_want, host_kind, busy, live, ended,
        extent, event_, start_x, drop_x, finish_x, stop_x, ring_x, mode_x, rd_ring_x, rd_extent_x, xy_done_x, xy_record_x,
        host_done_x, host_record_x, stopped_x, done_any_x, seg_count_x, record_done_x, seg_time_x) == 33) begin
      #2 differs = 0;
      compare("start", start_x, start); compare("drop", drop_x, drop); compare("finish", finish_x, finish);
      compare("stop", stop_x, stop); compare("ring", ring_x, ring); compare("mode", mode_x, mode_w);
      compare("rd_ring", rd_ring_x, rd_ring); compare("rd_extent", rd_extent_x, rd_extent);
      compare("xy_done", xy_done_x, xy_done); compare("xy_record", xy_record_x, xy_record);
      compare("host_done", host_done_x, host_done); compare("host_record", host_record_x, host_record);
      compare("stopped", stopped_x, stopped); compare("done_any", done_any_x, done_any);
      compare("seg_count", seg_count_x, seg_count); compare("record_done", record_done_x, record_done);
      compare("seg_time", seg_time_x, seg_time);
      shown = shown | differs;
      @(posedge clk); #1;
    end
    finished = 1;
  end
endmodule

module rows(input clk, output reg finished, output integer ok, output integer bad);
  reg restart = 0, end_record = 0; reg [2:0] n = 1; reg [1:0] want = 0;       // want[0] = XY, want[1] = host; both NEXT
  wire start, drop, finish, stop, stopped, done_any, record_done; wire [1:0] done;
  wire [3:0] ring, rd_ring; wire [4:0] mode, seg_count; wire [49:0] rd_extent; wire [56:0] record, record_h; wire [39:0] seg_time;
  // the writer: a record has an element at once and ends when the row says so. Its information is its number
  reg busy = 0, ended = 0; reg [49:0] number = 0;
  always @(posedge clk)
    if (drop | finish) begin busy <= 0; ended <= 0; end
    else if (start) begin busy <= 1; number <= number + 1; end
    else if (busy & end_record) ended <= 1;
  slot_manager manager(.clk(clk), .rst(1'b0), .run(1'b1), .stop_req(1'b0), .restart(restart), .mode({2'b00, n}),
    .single_sweep(1'b0), .seg_sel(4'd0), .take_xy__want(want[0]), .take_xy__kind(2'd0), .take_host__want(want[1]),
    .take_host__kind(2'd0), .progress__busy(busy), .progress__live(busy & ~ended), .progress__ended(ended),
    .progress__extent(number), .progress__event(1'b0), .table__rd_extent(rd_extent), .take_xy__done(done[0]),
    .take_xy__record(record), .take_host__done(done[1]), .take_host__record(record_h), .writer__start(start),
    .writer__drop(drop), .writer__finish(finish), .writer__stop(stop), .writer__ring(ring), .writer__mode(mode),
    .table__rd_ring(rd_ring), .stopped(stopped), .done_any(done_any), .seg_count(seg_count),
    .record_done(record_done));
  segment_table segments(.clk(clk), .rst(1'b0), .access__rd_ring(rd_ring), .access__rd_extent(rd_extent),
    .progress__busy(busy), .progress__live(busy & ~ended), .progress__ended(ended), .progress__extent(number),
    .progress__event(1'b0), .finish(finish), .ring(ring), .seg_sel(4'd0), .seg_count(seg_count), .seg_time(seg_time));
  wire [31:0] rule_errors;
  port_rules rules(.clk(clk), .rst(1'b0), .start(start), .drop(drop), .finish(finish), .ring(ring), .mode(mode), .busy(busy),
    .ended(ended), .extent(number), .errors(rule_errors));

  integer i, r, take_at, restart_at;            // r = the reader of the row, clocks from `finish` to its events
  task check(input good, input [8*32-1:0] name);
    if (good) ok = ok + 1;
    else begin
      bad = bad + 1;
      $display("BAD %0s: n %0d reader %0d take %0d restart %0d", name, n, r, take_at, restart_at);
    end
  endtask

  // one clock with the inputs as they are; counts what the outputs show in it
  integer clock, finishes, finish_at, drops, drop_at, meets, grants; reg [56:0] granted;
  task tick;
    begin
      #2;
      if (finish) begin finishes = finishes + 1; finish_at = clock; end
      if (drop) begin drops = drops + 1; drop_at = clock; end
      if (start + drop + finish > 1) meets = meets + 1;
      if (done != 0) begin grants = grants + 1; granted = done[0] ? record : record_h; end
      clock = clock + 1;
      @(posedge clk); #1;
    end
  endtask
  task clear; begin clock = 0; finishes = 0; drops = 0; meets = 0; grants = 0; end endtask

  // an arm with no reader; returns with a record in flight
  task arm;
    begin
      want = 0; end_record = 0; tick; tick; tick;
      restart = 1; tick; restart = 0; tick; tick;
      for (i = 0; i < 20 && !busy; i = i + 1) tick;
      tick; clear;
    end
  endtask
  // end the record in flight and give the manager 8 clocks
  task finish_record; begin clear; end_record = 1; tick; end_record = 0; repeat (8) tick; end endtask

  // Row "take, finish, restart": `finish` is due in clock F; want rises in F + take_at, the restart comes in F + restart_at,
  // each from -4 to 4. Rules (section 4): a restart up to the clock before F suppresses the finish; a waiting reader gets
  // the record with the finish; a later one gets it while its `fresh` is set, which a restart clears for the next clock;
  // a request that is not answered waits for the next record
  localparam F = 9;
  integer choose_at; reg due, given; reg [49:0] old; reg [3:0] old_ring;
  task take_finish_restart;
    begin
      arm; old = number; old_ring = ring;
      while (clock < F + 14) begin
        end_record = clock == F - 2;            // `ended` in F - 1, the CHOOSE
        restart = clock == F + restart_at;
        want[r] = clock >= F + take_at;
        tick;
      end
      due = restart_at >= 0;
      // the first CHOOSE that sees a request which has missed the finish. With two rings a START is chosen in F + 1
      choose_at = take_at <= 1 ? 1 : n == 1 && take_at == 2 ? 3 : take_at;
      given = due && (take_at <= -1 || restart_at >= choose_at);
      check(finishes == due && (!due || finish_at == F), "race finish");
      check(drops == 1 && drop_at == F + restart_at + 1 && meets == 0, "race drop");
      check(grants == given && (!given || granted == {old_ring, n, old}), "race take");
      if (given)                                // the ring stays the reader's: never written, the deep layout waits
        check(n == 1 ? busy && ring != old_ring : !busy, "race claimed ring");
      else begin
        old = number; old_ring = ring;
        finish_record;
        check(grants == 1 && granted == {old_ring, n, old}, "race next record");
      end
    end
  endtask

  // Row "overwritten newest": XY keeps the older ring, so the next record goes over the newest one, which the host has not
  // had. Rule (section 4, START): `fresh` is cleared, so the host waits for the next record and never gets the older ring
  task overwritten_newest;
    begin
      n = 1; r = 0; take_at = 0; restart_at = 0;
      arm; want[0] = 1; finish_record;
      old_ring = ring;
      check(grants == 1 && busy, "newest first take");
      finish_record;
      check(finishes == 1 && grants == 0 && busy && ring == old_ring, "newest overwritten");
      clear; want[1] = 1; repeat (10) tick;
      check(grants == 0, "newest gone");
      old = number;
      finish_record;
      check(grants == 1 && granted == {old_ring, n, old}, "newest next record");
    end
  endtask

  initial begin
    ok = 0; bad = 0; finished = 0; r = 0; take_at = 0; restart_at = 0; clear;
    @(posedge clk); #1;
    for (n = 0; n < 2; n = n + 1)
      for (r = 0; r < 2; r = r + 1)
        for (take_at = -4; take_at <= 4; take_at = take_at + 1)
          for (restart_at = -4; restart_at <= 4; restart_at = restart_at + 1)
            take_finish_restart;
    overwritten_newest;
    check(rule_errors === 0, "port rules");
    finished = 1;
  end
endmodule

module tb_slot_manager;
  reg clk = 0;
  always #4 clk = ~clk;
  wire [`FILES:0] finished;                     // the last one = the rows
  wire [32*(`FILES + 1)-1:0] ok, bad;
  genvar g;
  generate for (g = 0; g < `FILES; g = g + 1) begin : files
    replay #(.FILE(g)) player(.clk(clk), .finished(finished[g]), .ok(ok[32*g +: 32]), .bad(bad[32*g +: 32]));
  end endgenerate
  rows written(.clk(clk), .finished(finished[`FILES]), .ok(ok[32*`FILES +: 32]), .bad(bad[32*`FILES +: 32]));

  integer i, ok_sum, bad_sum;
  initial begin
    #1 wait (&finished);
    ok_sum = 0; bad_sum = 0;
    for (i = 0; i <= `FILES; i = i + 1) begin ok_sum = ok_sum + ok[32*i +: 32]; bad_sum = bad_sum + bad[32*i +: 32]; end
    $display("RESULT ok=%0d bad=%0d", ok_sum, bad_sum);
    $finish;
  end
  initial begin #8000000 $display("TIMEOUT"); $finish; end
endmodule
