// Port rules of the record writer and its manager (docs/47-record-contract.md, section 4.2), as a
// checker.
//
// One module with the ports of WriterControl and RecordProgress, plain Verilog-2001. It only
// watches: it drives nothing in the design. `errors` counts every clock in which a rule is broken
// (one count per rule and clock). The name of each rule and the time of its first break are printed
// once per rule.
//
// Rules:
//   strobes  `start`, `drop` and `finish` are never 1 in the same clock.
//   start    `start` only while `busy` = 0.
//   finish   `finish` only while `ended` = 1.
//   extent   `extent` is the same in every clock of `ended`, the clock of `finish` or `drop` included.
//   ring     `ring` and `mode` change only in the clock after `start`: they stay from there until the clock after the
//            next `start`.
// A digit x in a signal is a value like any other (the comparison is `!==`); an input that is x in
// one clock and defined in the next counts as a change. `start`, `drop`, `finish`, `busy` and
// `ended` count only when they are 1.
//
// Use. The replay bench (verify/model/tb_replay.v) and the slot manager bench each instantiate it
// once, next to the block under test, on the signals that connect the manager and the writer. The
// bench clock is the block's clock; `errors` is read at the end of a run, or of a row, and must not
// have grown (the bench reports a failure otherwise). While `rst` = 1 nothing is checked, and the
// next clock counts as the first one: a bench that resets the block between two rows gives the same
// reset here.
//
// The inputs are sampled at the rising edge of `clk`, as the register of a part would take them, so
// a bench must drive them away from the edge. Widths: ring RING_BITS = 4, mode RecordMode = 5 (n 3,
// sequence 1, roll 1), extent RecordExtent = 50, as fpga/hds307s/iface.py emits them.
`timescale 1ns/1ps
module port_rules (
    input  wire        clk,
    input  wire        rst,
    input  wire        start,
    input  wire        drop,
    input  wire        finish,
    input  wire [3:0]  ring,
    input  wire [4:0]  mode,
    input  wire        busy,
    input  wire        ended,
    input  wire [49:0] extent,
    output reg  [31:0] errors
);
    reg        have_before;                 // a clock before this one has been seen
    reg        start_before, ended_before;
    reg [3:0]  ring_before;
    reg [4:0]  mode_before;
    reg [49:0] extent_before;
    reg        said_strobes, said_start, said_finish, said_extent, said_ring;

    wire two_strobes = (start === 1'b1 && drop === 1'b1) || (start === 1'b1 && finish === 1'b1) || (drop === 1'b1 && finish === 1'b1);
    wire start_busy  = start === 1'b1 && busy === 1'b1;
    wire finish_idle = finish === 1'b1 && ended !== 1'b1;
    wire extent_move = have_before && ended_before === 1'b1 && ended === 1'b1 && extent !== extent_before;
    wire ring_move   = have_before && start_before !== 1'b1 && (ring !== ring_before || mode !== mode_before);

    initial begin
        errors = 0;
        have_before = 0; start_before = 0; ended_before = 0; ring_before = 0; mode_before = 0; extent_before = 0;
        said_strobes = 0; said_start = 0; said_finish = 0; said_extent = 0; said_ring = 0;
    end

    always @(posedge clk) if (rst) have_before <= 0; else begin
        errors <= errors + two_strobes + start_busy + finish_idle + extent_move + ring_move;
        if (two_strobes && !said_strobes) begin
            said_strobes <= 1; $display("port_rules: strobes: start, drop and finish are not exclusive at %0d ns", $time);
        end
        if (start_busy && !said_start) begin
            said_start <= 1; $display("port_rules: start: start while busy = 1 at %0d ns", $time);
        end
        if (finish_idle && !said_finish) begin
            said_finish <= 1; $display("port_rules: finish: finish while ended is not 1 at %0d ns", $time);
        end
        if (extent_move && !said_extent) begin
            said_extent <= 1; $display("port_rules: extent: extent changed while ended = 1 at %0d ns", $time);
        end
        if (ring_move && !said_ring) begin
            said_ring <= 1; $display("port_rules: ring: ring or mode changed without start in the clock before at %0d ns", $time);
        end
        have_before <= 1; start_before <= start; ended_before <= ended;
        ring_before <= ring; mode_before <= mode; extent_before <= extent;
    end
endmodule

// Rule of one reader of the record capture (docs/47 section 4.2, START): no `we` into a ring that a
// reader owns, unless the reader has it as LIVE of the record that is being written. One instance
// per reader, next to the three blocks connected.
//   own    the reader owns the ring from the clock after the `done` that answered its `want`, until the clock after `want`
//          falls: own = want & (own | done). `done` with `want` = 0 is void. The register holds the value of the clock before:
//          in the clock in which `want` falls the ring still counts as owned
//   live   the answer was a LIVE take (kind 2 at `done`); `start` (a new record) clears it. LIVE owns the record in flight,
//          which goes on writing its own ring, so its `we` are allowed
//   ring   the ring of the take: n and ring of `record` at `done` (ring number = addr >> (16 - n), the address in bytes)
// Error: `we` while own = 1, live = 0 and the address lies in the ring of the take. The count and
// the first message are those of port_rules (`errors`, one per clock). Sampled at the rising edge
// of `clk`, as port_rules is; nothing is checked while rst = 1.
module owned_ring_rule (
    input  wire        clk,
    input  wire        rst,
    input  wire        want,
    input  wire [1:0]  kind,
    input  wire        done,
    input  wire [56:0] record,      // RecordDesc: extent (50 bits), n (3), ring (4)
    input  wire        start,       // WriterControl.start
    input  wire        we,          // StoreWrite.we
    input  wire [15:0] addr,        // StoreWrite.addr
    output reg  [31:0] errors
);
    reg        own, live, said;
    reg [2:0]  take_n;
    reg [3:0]  take_ring;

    wire taken = want === 1'b1 && done === 1'b1;
    wire into_ring = (addr >> (16 - take_n)) === {12'b0, take_ring};
    wire broken = we === 1'b1 && own && !live && into_ring;

    initial begin
        errors = 0; own = 0; live = 0; said = 0; take_n = 0; take_ring = 0;
    end

    always @(posedge clk) if (rst) begin own <= 0; live <= 0; end else begin
        errors <= errors + broken;
        if (broken && !said) begin
            said <= 1; $display("port_rules: sequence_live_ring: store write into a ring that a reader owns at %0d ns", $time);
        end
        own <= want === 1'b1 && (own || done === 1'b1);
        if (start === 1'b1) live <= 0;
        if (taken) begin
            live <= kind === 2'd2; take_n <= record[52:50]; take_ring <= record[56:53];
        end
    end
endmodule
