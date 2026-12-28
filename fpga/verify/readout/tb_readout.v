// readout block (take port, window placement, `ready`, FIFO words) with the real store, against the
// host reader of the record model (docs/47 section 7). Steps of bench.txt (made by
// ../model/readers.py), numbers are hexadecimal:
//   clock CMD SETTINGS DONE RECORD WANT KIND EMPTY HELD
//                       one clock with these inputs. After its edge: `want`, `kind` (if `want` is 1), with EMPTY = 1 no FIFO word
//                       and `ready` 0; from then on the read rows show the record HELD (the bits outside HELD_MASK are `ready`)
//   idle CLOCKS EMPTY   nothing happens: `want` and `kind` as before; with EMPTY = 1 no FIFO word and `ready` 0 in each clock
//   ready LIMIT         `ready` rises within LIMIT clocks; no word is read before
//   words ...           ../model/fifo_reader.vh
// Settings and record hold random values in each clock in which the block has no reason to look at
// them. In every clock:
//   - `want` and `kind` stay as the last step has left them, also while the words are read
//   - the read rows show the held record, their unused bits are 0
//   - no store read while `want` is 0, or before the grant of the request
//   - `ready` rises only in the clock after a `record_ready` pulse, which lasts one clock; it falls with a command and only then.
//     When the pulse comes is not a rule of the clock: LIMIT bounds it above, the BURST of the words that follow below
`timescale 1ns/1ps
module tb_readout;
  `include "ports.vh"
  `define HOST_READER
  `include "reader_bench.vh"
  `include "fifo_reader.vh"
  reg [`COMMANDS_W-1:0] cmd = 0; reg [`SETTINGS_W-1:0] settings = 0; reg done = 0; reg [`RECORD_W-1:0] record = 0;
  wire want, record_ready; wire [1:0] kind; wire [`STATUS_W-1:0] status;
  readout dut(.clk(clk), .rst(rst), .cmd(cmd), .settings(settings), .status(status), .record_ready(record_ready),
    .take__want(want), .take__kind(kind), .take__done(done), .take__record(record),
    .fifo__valid(fifo_valid), .fifo__data(fifo_data), .fifo__pop(fifo_pop),
    .rd__valid(rd_valid), .rd__ready(rd_ready), .rd__addr(rd_addr), .rd__rvalid(rd_rvalid), .rd__rdata(rd_rdata));
  wire ready = status[`READY_BIT];
  wire ends = cmd[`BIT_RELEASE] | cmd[`BIT_ARM] | cmd[`BIT_RUN_HOLD] | cmd[`BIT_TAKE];     // the ring goes back

  // rules of every clock
  reg [`STATUS_W-1:0] held = 0;
  reg granted = 0;                              // the request has its record
  reg want_now = 0; reg [1:0] kind_now = 0;     // the ownership of the ring after the last step
  reg ready_due = 0, pulse_before = 0;          // what `ready` must be in this clock; `record_ready` in the clock before
  always @(negedge clk) begin
    if (want !== want_now) fail("want", want, want_now);
    if (want_now && kind !== kind_now) fail("kind", kind, kind_now);
    if ((status & `HELD_MASK) !== held) fail("held", status & `HELD_MASK, held);
    if (rd_valid !== 0 && !(want === 1 && granted)) fail("store read", rd_valid, 0);
    if (ready !== ready_due) fail("ready", ready, ready_due);
    if (record_ready !== 0 && (record_ready !== 1 || ready !== 0 || pulse_before)) fail("record_ready", record_ready, 0);
    ready_due = (ready === 1 || record_ready === 1) && !ends && !cmd[`BIT_REWINDOW];
    pulse_before = record_ready === 1;
    granted = !ends && (granted || done && want === 1);
  end

  task noise;
    begin settings = {$random, $random}; record = {$random, $random}; end
  endtask

  // the outputs of one clock; `good` stays 1 if all are right
  reg good, empty, next_want; reg [1:0] next_kind;
  task outputs;
    begin
      if (want !== next_want) begin good = 0; fail("want", want, next_want); end
      if (next_want && kind !== next_kind) begin good = 0; fail("kind", kind, next_kind); end
      if (empty && {ready, fifo_valid} !== 2'b00) begin good = 0; fail("empty", {ready, fifo_valid}, 0); end
    end
  endtask

  reg [31:0] clocks; reg [`STATUS_W-1:0] next_held;
  initial begin
    open_bench;
    next_step;
    while (op != "end") begin
      good = 1;
      case (op)
        "row": ;
        "clock": begin
          got = $fscanf(file, "%h %h %h %h %h %h %h %h", cmd, settings, done, record, next_want, next_kind, empty, next_held); expect_fields(8);
          tick;
          cmd = 0; done = 0; noise; held = next_held; want_now = next_want; kind_now = next_kind;
          outputs;
          if (good) ok = ok + 1;
        end
        "idle": begin
          got = $fscanf(file, "%h %h", clocks, empty); expect_fields(2);
          repeat (clocks) begin tick; noise; outputs; end
          if (good) ok = ok + 1;
        end
        "ready": begin
          got = $fscanf(file, "%h", clocks); expect_fields(1);
          while (ready !== 1 && clocks != 0) begin tick; noise; clocks = clocks - 1; end
          check("no ready", ready, 1);
        end
        "words": read_words;
        default: unknown_step;
      endcase
      next_step;
    end
    finish_bench;
  end
endmodule
