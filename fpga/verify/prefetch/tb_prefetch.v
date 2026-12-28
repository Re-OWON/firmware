// prefetch block (window position -> FIFO words) with the real store, against the host reader of
// the record model (docs/47 section 7.3). Steps of bench.txt (made by ../model/readers.py), numbers
// are hexadecimal:
//   window LOW N RING FMT FIRST ZIP_M1   `run` is 0 for LOW clocks, then 1 with this window. The inputs hold random values
//                                        until the block may look at them: 2 clocks before `run` rises, `first` 1 clock.
//                                        LOW = 1: the window that is there already
//   idle CLOCKS                          no word is read
//   full LIMIT                           no word is read for LIMIT clocks; then the FIFO holds 1000 to 1024 words
//   words ...                            ../model/fifo_reader.vh
// In every clock: level 0 and no word from the clock after `run` falls until it rises; never more
// than 1024 words.
`timescale 1ns/1ps
module tb_prefetch;
  `define HOST_READER
  `include "reader_bench.vh"
  `include "fifo_reader.vh"
  reg run = 0; reg [2:0] n = 0; reg [3:0] ring = 0; reg [1:0] fmt = 0; reg [15:0] first = 0, zip_m1 = 0; wire [10:0] level;
  prefetch dut(.clk(clk), .rst(rst), .run(run), .n(n), .ring(ring), .fmt(fmt), .first(first), .zip_m1(zip_m1), .level(level),
    .fifo__valid(fifo_valid), .fifo__data(fifo_data), .fifo__pop(fifo_pop),
    .rd__valid(rd_valid), .rd__ready(rd_ready), .rd__addr(rd_addr), .rd__rvalid(rd_rvalid), .rd__rdata(rd_rdata));

  reg ran = 1;                                  // `run` in the clock before
  always @(negedge clk) begin
    if (!run && !ran && {level, fifo_valid} !== 12'd0) fail("empty", {level, fifo_valid}, 0);
    if (!(level <= 1024)) fail("level", level, 1024);
    ran = run;
  end

  reg [31:0] clocks; reg [15:0] low, next_n, next_ring, next_fmt, next_first, next_zip; integer c;
  initial begin
    open_bench;
    next_step;
    while (op != "end") begin
      case (op)
        "row": ;
        "window": begin
          got = $fscanf(file, "%h %h %h %h %h %h", low, next_n, next_ring, next_fmt, next_first, next_zip); expect_fields(6);
          for (c = 0; c < low; c = c + 1) begin
            run = 0;
            if (low > 1) begin
              if (c + 2 >= low) begin n = next_n; ring = next_ring; fmt = next_fmt; zip_m1 = next_zip; end
              else begin n = $random; ring = $random; fmt = $random; zip_m1 = $random; end
              if (c + 1 >= low) first = next_first; else first = $random;
            end
            tick;
          end
          run = 1; #1;
          check("empty", {level, fifo_valid}, 0);
        end
        "idle": begin got = $fscanf(file, "%h", clocks); expect_fields(1); repeat (clocks) tick; end
        "full": begin
          got = $fscanf(file, "%h", clocks); expect_fields(1); repeat (clocks) tick;
          check("full", level >= 1000 && level <= 1024, 1);
        end
        "words": read_words;
        default: unknown_step;
      endcase
      next_step;
    end
    finish_bench;
  end
endmodule
