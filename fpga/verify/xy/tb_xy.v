// xy block tb (register rows 0xD0-0xD6 in docs/46 §4; y model as the display renderer's, docs/38): emitted `xy` + the
// recorder's `store`; the tb preloads the store (byte a = hb(a)), answers takes like the recorder (ack 1 clock later), toggles the
// compose frame and keeps its own copy of the 200 x 100 bit XY plane from the xy_we writes. After each pass (release)
// the WHOLE plane is compared with the model: plane cleared, then one dot per record element (start .. + length,
// wrapping in the slot / deep store), y = ((s + off) * scale >>> 10) + pos, no dot when a channel is outside -100..+99,
// dot at row 99 - y2, column (100 + y1) / 2. Rows: whole record (wrap, odd start / length), clip per channel,
// SINGLE / PEAK / one channel / empty record -> empty plane, deep record, scan -> kind FILLING, none -> no claim,
// xy_on = 0 -> no take, a host reader busy on the store during the pass changes no dot, take / release balance.
`timescale 1ns/1ps
module tb_xy;
  reg clk = 0, rst = 0;
  reg [99:0] settings = 0;
  reg ack = 0, none = 0, frame = 0, sslot = 1, none_cfg = 0; reg [100:0] info = 0;   // info[83] = deep record, [99:84] short (xy ignores it)
  reg [2:0] slog = 0; reg [3:0] sidx = 0; wire [3:0] ssel_xy;                       // segment geometry on the take
  reg swe = 0, swide = 1; reg [15:0] saddr = 0; reg [31:0] sdata = 0;
  reg hq = 0; reg [15:0] haddr = 0;              // host reader (store contention rows)
  wire xy, xy_we, xy_bit; wire [15:0] xy_addr;
  wire take, rel_o, mark, rq, rdy, rvl, hrdy, hrvl; wire [1:0] kind; wire [15:0] raddr; wire [31:0] rdata, hdata;
  xy dut(.clk(clk), .rst(rst), .slot__take(take), .slot__kind(kind), .slot__release(rel_o), .slot__mark(mark),
    .slot__ack(ack), .slot__none(none), .slot__slot(sslot), .slot__info(info), .slot__done(1'b0), .slot__done_slot(1'b0),
    .slot__done_record_no(16'd0), .slot__single_hold(1'b0), .slot__seg_sel(ssel_xy), .slot__seg_log2(slog),
    .slot__seg_idx(sidx), .slot__seg_time(40'd0), .rd__valid(rq), .rd__addr(raddr), .rd__ready(rdy), .rd__rvalid(rvl),
    .rd__rdata(rdata), .plane__frame(frame), .plane__xy(xy), .plane__xy_we(xy_we), .plane__xy_addr(xy_addr),
    .plane__xy_bit(xy_bit), .settings(settings));
  store sto(.clk(clk), .rst(rst),
    .wr__we(swe), .wr__addr(saddr), .wr__data(sdata), .wr__wide(swide),
    .rd_host__valid(hq), .rd_host__addr(haddr), .rd_host__ready(hrdy),
    .rd_host__rvalid(hrvl), .rd_host__rdata(hdata),
    .rd_xy__valid(rq), .rd_xy__addr(raddr), .rd_xy__ready(rdy), .rd_xy__rvalid(rvl), .rd_xy__rdata(rdata));
  always #4 clk = ~clk;

  `define XYON  settings[0]
  `define OFF1  settings[16:1]
  `define SC1   settings[32:17]
  `define POS1  settings[48:33]
  `define OFF2  settings[64:49]
  `define SC2   settings[80:65]
  `define POS2  settings[96:81]
  `define SCAN  settings[97]
  `define CHON  settings[99:98]

  integer ok = 0, bad = 0, i, n, takes = 0, rels = 0, nd, nb, t;
  integer of1, sc1, ps1, of2, sc2, ps2;
  reg [1:0] kind_last;
  function [7:0] hb(input [15:0] a); hb = a[7:0] * 8'd13 + a[15:8] * 8'd7 + 8'd5; endfunction
  function integer sx(input [7:0] v); sx = v[7] ? v - 256 : v; endfunction
  task setp(input integer a1, input integer b1, input integer c1, input integer a2, input integer b2, input integer c2);
    begin
      of1 = a1; sc1 = b1; ps1 = c1; of2 = a2; sc2 = b2; ps2 = c2;
      `OFF1 = a1; `SC1 = b1; `POS1 = c1; `OFF2 = a2; `SC2 = b2; `POS2 = c2;
    end
  endtask

  // recorder stand-in: ack one clock after a take, info / slot / none as configured; take / release counts
  always @(posedge clk) begin
    ack <= take; none <= take & none_cfg;
    if (take) begin takes = takes + 1; kind_last <= kind; end
    if (rel_o) rels = rels + 1;
  end

  reg pl [0:19999]; reg ple [0:19999];
  always @(posedge clk) if (xy_we) begin
    if (xy_addr < 20000) pl[xy_addr] <= xy_bit; else begin bad = bad + 1; $display("BAD xy addr %0d", xy_addr); end
  end

  // model: plane after one pass over elements start .. start + len - 1 (mod ring) at byte base sb
  task model(input integer start, input integer len, input integer sb, input integer ring, input draw);
    integer y1, y2, e, a, k;
    begin
      for (k = 0; k < 20000; k = k + 1) ple[k] = 0;
      nd = 0;
      if (draw) for (k = 0; k < len; k = k + 1) begin
        e = (start + k) % ring; a = sb + e * 2;
        y1 = (((sx(hb(a)) + of1) * sc1) >>> 10) + ps1;
        y2 = (((sx(hb(a + 1)) + of2) * sc2) >>> 10) + ps2;
        if (y1 >= -100 && y1 <= 99 && y2 >= -100 && y2 <= 99) begin
          if (ple[(99 - y2) * 100 + (100 + y1) / 2] == 0) nd = nd + 1;
          ple[(99 - y2) * 100 + (100 + y1) / 2] = 1;
        end
      end
    end
  endtask

  task check(input [8*8-1:0] tag);
    begin
      nb = 0;
      for (i = 0; i < 20000; i = i + 1) if (pl[i] !== ple[i]) begin
        nb = nb + 1; if (nb < 6) $display("BAD %0s xy row %0d col %0d got %b exp %b", tag, i / 100, i % 100, pl[i], ple[i]);
      end
      if (xy !== 1'b1) begin bad = bad + 1; $display("BAD %0s plane.xy %b", tag, xy); end
      if (nb == 0) ok = ok + 1; else bad = bad + 1;
      $display("INFO %0s dots %0d plane mismatches %0d", tag, nd, nb);
    end
  endtask

  // one frame toggle -> the pass ends with a release; then the plane is compared
  task pass(input [8*8-1:0] tag);
    integer r0, tk0;
    begin
      r0 = rels; tk0 = takes; t = 0;
      @(posedge clk) #1 frame = ~frame;
      while (rels == r0 && t < 400000) begin @(posedge clk); t = t + 1; end
      repeat (5) @(posedge clk);
      if (rels != r0 + 1 || takes != tk0 + 1) begin bad = bad + 1; $display("BAD %0s takes %0d releases %0d (one each)", tag, takes - tk0, rels - r0); end
      check(tag);
      $display("INFO %0s %0d clocks", tag, t);
    end
  endtask

  // a frame without a claim: no take (xy_on 0) or a take answered `none`: no release, the plane unchanged
  task noclaim(input [8*8-1:0] tag, input integer exp_takes);
    integer r0, tk0;
    begin
      r0 = rels; tk0 = takes;
      for (i = 0; i < 20000; i = i + 1) ple[i] = pl[i];
      @(posedge clk) #1 frame = ~frame;
      repeat (2000) @(posedge clk);
      if (takes != tk0 + exp_takes || rels != r0) begin bad = bad + 1; $display("BAD %0s takes %0d releases %0d (exp %0d / 0)", tag, takes - tk0, rels - r0, exp_takes); end
      else ok = ok + 1;
      nb = 0; for (i = 0; i < 20000; i = i + 1) if (pl[i] !== ple[i]) nb = nb + 1;
      if (nb != 0) begin bad = bad + 1; $display("BAD %0s plane changed (%0d bits)", tag, nb); end
      $display("INFO %0s takes %0d plane.xy %b", tag, takes - tk0, xy);
    end
  endtask

  // host reader busy on the store during a pass (readout reading its own take): requests every clock
  reg hbusy = 0;
  always @(posedge clk) begin hq <= hbusy; if (hbusy & hrdy) haddr <= haddr + 4; end

  initial begin
    for (i = 0; i < 16384; i = i + 1) begin      // preload: 4 bytes per write
      @(posedge clk) #1 swe = 1; saddr = i * 4;
      sdata = {hb(i * 4 + 3), hb(i * 4 + 2), hb(i * 4 + 1), hb(i * 4)};
    end
    @(posedge clk) #1 swe = 0;
    `XYON = 1; `CHON = 3; `SCAN = 0;
    // A: DUAL slot 1, start 16000, 5000 elements (wraps the 16384-element slot), some samples clip
    info = 0; info[47:32] = 16000; info[64:48] = 5000; info[66:65] = 0; sslot = 1;
    setp(2, 16'h400, 11, -4, 16'h300, -9);
    model(16000, 5000, 32768, 16384, 1); pass("A");
    if (kind_last !== 2'd0) begin bad = bad + 1; $display("BAD A kind %0d exp NEWEST_DONE", kind_last); end else ok = ok + 1;
    // B: odd start, odd length (first word's first element and last word's second element outside the record)
    info[47:32] = 16001; info[64:48] = 777; model(16001, 777, 32768, 16384, 1); pass("B");
    info[47:32] = 3; info[64:48] = 1; model(3, 1, 32768, 16384, 1); pass("B1");      // one element
    // C1 / C2: clip per channel (CH1 pushed up, then CH2 pushed down)
    info[47:32] = 100; info[64:48] = 3000;
    setp(0, 16'h400, 60, 0, 16'h400, 0); model(100, 3000, 32768, 16384, 1); pass("C1");
    setp(0, 16'h400, 0, 0, 16'h400, -60); model(100, 3000, 32768, 16384, 1); pass("C2");
    // C3 / C4: far off-range dots (large offset x full scale: product beyond the 20 bits after the shift) are
    // clipped, never wrapped back into the box: s = -1 .. 1 of the pushed channel would land on 2^20 + y
    setp(16384, 16'hFFFF, 0, 0, 16'h400, 0); model(100, 3000, 32768, 16384, 1); pass("C3");
    setp(0, 16'h400, 0, 16384, 16'hFFFF, 0); model(100, 3000, 32768, 16384, 1); pass("C4");
    // D: SINGLE / PEAK record, one channel off, empty record -> empty plane (the dots of C2 cleared)
    info[66:65] = 1; model(0, 0, 0, 1, 0); pass("D-SINGLE");
    setp(1, 16'h500, 5, -1, 16'h380, 3); info[66:65] = 0; model(100, 3000, 32768, 16384, 1); pass("D0");
    info[66:65] = 2; model(0, 0, 0, 1, 0); pass("D-PEAK");
    info[66:65] = 0; `CHON = 1; model(0, 0, 0, 1, 0); pass("D-CH1");
    `CHON = 2; model(0, 0, 0, 1, 0); pass("D-CH2");
    `CHON = 3; info[64:48] = 0; model(0, 0, 0, 1, 0); pass("D-LEN0");
    // E: deep record over the whole store (slot bit ignored), wraps at 32768 elements; slot 0 record
    info[83] = 1; sslot = 1; info[47:32] = 30000; info[64:48] = 6000;
    model(30000, 6000, 0, 32768, 1); pass("E-DEEP");
    info[83] = 0; sslot = 0; info[47:32] = 9000; info[64:48] = 4096;
    model(9000, 4096, 0, 16384, 1); pass("E-SLOT0");
    // F: scan -> take FILLING (roll: the written part = start .. + length as the recorder reports it)
    `SCAN = 1; info[47:32] = 0; info[64:48] = 2500; model(0, 2500, 0, 16384, 1); pass("F-SCAN");
    if (kind_last !== 2'd2) begin bad = bad + 1; $display("BAD F kind %0d exp FILLING", kind_last); end else ok = ok + 1;
    `SCAN = 0;
    // G: host reader busy on the store during the pass (contention, ready back-pressure): the same dots
    sslot = 1; info[47:32] = 15000; info[64:48] = 8000; model(15000, 8000, 32768, 16384, 1);
    hbusy = 1; pass("G-HOST"); hbusy = 0;
    // H: take answered `none` (nothing recorded): no release, the plane stays
    none_cfg = 1; noclaim("H-NONE", 1); none_cfg = 0;
    // I: xy_on = 0: no take at all, plane not shown
    `XYON = 0; noclaim("I-OFF", 0);
    if (xy !== 1'b0) begin bad = bad + 1; $display("BAD I plane.xy %b exp 0", xy); end else ok = ok + 1;
    `XYON = 1; model(15000, 8000, 32768, 16384, 1); pass("I-ON");   // back on: the next frame draws again
    // Z: segmented DUAL records n = 1..4 wrapping inside segment sidx at byte sidx * (65536 >> n);
    // short len (32 elements crossing the ring wrap) so only a subset of the 256 hb residues is drawn and any
    // wrong segment base shifts the dots on the plane
    if (ssel_xy !== 4'd0) begin bad = bad + 1; $display("BAD Z xy seg_sel %0d exp 0", ssel_xy); end else ok = ok + 1;
    info = 0; info[66:65] = 0; sslot = 0;
    slog = 1; sidx = 1; info[47:32] = 16368; info[64:48] = 32; model(16368, 32, 1 * 32768, 16384, 1); pass("Z-N1");
    slog = 2; sidx = 3; info[47:32] = 8176;  info[64:48] = 32; model(8176,  32, 3 * 16384, 8192,  1); pass("Z-N2");
    slog = 3; sidx = 5; info[47:32] = 4080;  info[64:48] = 32; model(4080,  32, 5 * 8192,  4096,  1); pass("Z-N3");
    slog = 4; sidx = 13; info[47:32] = 2032; info[64:48] = 32; model(2032,  32, 13 * 4096, 2048,  1); pass("Z-N4");
    slog = 0; sidx = 0;
    if (takes != rels + 1) begin bad = bad + 1; $display("BAD takes %0d releases %0d (exp releases = takes - 1 none)", takes, rels); end
    else ok = ok + 1;
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
