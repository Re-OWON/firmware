// compose (compositor) block tb (docs/39 §4): emitted `compose`; the tb uploads palette, overlay
// (overlay_data 0x01), REF 0/1 (span_ptr lanes 3 / 4, ref_show 0x73), progress bar (0x7D) and the
// live spans as the MCU does (span_ptr 0x68, span_data 0x69 on the write stream; cmd_span_swap 0x6A
// = command span_swap), then compares every DE pixel of one LCD frame and the 1920 words of one
// screenshot with the docs/39 §1 model. Span rows (docs/39 §4): (a) one pointer write + 600 data
// words fill both lanes (lane crossing at column 299), shown from the next frame start; (b)
// span_pending = 1 from the strobe until the swap, span_swap one clock per swap at a frame start;
// (c) a second 0x6A while pending changes nothing (one swap, the same picture); (d) the next pass
// lands in the other buffer (the shown picture stays until its swap); (e) a pointer write in the
// middle (lane 1 column 150) places the next word there (and lane 1 column 299 -> lane 2 column 0,
// lane 2 column 299 -> lane 0 column 0); (f) stream_overrun pulses one clock for overlay_ptr 19200,
// span_ptr column 300 (live and REF lanes) and lane 7 and for pointer bits above the registers
// (overlay bit 15, span bits 12 / 15), not for 19199 / 299 nor a full overlay upload; shot_valid is
// 0 before the first capture, after the last word of a read-back, after a strobe with a start
// beyond the last pixel and in every clock in which shot_ready is 0. Further rows: the picture
// starts 51 clocks after the hsync edge and 16 lines + 52 clocks after the vsync edge; a setting
// written in the middle of a frame shows from the next frame on; a second screenshot strobe while a
// request is open changes nothing; a screenshot start beyond the last pixel (76799) is ignored
// (ready stays 1, shot_valid 0 from then on) and the next strobe works; a start of the settings
// hand-over (cdc.py handover_words; the settings cross as one word) in the clock of the word, and
// another one while the pass that follows waits for its ack, each gives one more pass.
`timescale 1ns/1ps
`include "fields.vh"   // settings record fields (fpga/verify/native/mk_fields_vh.py compose)
module tb_compose;
  reg clk = 0, lcd_clk = 0;
  reg [`SETTINGS_W-1:0] settings = 0;
  reg [`CMD_W-1:0] cmd = 0;
  reg xy = 0, xyf = 0, xy_full = 0, xyw = 0, xyb = 0, xy_m = 0; reg [15:0] xya = 0;
  reg wv = 0, pop = 0; reg [7:0] wa = 0; reg [15:0] wd = 0;
  wire frame, shot_valid, hs, vs, de, span_swap, stream_overrun; wire [15:0] shot_data, rgb;
  wire [`STATUS_W-1:0] status;
  // read rows status (0x0E) / shot_ready
  wire span_pending = status[`S_SPAN_PENDING_LSB], shot_ready = status[`S_SHOT_READY_LSB];
  compose dut(.clk(clk), .rst(1'b0), .lcd_clk(lcd_clk), .lcd_rst(1'b0),
    .xy_plane__frame(frame), .xy_plane__xy(xy), .xy_plane__front(xyf), .xy_plane__xy_we(xyw), .xy_plane__xy_addr(xya), .xy_plane__xy_bit(xyb),
    .wstream__valid(wv), .wstream__addr(wa), .wstream__data(wd), .shot_fifo__pop(pop), .shot_fifo__data(shot_data),
    .shot_fifo__valid(shot_valid), .lcd__rgb(rgb), .lcd__hsync(hs), .lcd__vsync(vs), .lcd__de(de),
    .settings(settings), .cmd(cmd), .status(status),
    .span_swap(span_swap), .stream_overrun(stream_overrun));
  always #4 clk = ~clk;          // core
  always #20 lcd_clk = ~lcd_clk; // lcd (faster than 6.49 MHz: same clock counts, shorter sim)

  // PIXELS - 1920: the last capture that fits, start bit 16 set
  localparam SHOT_LAST = 74880;
  // row 111 col 100: crosses the progress bar rows (not in the shot)
  localparam SHOT_START = 35620;

  // ---- model (docs/39 §1) -------------------------------------------------------------------------------------------
  function [3:0] code_at(input integer c, input integer r);
    code_at = (((c / 40) + (r / 30)) % 3 == 0) ? (c + r) % 16 : 0;
  endfunction
  function [15:0] pal(input [3:0] code);
    pal = code == 1 ? 16'hFFFF : code < 3 ? 16'h0000 : 16'h1000 + 16'h0111 * (code - 3);
  endfunction
  // MCU spans (c = column + pass shift)
  function integer r_top(input integer ch, input integer c);
    r_top = ch == 0 ? (c % 60) - 30 + 3 : ch == 1 ? 10 - (c % 50) + 6 : (c % 45) - 22 + 9;
  endfunction
  function integer r_bot(input integer ch, input integer c);
    r_bot = ch == 0 ? (c % 60) - 30 : ch == 1 ? 10 - (c % 50) : (c % 45) - 22;
  endfunction
  function ch_empty(input integer c);
    ch_empty = c % 37 == 0;
  endfunction
  // the four REF slots: distinct byte ranges (y + 128), distinct column ranges; the empty word
  // outside. The model keeps the biased bytes of the saved reference file (ref_word, ref_sent: top
  // 0 / bottom 255 = empty); what the MCU writes (ref_sent) is the signed span word, both top bits
  // flipped, the empty span 16'h807F
  function [15:0] ref_word(input integer n, input integer c);
    begin
      ref_word[15:8] = n == 0 ? 178 + c % 10 : n == 1 ? 70 + c % 15 : n == 2 ? 124 + c % 12 : 46 + c % 6;
      ref_word[7:0] = n == 0 ? 175 + c % 10 : n == 1 ? 68 + c % 15 : n == 2 ? 120 + c % 12 : 40 + c % 6;
    end
  endfunction
  function ref_in(input integer n, input integer c);
    ref_in = n == 0 ? (c >= 10 && c <= 250) : n == 1 ? (c >= 100 && c <= 299) : n == 2 ? (c >= 40 && c <= 160) : (c >= 200 && c <= 299);
  endfunction
  function [15:0] ref_sent(input integer n, input integer c); ref_sent = (ref_in(n, c) ? ref_word(n, c) : 16'h00FF) ^ 16'h8080; endfunction
  // XY plane: 200 rows x 100 bit columns, bit column = 2 screen columns, box cols 61..260 rows
  // 19..218
  function xy_dot(input integer pr, input integer pc);
    xy_dot = (pr + 2 * pc) % 7 == 0 || (pr == 199 && pc == 99);
  endfunction
  // the shown span picture `pic`: 1 = pass 1 (shift 0 everywhere), 2 = pass 2 (shift 7), 3 = pass 1
  // with lane 1 columns 150..299, all of lane 2 and lane 0 columns 0..1 from pass 3 (shift 13: the
  // back buffer held pass 1)
  integer pic = 1, ok = 0, bad = 0;
  function integer pic_sh(input integer ch, input integer c);
    pic_sh = pic == 2 ? 7 : (pic == 3 && ((ch == 1 && c >= 150) || ch == 2 || (ch == 0 && c < 2))) ? 13 : 0;
  endfunction
  function [15:0] span_word(input integer ch, input integer c, input integer sh);
    span_word = ch_empty(c + sh) ? 16'h807F : ((r_top(ch, c + sh) & 255) << 8) | (r_bot(ch, c + sh) & 255);
  endfunction
  function [15:0] model(input integer c, input integer r, input bar_on);
    integer pc, y, refrow, n, q0, q1, q2; reg [15:0] w; reg grid, xt, yt;
    begin
      pc = c - 11; y = 119 - r; refrow = 247 - r; q0 = pc + pic_sh(0, pc); q1 = pc + pic_sh(1, pc); q2 = pc + pic_sh(2, pc);
      grid = c >= 11 && c <= 310 && r >= 19 && r <= 219;
      if (bar_on && c >= 106 && c <= 210 && r >= 111 && r <= 127)
        model = (r >= 114 && r <= 124 && c >= 109 && c <= 108 + 50) ? 16'h42F0 :
                (c >= 108 && c <= 208 && r >= 112 && r <= 125) ? 16'h0001 : 16'h1904;
      else if (code_at(c, r) != 0) model = pal(code_at(c, r));
      else if (xy_m && c >= 61 && c <= 260 && r >= 19 && r <= 218 && (xy_full || xy_dot(r - 19, (c - 61) / 2))) model = 16'hA3DF;
      else if (pc >= 0 && pc < 300 && grid && !ch_empty(q0) && r_bot(0, q0) <= y && y <= r_top(0, q0)) model = pal(5);
      else if (pc >= 0 && pc < 300 && grid && !ch_empty(q1) && r_bot(1, q1) <= y && y <= r_top(1, q1)) model = pal(6);
      // lane 2 = palette_10
      else if (pc >= 0 && pc < 300 && grid && !ch_empty(q2) && r_bot(2, q2) <= y && y <= r_top(2, q2)) model = pal(13);
      else begin
        model = 16'h0000; w = 0;
        for (n = 0; n < 4; n = n + 1) begin
          w = ref_word(n, pc);
          if (pc >= 0 && pc < 300 && grid && ref_in(n, pc)
              && w[7:0] <= refrow && refrow <= w[15:8]) model = 16'hB9F7;
        end
        if (model == 0) begin
          // stock graticule (as the stock bitstream draws it, docs/28): frame 10/311 x 19/220,
          // ticks 2 deep, axes 3 wide, dots
          xt = c >= 15 && c <= 305 && (c - 10) % 5 == 0; yt = r >= 24 && r <= 214 && (r - 19) % 5 == 0;
          if (((c == 10 || c == 311) && r >= 19 && r <= 220) || ((r == 19 || r == 220) && c >= 10 && c <= 311)
              || (xt && (r == 20 || r == 21 || r == 218 || r == 219)) || (yt && (c == 11 || c == 12 || c == 309 || c == 310)))
            model = 16'h4A69;
          else if ((xt && r >= 118 && r <= 120) || (yt && c >= 159 && c <= 161)
                   || (((c >= 35 && c <= 285 && (c - 10) % 25 == 0 && yt) || (r >= 44 && r <= 194 && (r - 19) % 25 == 0 && xt))))
            model = 16'hF81F;
        end
      end
    end
  endfunction

  // ---- MCU writes ---------------------------------------------------------------------------------------------------
  task wstream(input [7:0] a, input [15:0] d);
    begin
      @(posedge clk) begin wv <= 1; wa <= a; wd <= d; end
      @(posedge clk) wv <= 0;
      repeat (18) @(posedge clk);
    end
  endtask
  // span upload as the MCU writes it: span_ptr {lane, column}, then n data words (column + 1, 299
  // -> next lane 0 -> 1 -> 2 -> 0, column 0)
  task span_words(input integer lane, input integer col, input integer n, input integer sh);
    integer j, ln, cc;
    begin
      wstream(`WS_SPAN_PTR, lane * 512 + col); ln = lane; cc = col;
      for (j = 0; j < n; j = j + 1) begin
        wstream(`WS_SPAN_DATA, span_word(ln, cc, sh));
        if (cc == 299) begin cc = 0; ln = ln == 2 ? 0 : ln + 1; end else cc = cc + 1;
      end
    end
  endtask
  // cmd_span_swap (0x6A) as the facade sends it: one clock of command span_swap, then the bus write
  // gap
  task swap_cmd;
    begin
      @(posedge clk) cmd[`C_CMD_SPAN_SWAP] <= 1;
      @(posedge clk) cmd[`C_CMD_SPAN_SWAP] <= 0;
      repeat (18) @(posedge clk);
    end
  endtask
  // swap strobe + row (b): pending from the strobe until the swap, the swap within a few lcd clocks
  // of a frame start; `extra` = a second strobe while pending (row (c))
  integer n_swap = 0, n_over = 0; realtime t_frame = 0, t_swap = 0; reg pend_drop;
  always @(frame) t_frame = $realtime;
  always @(posedge clk) begin if (span_swap) begin n_swap = n_swap + 1; t_swap = $realtime; end
    if (stream_overrun) n_over = n_over + 1; end
  // shot_valid must be 0 in every clock in which shot_ready is 0 (a capture is open: the word at
  // the read pointer is of an older capture or not written yet); counted over the whole run, judged
  // after the read-backs
  integer n_busy_valid = 0;
  always @(posedge clk) if (shot_ready === 1'b0 && shot_valid === 1'b1) n_busy_valid = n_busy_valid + 1;
  // clocks (40 ms): a design that never answers is a BAD row, not a hang
  localparam WAIT_MAX = 5000000;
  task span_swap_row(input extra, input ref_up);
    integer n0, n, c;
    begin
      n0 = n_swap; pend_drop = 0;
      swap_cmd;
      if (span_pending === 1'b1) ok = ok + 1; else begin bad = bad + 1; $display("BAD span_pending not set after 0x6A"); end
      // REF 0 columns 10..29 again (same words) while the swap is pending
      if (ref_up) begin
        wstream(`WS_SPAN_PTR, 3 * 512 + 10);
        for (c = 10; c < 30; c = c + 1) wstream(`WS_SPAN_DATA, ref_sent(0, c));
        if (span_pending === 1'b1 && n_swap == n0) ok = ok + 1;
        else begin bad = bad + 1; $display("BAD REF upload while pending: swap taken during the upload (pending %0d)", span_pending); end
      end
      if (extra) swap_cmd;                             // (c): while pending, ignored
      n = 0; while (n_swap == n0 && n < WAIT_MAX) begin @(posedge clk); #1; n = n + 1; if (n_swap == n0 && !span_swap && span_pending !== 1'b1) pend_drop = 1; end
      if (n_swap == n0) begin bad = bad + 1; $display("BAD no span swap after 0x6A"); end
      repeat (2) @(posedge clk); #1;
      if (!pend_drop && span_pending === 1'b0) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD span_pending: dropped before the swap %0d / still set after it %0d", pend_drop, span_pending); end
      @(frame); #1;                                    // the frame toggle of the swap frame start
      if (t_frame - t_swap < 400 && t_frame - t_swap > -400) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD span_swap at %0t not at a frame start (frame toggle %0t)", t_swap, t_frame); end
    end
  endtask
  task over_row(input [7:0] a, input integer v, input integer exp);
    integer n0;
    begin
      n0 = n_over; wstream(a, v);
      if (n_over - n0 == exp) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD stream_overrun 0x%h = %0d: %0d pulse clocks, exp %0d", a, v, n_over - n0, exp); end
    end
  endtask

  // the last 1920 pixels (start 74880, above bit 15 of the 17-bit start): every word is the picture
  // pixel
  task shot_last;
    integer j;
    reg [15:0] want;
    begin
      `F_SHOT_START = SHOT_LAST;
      repeat (10) @(posedge clk);
      cmd[`C_SHOT_STROBE] <= 1; @(posedge clk) cmd[`C_SHOT_STROBE] <= 0;
      repeat (10) @(posedge clk);
      fork : last_wait
        begin wait (shot_ready); disable last_wait; end
        begin repeat (WAIT_MAX) @(posedge clk); bad = bad + 1; $display("BAD shot_ready never set after the shot at start %0d", SHOT_LAST); disable last_wait; end
      join
      for (j = 0; j < 1920; j = j + 1) begin
        repeat (16) @(posedge clk);
        want = model((SHOT_LAST + j) % 320, (SHOT_LAST + j) / 320, 0);
        if (shot_data === want && shot_valid) ok = ok + 1;
        else begin bad = bad + 1; if (bad < 40) $display("BAD shot at start %0d word %0d got %h exp %h", SHOT_LAST, j, shot_data, want); end
        @(posedge clk) pop <= 1; @(posedge clk) pop <= 0;
      end
      `F_SHOT_START = SHOT_START;
    end
  endtask

  // screenshot strobe with a start beyond the last pixel: ignored, ready stays 1 and shot_valid is
  // 0 afterwards (called before a screenshot, which must then work, and in the middle of a
  // read-back, which ends there: no word of the older capture reads as valid); the start row is
  // restored exp_valid: shot_valid in the idle state afterwards (0 in both uses)
  task shot_beyond(input integer start, input exp_valid);
    begin
      `F_SHOT_START = start;
      repeat (10) @(posedge clk);
      cmd[`C_SHOT_STROBE] <= 1; @(posedge clk) cmd[`C_SHOT_STROBE] <= 0;
      repeat (100) @(posedge clk); #1;
      if (shot_ready && shot_valid === exp_valid) ok = ok + 1;
      else begin bad = bad + 1; $display("BAD shot start %0d: not ignored, shot_ready %b shot_valid %b (exp %b)", start, shot_ready, shot_valid, exp_valid); end
      `F_SHOT_START = SHOT_START;
      repeat (10) @(posedge clk);
    end
  endtask

  // settings hand-over: the frame toggle starts it once per frame, so further starts are forced.
  // The settings cross as one word, so a pass is one round trip: its first start sends the word in
  // the next clock
  integer n_sent = 0;
  always @(dut.dut.hw_req) n_sent = n_sent + 1;
  task start_pulse;                       // one clock, from falling edge to falling edge
    begin force dut.dut.frame_event = 1'b1; @(negedge clk) release dut.dut.frame_event; end
  endtask
  // a second start in the clock of the word; third: and one clock later, while that second pass
  // waits for its ack
  task second_start(input third);
    begin
      @(negedge clk); n_sent = 0; start_pulse;
      while (!(dut.dut.hw_sending === 1'b1 && dut.dut.hw_ack_near === dut.dut.hw_req)) @(negedge clk);
      start_pulse;
      if (third) start_pulse;
      #10000;                             // a pass takes ~2 us
      if (n_sent == 2 + third) ok = ok + 1;
      else begin
        bad = bad + 1;
        if (third) $display("BAD hand-over: a start during a pass is lost, %0d words sent, expected 3", n_sent);
        else $display("BAD hand-over: a start in the clock of the last word is lost, %0d words sent, expected 2", n_sent);
      end
    end
  endtask

  integer i, k, c, r, n, idx, check, frames = 0, hcount = 0, hlast = 0, vlast = 0;
  reg [15:0] word, exp; reg again;
  reg vs_d = 1, hs_d = 1, de_d = 0, capture = 0, mid_change = 0;
  // LCD pixel checker: frame = vsync falling edge to the next, pixel index over DE clocks
  always @(negedge lcd_clk) begin
    hcount = hcount + 1;
    if (!hs && hs_d) begin
      if (capture && hlast != 0 && hcount - hlast != 375) begin bad = bad + 1; $display("BAD hsync period %0d", hcount - hlast); end
      hlast = hcount;
    end
    hs_d = hs;
    if (!vs && vs_d) begin
      // frame length 375 x 264 clocks (as stock: 375 clocks per line, 264 lines; docs/39 §1)
      if (vlast != 0) begin if (hcount - vlast == 375 * 264) ok = ok + 1;
        else begin bad = bad + 1; $display("BAD vsync period %0d", hcount - vlast); end end
      vlast = hcount;
      if (capture) begin
        if (idx != 76800) begin bad = bad + 1; $display("BAD frame pixels %0d", idx); end
        capture = 0; check = 0;
      end
      if (check) capture = 1;
      frames = frames + 1; idx = 0;
    end
    vs_d = vs;
    // picture position relative to the syncs: hsync falls at hpos 1, column 0 is hpos 52; vsync
    // falls at line 1 hpos 0
    if (de && !de_d && capture) begin
      if (hcount - hlast == 51) ok = ok + 1;
      else begin bad = bad + 1; if (bad < 20) $display("BAD hsync to picture %0d clocks, exp 51", hcount - hlast); end
      if (idx == 0) begin
        if (hcount - vlast == 16 * 375 + 52) ok = ok + 1;
        else begin bad = bad + 1; $display("BAD vsync to picture %0d clocks, exp %0d", hcount - vlast, 16 * 375 + 52); end
      end
    end
    de_d = de;
    if (de) begin
      if (capture) begin
        exp = model(idx % 320, idx / 320, 1);
        if (rgb === exp) ok = ok + 1;
        else if (mid_change) begin bad = bad + 1; if (bad < 20) $display("BAD setting change inside the frame: col %0d row %0d got %h exp %h", idx % 320, idx / 320, rgb, exp); end
        else begin bad = bad + 1; if (bad < 20) $display("BAD lcd col %0d row %0d got %h exp %h", idx % 320, idx / 320, rgb, exp); end
      end
      idx = idx + 1;
    end
  end

  initial begin
    check = 0; idx = 0;
    `F_PROGRESS = (50 << 1) | 1;
    repeat (10) @(posedge clk);
    // palette rows 0xC0..0xCD on the write stream
    for (i = 0; i < 13; i = i + 1) wstream(`WS_PALETTE_0 + i, 16'h1000 + 16'h0111 * i);
    wstream(`WS_PALETTE_13, 16'hF81F);
    // overlay upload, overlay_ptr (0x03): pointer at an arbitrary word (12345), words to 19199,
    // wrap 19199 -> 0, words 0..12344; band words 8000..8159 first with inverted codes, then
    // rewritten after a pointer write (dirty band)
    wstream(`WS_OVERLAY_PTR, 12345);
    for (k = 0; k < 19200; k = k + 1) begin
      r = (12345 + k) % 19200;
      for (i = 0; i < 4; i = i + 1)
        word[4 * i +: 4] = code_at((4 * r + i) % 320, (4 * r + i) / 320) ^ (((r >= 8000 && r < 8160) || r < 4) ? 4'hF : 4'h0);
      wstream(`WS_OVERLAY_DATA, word);
    end
    if (n_over == 0) ok = ok + 1; else begin bad = bad + 1; $display("BAD stream_overrun on a full overlay upload"); end
    // a pointer beyond the screen (word 20480 of 19200): one overrun pulse, and the data words
    // after it start at word 0. Words 0..3 were uploaded with inverted codes above, so the picture
    // is right only when these four land there
    over_row(`WS_OVERLAY_PTR, 20480, 1);
    // this pulse was meant: the REF row below counts from here
    n_over = 0;
    for (r = 0; r < 4; r = r + 1) begin
      for (i = 0; i < 4; i = i + 1) word[4 * i +: 4] = code_at((4 * r + i) % 320, (4 * r + i) / 320);
      wstream(`WS_OVERLAY_DATA, word);
    end
    wstream(`WS_OVERLAY_PTR, 8000);
    for (r = 8000; r < 8160; r = r + 1) begin
      for (i = 0; i < 4; i = i + 1) word[4 * i +: 4] = code_at((4 * r + i) % 320, (4 * r + i) / 320);
      wstream(`WS_OVERLAY_DATA, word);
    end
    // REF 0..3 (300 words each; traces on columns 10..250, 100..299, 40..160, 200..299, the empty
    // word outside). span_ptr: from lane 3 column 150 across each lane end (299 -> column 0 of the
    // next lane, up to lane 6 column 298), then lane 6 column 299 by a pointer write, and the wrap
    // lane 6 -> lane 3 for slot 0 columns 0..149
    wstream(`WS_SPAN_PTR, 3 * 512 + 150);
    for (c = 150; c < 300; c = c + 1) wstream(`WS_SPAN_DATA, ref_sent(0, c));
    for (n = 1; n < 4; n = n + 1)
      for (c = 0; c < (n == 3 ? 299 : 300); c = c + 1) wstream(`WS_SPAN_DATA, ref_sent(n, c));
    wstream(`WS_SPAN_PTR, 6 * 512 + 299);
    wstream(`WS_SPAN_DATA, ref_sent(3, 299));
    for (c = 0; c < 150; c = c + 1) wstream(`WS_SPAN_DATA, ref_sent(0, c));
    `F_REF_SHOW = 15;
    if (n_over == 0) ok = ok + 1; else begin bad = bad + 1; $display("BAD stream_overrun on REF uploads / wraps"); end
    // (a) live spans: one pointer write + 900 words (lane 0 columns 0..299, crossing to lane 1, then lane 2 at 299), (b) swap strobe
    span_words(0, 0, 900, 0);
    span_swap_row(0, 0);
    @(frame); @(frame);                // the swap frame has passed: check the next whole frame
    check = 1;
    wait (capture); wait (!capture);
    $display("INFO frames=%0d lcd ok=%0d bad=%0d", frames, ok, bad);
    // screenshot: shot_addr_lo / hi = pixel address, shot_strobe, poll shot_ready, 1920 reads of
    // shot_fifo (pop each) before the first strobe after start: nothing to read (the read pointer
    // starts at SHOT_WORDS); the first strobe below sets that pointer too, so only this look sees
    // its initial value
    @(posedge clk); #1;
    if (shot_ready && shot_valid === 1'b0) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD shot_valid before the first strobe: ready %b valid %b", shot_ready, shot_valid); end
    shot_beyond(76800, 0);
    @(posedge clk) cmd[`C_SHOT_STROBE] <= 1; @(posedge clk) cmd[`C_SHOT_STROBE] <= 0;
    @(posedge clk); if (shot_ready) begin bad = bad + 1; $display("BAD shot_ready right after shot_strobe"); end
    // a second strobe with another start address while the request is open: ignored (the 1920 words
    // below stay those of the first one). The scan is above the start pixel here, so the request is
    // still waiting.
    repeat (100) @(posedge clk);
    `F_SHOT_START = SHOT_START + 777;
    @(posedge clk) cmd[`C_SHOT_STROBE] <= 1; @(posedge clk) cmd[`C_SHOT_STROBE] <= 0;
    repeat (200) @(posedge clk);
    if (!shot_ready) ok = ok + 1; else begin bad = bad + 1; $display("BAD second shot_strobe while busy: shot_ready"); end
    fork : shot_wait
      begin wait (shot_ready); disable shot_wait; end
      begin repeat (WAIT_MAX) @(posedge clk); bad = bad + 1; $display("BAD shot_ready never set after shot_strobe"); disable shot_wait; end
    join
    // read row shot_ready (the shot data is read at shot_fifo)
    again = 0;
    for (k = 0; k < 1920; k = k + 1) begin
      repeat (16) @(posedge clk);
      exp = model((SHOT_START + k) % 320, (SHOT_START + k) / 320, 0);
      if (shot_data === exp && shot_valid) ok = ok + 1;
      else begin bad = bad + 1; if (bad < 40) $display("BAD shot %0d got %h exp %h", k, shot_data, exp); end
      @(posedge clk) pop <= 1; @(posedge clk) pop <= 0;
      if (k == 1919) begin
        repeat (16) @(posedge clk);
        if (shot_ready && !shot_valid) ok = ok + 1; else begin bad = bad + 1; $display("BAD shot_valid after the last word: ready %b valid %b", shot_ready, shot_valid); end
      end
      if (k == 960 && !again) begin
        // the largest 17-bit start: beyond the last pixel, ignored; the read pointer is cleared
        // (shot_valid 0), so the read-back ends here. A legal strobe then captures again and all
        // 1920 words are read and checked from word 0
        shot_beyond(131071, 0);
        @(posedge clk) cmd[`C_SHOT_STROBE] <= 1; @(posedge clk) cmd[`C_SHOT_STROBE] <= 0;
        repeat (10) @(posedge clk);
        fork : again_wait
          begin wait (shot_ready); disable again_wait; end
          begin repeat (WAIT_MAX) @(posedge clk); bad = bad + 1; $display("BAD shot_ready never set after the second capture"); disable again_wait; end
        join
        again = 1; k = -1;
      end
    end
    shot_last;
    if (n_busy_valid == 0) ok = ok + 1; else begin bad = bad + 1; $display("BAD shot_valid while shot_ready 0: %0d clocks", n_busy_valid); end
    // XY: the plane that is not shown is written: the pattern into plane 1 while plane 0 is
    // `front`, then every bit of plane 0 while plane 1 is. xy = 0 -> no dot; xy = 1 -> the pattern
    // alone (0xA3DF over traces and REF, under the overlay); front = 0 -> the full plane
    for (k = 0; k < 20000; k = k + 1) @(posedge clk) begin xyw <= 1; xya <= k; xyb <= xy_dot(k / 100, k % 100); end
    @(posedge clk) xyw <= 0;
    @(posedge clk) xyf <= 1;
    for (k = 0; k < 20000; k = k + 1) @(posedge clk) begin xyw <= 1; xya <= k; xyb <= 1; end
    @(posedge clk) xyw <= 0;
    @(frame); @(frame); check = 1; wait (capture); wait (!capture);
    $display("INFO xy off ok=%0d bad=%0d", ok, bad);
    xy = 1; xy_m = 1;
    @(frame); @(frame); check = 1; wait (capture); wait (!capture);
    $display("INFO xy on ok=%0d bad=%0d", ok, bad);
    @(frame); xyf = 0; xy_full = 1;
    @(frame); check = 1; wait (capture); wait (!capture);
    $display("INFO xy other plane ok=%0d bad=%0d", ok, bad);
    xy = 0; xy_m = 0;
    // (d) pass 2 goes to the other (back) buffer: the shown picture stays pass 1 until its swap
    span_words(0, 0, 900, 7);
    // the progress bar is switched off at row 60, above its rows: this frame still shows it
    @(frame); @(frame); check = 1; wait (capture); wait (idx == 60 * 320); mid_change = 1; `F_PROGRESS = 0;
    wait (!capture); mid_change = 0; `F_PROGRESS = (50 << 1) | 1;
    $display("INFO pass 2 before its swap (pass 1 shown) ok=%0d bad=%0d", ok, bad);
    // (c) a second strobe while pending: ignored (one swap, pass 2 shown, no swap after it)
    // a REF upload while the swap is pending: neither live buffer changes (pass 2 shown now, pass 1
    // shown after pass 3)
    span_swap_row(1, 1); pic = 2;
    @(frame); @(frame); check = 1; wait (capture); wait (!capture);
    if (n_swap == 2 && span_pending === 1'b0) ok = ok + 1;
    else begin bad = bad + 1; $display("BAD swaps %0d (exp 2), pending %0d after the ignored strobe", n_swap, span_pending); end
    $display("INFO pass 2 ok=%0d bad=%0d", ok, bad);
    // (e) pointer in the middle: lane 1 column 150, 452 words (to lane 1 column 299, all of lane 2, then lane 0 columns
    // 0..1) into the back buffer, which still holds pass 1
    span_words(1, 150, 452, 13);
    // lane 7 does not exist: its pointer write is an overrun and the data words after it (top 99,
    // bottom -100, a full column bar where one lands) reach no buffer: the picture of pass 3 stays
    // as the model says
    over_row(`WS_SPAN_PTR, 7 * 512, 1);
    for (c = 0; c < 20; c = c + 1) wstream(`WS_SPAN_DATA, 16'h639C);
    span_swap_row(0, 0); pic = 3;
    @(frame); @(frame); check = 1; wait (capture); wait (!capture);
    if (n_swap == 3) ok = ok + 1; else begin bad = bad + 1; $display("BAD swaps %0d exp 3", n_swap); end
    $display("INFO pass 3 (pointer lane 1 column 150) ok=%0d bad=%0d", ok, bad);
    // (f) stream overrun: a pointer row beyond its stream, one clock; the last value inside never
    over_row(`WS_OVERLAY_PTR, 19199, 0); over_row(`WS_OVERLAY_PTR, 19200, 1);
    over_row(`WS_SPAN_PTR, 6 * 512 + 299, 0); over_row(`WS_SPAN_PTR, 3 * 512 + 300, 1); over_row(`WS_SPAN_PTR, 6 * 512 + 300, 1);
    over_row(`WS_SPAN_PTR, 299, 0); over_row(`WS_SPAN_PTR, 300, 1); over_row(`WS_SPAN_PTR, 512 + 299, 0);
    over_row(`WS_SPAN_PTR, 512 + 300, 1);
    // lane 2 ok, lane 3 = REF 0 ok, lane 7 beyond
    over_row(`WS_SPAN_PTR, 1024 + 299, 0); over_row(`WS_SPAN_PTR, 1024 + 300, 1); over_row(`WS_SPAN_PTR, 1536, 0);
    over_row(`WS_SPAN_PTR, 7 * 512, 1);
    // bits above the pointer register count: overlay word address bit 15, span pointer bits 12 and
    // 15
    over_row(`WS_OVERLAY_PTR, 32768, 1); over_row(`WS_SPAN_PTR, 4096, 1); over_row(`WS_SPAN_PTR, 32768, 1);
    // (g) hand-over of the settings: clear of the start that the frame toggle gives
    @(frame); #10000; second_start(0); second_start(1);
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  initial begin #600000000; $display("TIMEOUT"); $finish; end   // a void run: no RESULT line
endmodule
