// Common part of the benches of a record reader (tb_prefetch.v, tb_readout.v, tb_xy.v), included in
// the module: clock, the real `store` filled through its write port, checks, and the reading of
// bench.txt (model/readers.py: the files image.hex and bench.txt of the directory DIR, +dir=DIR).
// The bench drives at 1 ns after the rising edge (`tick`) and looks at the rules of every clock at
// the falling edge. The other reader of the store asks at random, so `ready` alone never means this
// reader's word, and `rdata` holds foreign words. The write port is busy during the rows as well:
// at random it writes words of the image again, so a read that a write disturbs shows. The contents
// stay the same: how old the data of a read is does not show here. HOST_READER is defined: the
// block under test has the store port of the host, else that of XY.
  reg clk = 0, rst = 0;
  always #4 clk = ~clk;
  reg we = 0, wide = 0; reg [15:0] waddr = 0; reg [31:0] wdata = 0;
  wire rd_valid, rd_ready, rd_rvalid; wire [15:0] rd_addr; wire [31:0] rd_rdata;
  reg other_valid = 0; reg [15:0] other_addr = 0; wire other_ready, other_rvalid; wire [31:0] other_rdata;
  store memory(.clk(clk), .rst(rst), .wr__we(we), .wr__wide(wide), .wr__addr(waddr), .wr__data(wdata),
`ifdef HOST_READER
    .rd_host__valid(rd_valid), .rd_host__ready(rd_ready), .rd_host__addr(rd_addr), .rd_host__rvalid(rd_rvalid), .rd_host__rdata(rd_rdata),
    .rd_xy__valid(other_valid), .rd_xy__ready(other_ready), .rd_xy__addr(other_addr), .rd_xy__rvalid(other_rvalid), .rd_xy__rdata(other_rdata));
`else
    .rd_xy__valid(rd_valid), .rd_xy__ready(rd_ready), .rd_xy__addr(rd_addr), .rd_xy__rvalid(rd_rvalid), .rd_xy__rdata(rd_rdata),
    .rd_host__valid(other_valid), .rd_host__ready(other_ready), .rd_host__addr(other_addr), .rd_host__rvalid(other_rvalid), .rd_host__rdata(other_rdata));
`endif

  integer ok = 0, bad = 0, file, got, k;
  reg [8*32-1:0] row = "power_up", shown_row = 0; reg [8*24-1:0] shown_what = 0;
  reg [8*8-1:0] op; reg [8*256-1:0] dir;
  reg [31:0] image [0:16383];
  reg writes = 0; reg [15:0] target;            // writes = 1: the image is in the store, `tick` writes parts of it again

  // one failure: every one counts, a repetition of the last one in the same row is not printed
  task fail(input [8*24-1:0] what, input [63:0] value, input [63:0] expected);
    begin
      bad = bad + 1;
      if (what != shown_what || row != shown_row) $display("BAD %0s row %0s: %h, expected %h (%0t)", what, row, value, expected, $time);
      shown_what = what; shown_row = row;
    end
  endtask
  // one check: unknown bits (x) are a failure
  task check(input [8*24-1:0] what, input [63:0] value, input [63:0] expected);
    if (value === expected) ok = ok + 1; else fail(what, value, expected);
  endtask

  task tick;
    begin
      @(posedge clk); #1 other_valid = $random; other_addr = $random;
      if (writes) begin
        we = $random; wide = $random; target = $random;
        if (wide) target[1] = 0;                // a PEAK element is a whole store word
        target[0] = 0; waddr = target;
        wdata = wide ? image[target[15:2]] : {16'hdead, target[1] ? image[target[15:2]][31:16] : image[target[15:2]][15:0]};
      end
    end
  endtask

  task open_bench;
    begin
      file = 0;
      if ($value$plusargs("dir=%s", dir)) file = $fopen({dir, "/bench.txt"}, "r");
      if (file == 0) begin $display("BAD no bench.txt"); $finish; end
      $readmemh({dir, "/image.hex"}, image);
      // half of the words as PEAK elements (4 bytes at once), half as two elements of 2 bytes
      for (k = 0; k < 16384; k = k + 1)
        if (k[5]) begin tick; we = 1; wide = 1; waddr = 4 * k; wdata = image[k]; end
        else begin
          tick; we = 1; wide = 0; waddr = 4 * k; wdata = {16'hdead, image[k][15:0]};
          tick; waddr = 4 * k + 2; wdata = {16'hdead, image[k][31:16]};
        end
      tick; we = 0;
      repeat (4) tick;
      writes = 1;
    end
  endtask

  // op = the next word of bench.txt; the end of the file without `end` is a failure
  task next_step;
    begin
      got = $fscanf(file, "%s", op);
      expect_fields(1);
      if (got != 1) op = "end";
      if (op == "row") begin got = $fscanf(file, "%s", row); expect_fields(1); end
    end
  endtask

  // `got` = the values that the last $fscanf has read. A step that is not complete is a fault of
  // bench.txt, not of the block
  task expect_fields(input integer count);
    if (got != count) begin
      bad = bad + 1; $display("BAD bench.txt: row %0s, step %0s: %0d values, expected %0d", row, op, got, count);
    end
  endtask
  task unknown_step;
    begin bad = bad + 1; $display("BAD bench.txt: row %0s: no step %0s", row, op); end
  endtask

  task finish_bench;
    begin $display("RESULT ok=%0d bad=%0d", ok, bad); $finish; end
  endtask
