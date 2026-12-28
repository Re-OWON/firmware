// Slot manager and segment table (docs/47 sections 4 to 6), the race rows: the two blocks with a small writer in front, for
// what the vectors of the record model hardly reach. The expected values come from the rules of docs/47, not from the model.
// The port values of each clock against the model are the benches of fpga/verify/model/tb_replay.v (slot_manager.v and
// segment_table.v alone: verify.sh, variants main and table).
//   row "take, finish, restart"   2 layouts x 2 readers x 9 x 9 orders of take and restart around a FINISH, 4 checks each
//   row "overwritten newest"      3 clocks of the request x 4 checks
//   row "segment time"            21 checks
//   port rules                    1 check
`timescale 1ns/1ps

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

  // a second table for the row "segment time": segment 1 of a sequence of 2
  reg time_event = 0; reg [3:0] time_ring = 0; wire [39:0] long_time;
  segment_table long_segments(.clk(clk), .rst(1'b0), .access__rd_ring(4'd0), .progress__busy(1'b1), .progress__live(1'b1),
    .progress__ended(1'b0), .progress__extent(50'd0), .progress__event(time_event), .finish(1'b0), .ring(time_ring),
    .seg_sel(4'd1), .seg_count(5'd2), .seg_time(long_time));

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
      // the first CHOOSE that answers a request which has missed the finish. docs/47 section 4: every clock that is not an APPLY
      // is a CHOOSE, and it knows the answer to NEXT from the clock before, but not from the clock of a START. Section 5.1,
      // "Both readers wait for a record": the FINISH is applied in F, so `fresh` is 1 from F + 1 and F + 2 can answer. With two
      // rings F + 1 takes the START of the next record, F + 2 is its APPLY, F + 3 has no answer and F + 4 can answer
      choose_at = n == 1 ? 4 : take_at <= 2 ? 2 : take_at;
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
  // had. Rule (section 4, START): `fresh` is cleared, so the host waits for the next record and never gets the older ring, also
  // if it asks `ask_at` clocks after the `finish` before that START, which is 2 clocks after the `finish`
  task overwritten_newest(input integer ask_at);
    begin
      n = 1; r = 0; take_at = ask_at; restart_at = 0;
      arm; want[0] = 1; finish_record;
      old_ring = ring;
      check(grants == 1 && busy, "newest first take");
      clear; end_record = 1; tick; end_record = 0;
      for (i = 0; i < 10 && !finish; i = i + 1) tick;
      repeat (ask_at) tick;
      want[1] = 1; repeat (8) tick;
      check(finishes == 1 && grants == 0 && busy && ring == old_ring, "newest overwritten");
      clear; repeat (10) tick;
      check(grants == 0, "newest gone");
      old = number;
      finish_record;
      check(grants == 1 && granted == {old_ring, n, old}, "newest next record");
    end
  endtask

  // Row "segment time": the times that need bits 19 to 39, which no vector reaches (2^19 clocks are 4 ms). The counter is set to
  // one below 2^b (its register has the name of the write data of the table in the emitted file), so the clock before the event carries through all bits below b
  task segment_times;
    for (i = 19; i < 40; i = i + 1) begin
      time_ring = 0; time_event = 1; tick; time_event = 0;
      long_segments.time_wr__data = (40'd1 << i) - 1; tick;
      time_ring = 1; time_event = 1; tick; time_event = 0;
      tick;
      check(long_time === 40'd1 << i, "segment time");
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
    overwritten_newest(2); overwritten_newest(3); overwritten_newest(4);
    segment_times;
    check(rule_errors === 0, "port rules");
    finished = 1;
  end
endmodule

module tb_slot_manager;
  reg clk = 0;
  always #4 clk = ~clk;
  wire finished;
  wire [31:0] ok, bad;
  rows written(.clk(clk), .finished(finished), .ok(ok), .bad(bad));

  initial begin
    #1 wait (finished);
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #8000000 $display("TIMEOUT"); $finish; end
endmodule
