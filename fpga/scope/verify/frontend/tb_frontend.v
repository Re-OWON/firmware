// frontend block tb (docs/developer/32-frontend.md, "Verification"; run by frontend/verify.sh): emitted
// frontend.v against a behavioural model of the arithmetic, the ADC input stage and the rec/raw
// stream rules (docs/developer/31-interfaces.md, "Sample streams"). One line per failure ("BAD ..."), counts
// at the end.
`timescale 1ns/1ps
`include "fields.vh"
// FE_REC_D, FE_SETTLE_CLOCKS, LP_LATENCY, WRITE_GAP_MIN, FE_RESTART_CLOCKS (emit_n.py: from the
// package, no typed copy)
`include "frontend_n.vh"
module tb_frontend;
  localparam LAT = 7;                // pad sample -> raw lane (docs/developer/32-frontend.md, "Inside")
  reg clk = 0, rst = 0, restart = 0;
  reg [7:0] adc_a = 0, adc_b = 0;
  reg [`SETTINGS_W-1:0] settings = 0;
  wire rec_valid; wire [50:0] rec_elem; wire [35:0] raw_beat;
  frontend dut(.clk(clk), .rst(rst), .adc__a(adc_a), .adc__b(adc_b), .settings(settings), .restart(restart),
               .rec__valid(rec_valid), .rec__elem(rec_elem), .raw__beat(raw_beat));
  always #4 clk = ~clk;

  // native record fields: fields.vh (scope/verify/native/mk_fields_vh.py frontend)

  integer bad = 0, ok = 0, cyc = 0, skip = 0;
  reg clamp_rows = 0;                         // a failure of the raw samples is a "clamp" row
  // semantic limits the model clamps to (interface v3: not in the record)
  reg [15:0] sem_hi_a = 0, sem_lo_a = 0, sem_hi_b = 0, sem_lo_b = 0;
  function integer sx(input integer v, input integer bits);   // sign-extend the low `bits` of v
    integer m; begin m = v & ((1 << bits) - 1); sx = (m >= (1 << (bits - 1))) ? m - (1 << bits) : m; end
  endfunction
  function [7:0] model(input [7:0] adc, input [15:0] off, input [15:0] hi, input [15:0] lo, input [15:0] gain,
                       input gnd, input [15:0] pos);
    integer s, c, p, sc, sat;
    begin
      s = sx(adc, 8) + sx(off, 8);
      c = (s > sx(hi, 9)) ? sx(hi, 9) : (s < sx(lo, 9)) ? sx(lo, 9) : s;
      c = c > 127 ? 127 : c < -128 ? -128 : c;   // plain clamp to the 8-bit range
      p = c * sx(gain, 12);
      sc = (p + 512) >>> 10;                  // rounded to the nearest code, a half rounds up
      sat = sc > 127 ? 127 : sc < -128 ? -128 : sc;
      model = gnd ? pos[7:0] : sat[7:0];
    end
  endfunction

  // pad history (value taken at posedge n) and raw history (after posedge n)
  reg [7:0] ha [0:255], hb [0:255];
  // raw history deep enough for an element at interval 2^15 + 1 plus its 2^15 window (hi-res rows)
  localparam HM = 131071;
  // rp = {second, packed}
  reg [7:0] ra [0:HM], rb [0:HM]; reg [16:0] ri [0:HM]; reg [1:0] rp [0:HM];
  integer last_valid = -1, interval = 1, last_idx = -1;
  // packed SINGLE (docs/developer/32-frontend.md): interleave, no PEAK, reload != 0 -> element = group a at
  // two consecutive interval ends (lane 0 = n, lane 1 = n + 1), one element per 2 intervals;
  // n_packed counts checked packed elements
  integer span, n_packed = 0; reg packed;
  // the rec element leaves REC_D clocks after the clock behind its last raw beat
  localparam REC_D = `FE_REC_D;
  reg [7:0] ea, eb, mn_a, mx_a, mn_b, mx_b, l0, l1, l2, l3; reg [1:0] fmt;
  integer k, j, n;
  // hi-res (docs/developer/32-frontend.md, "Inside"): 0x23 [4:1] = k, [0] = peak; outside PEAK a stored
  // sample = (sum of the last min(2^k, interval) raw samples of its interval + 2^(k-1)) >> k.
  // wr_cyc = clock of the last set_hires write: an element is checked only when the element before
  // it left >= 8 clocks after the write (that element's end applied the new settings, 2 stage
  // registers + REC_D + 1 < 8), raw.single likewise; n_chk = checked elements; kchg = a k change
  // pending (set_k): an element may still carry k_old, at most 2 of them, then only the new k
  integer wr_cyc = -1000000, n_chk = 0, kk, k_old = 0, kchg = 0, kchg_old = 0, old_iv = 1, m_new, m_old;
  reg [7:0] e0, e1, o0, o1; reg [1:0] efmt;
  function [7:0] wmean(input integer endc, input integer kw, input integer len, input integer grp);
    integer w, i, sum;
    begin
      w = (len < (1 << kw)) ? len : (1 << kw); sum = 0;
      for (i = 0; i < w; i = i + 1) sum = sum + (grp ? $signed(rb[(endc - i) & HM]) : $signed(ra[(endc - i) & HM]));
      sum = (sum + ((1 << kw) >> 1)) >>> kw;
      wmean = sum[7:0];
    end
  endfunction
  // acquisition low-pass (docs/developer/32-frontend.md): 0x23 [7:5] acq_lp = k; k != 0: raw (and so rec) =
  // two cascaded 2^k-sample boxcars over the corrected samples, rounded, LP_LAT clocks after the
  // unfiltered raw beat. SINGLE: the sequence a0 b0 a1 b1 .. (lane 0 = even samples); DUAL: per
  // lane. ua/ub = the unfiltered raw (model) per clock.
  localparam LP_LAT = `LP_LATENCY;
  reg [7:0] ua [0:255], ub [0:255];
  integer lpk = 0, lps = 0, n_lp = 0;
  // a failure of the raw samples is a "settle" row (set_lp_settle)
  reg settle_row = 0;
  function integer lp_x(input integer n, input integer lane);   // sample n of the filtered sequence
    begin
      if (lps) lp_x = (n & 1) ? $signed(ub[(n >>> 1) & 255]) : $signed(ua[(n >>> 1) & 255]);
      else lp_x = lane ? $signed(ub[n & 255]) : $signed(ua[n & 255]);
    end
  endfunction
  // u_n = (4 S1_n + 2L) >>> k (boxcar 1 in units 1/4 code + 1/2 code), out = (sum of the last L u)
  // >>> (k + 2)
  function [7:0] lp_out(input integer tend, input integer lane);
    integer L, nend, i, j, s1, s2;
    begin
      L = 1 << lpk; nend = lps ? 2 * tend + lane : tend; s2 = 0;
      for (i = 0; i < L; i = i + 1) begin
        s1 = 0; for (j = 0; j < L; j = j + 1) s1 = s1 + lp_x(nend - i - j, lane);
        s2 = s2 + ((4 * s1 + 2 * L) >>> lpk);
      end
      s2 = s2 >>> (lpk + 2); lp_out = s2[7:0];
    end
  endfunction
  always @(posedge clk) begin
    cyc = cyc + 1;
    ha[cyc & 255] = adc_a; hb[cyc & 255] = adc_b;
  end
  always @(negedge clk) if (cyc > LAT + 2) begin
    ra[cyc & HM] = raw_beat[24:17]; rb[cyc & HM] = raw_beat[32:25]; ri[cyc & HM] = raw_beat[16:0]; rp[cyc & HM] = raw_beat[35:34];
    // also while a setting changes: no second interval outside packed SINGLE
    if (raw_beat[35] && !raw_beat[34]) begin bad = bad + 1; $display("BAD raw.second cyc %0d without packed", cyc); end
    // arithmetic: the unfiltered raw lanes = model of the pad sample LAT clocks earlier
    ua[cyc & 255] = model(ha[(cyc - LAT) & 255], `F_ADC_OFS_A, sem_hi_a, sem_lo_a, `F_GAIN_A, ((`F_FE_CH1 & 3) == 2), `F_GND_POS_A);
    ub[cyc & 255] = model(hb[(cyc - LAT) & 255], `F_ADC_OFS_B, sem_hi_b, sem_lo_b, `F_GAIN_B, ((`F_FE_CH2 & 3) == 2), `F_GND_POS_B);
    if (skip > 0) skip = skip - 1;
    else begin
      if (lpk) begin ea = lp_out(cyc - LP_LAT, 0); eb = lp_out(cyc - LP_LAT, 1); n_lp = n_lp + 1; end
      else begin ea = ua[cyc & 255]; eb = ub[cyc & 255]; end
      if (raw_beat[24:17] !== ea || raw_beat[32:25] !== eb) begin
        bad = bad + 1; if (bad < 30) $display("BAD %0s cyc %0d pad %h/%h raw %h/%h exp %h/%h (acq_lp %0d single %0d)",
          lpk ? (settle_row ? "settle" : "L") : clamp_rows ? "clamp" : "arith", cyc, ha[(cyc-LAT)&255], hb[(cyc-LAT)&255], raw_beat[24:17], raw_beat[32:25], ea, eb, lpk, lps);
      end else ok = ok + 1;
      if (raw_beat[33] !== `F_INTERLEAVE && last_valid >= wr_cyc + 8) begin bad = bad + 1; $display("BAD raw.single cyc %0d", cyc); end
    end
    if (rec_valid) begin
      l0 = rec_elem[24:17]; l1 = rec_elem[32:25]; l2 = rec_elem[40:33]; l3 = rec_elem[48:41]; fmt = rec_elem[50:49];
      if (last_idx >= 0 && rec_elem[16:0] !== ((last_idx + 1) & 17'h1ffff)) begin
        bad = bad + 1; $display("BAD idx cyc %0d %0d after %0d", cyc, rec_elem[16:0], last_idx); end
      packed = `F_INTERLEAVE && !(`F_PEAK & 1) && `F_SAMPLE_DIV != 0;
      span = packed ? 2 * interval : interval;   // clocks per element
      if (skip == 0 && last_valid >= 0 && last_valid >= wr_cyc + 8) begin
        n_chk = n_chk + 1;
        if (cyc - last_valid !== span) begin
          bad = bad + 1; $display("BAD spacing cyc %0d %0d exp %0d (packed %0d)", cyc, cyc - last_valid, span, packed); end
        // every raw beat of the element (the last `span` clocks) carries the element's idx, packed
        // and its interval
        for (k = 1; k <= span; k = k + 1) begin
          if (rp[(cyc - REC_D - k) & HM][0] !== packed) begin
            bad = bad + 1; $display("BAD raw.packed cyc %0d beat -%0d exp %b", cyc, k, packed); end
          if (rp[(cyc - REC_D - k) & HM][1] !== (packed && k <= interval)) begin
            bad = bad + 1; $display("BAD raw.second cyc %0d beat -%0d exp %b", cyc, k, packed && k <= interval); end
          if (ri[(cyc - REC_D - k) & HM] !== rec_elem[16:0]) begin
            bad = bad + 1; $display("BAD raw.idx cyc %0d beat -%0d %0d rec %0d", cyc, k, ri[(cyc - REC_D - k)& HM], rec_elem[16:0]); end
        end
        if (`F_PEAK & 1) begin
          mn_a = ra[(cyc - REC_D - 1)& HM]; mx_a = mn_a; mn_b = rb[(cyc - REC_D - 1)& HM]; mx_b = mn_b;
          for (k = 1; k <= interval; k = k + 1) begin
            if ($signed(ra[(cyc - REC_D - k)& HM]) < $signed(mn_a)) mn_a = ra[(cyc - REC_D - k)& HM];
            if ($signed(ra[(cyc - REC_D - k)& HM]) > $signed(mx_a)) mx_a = ra[(cyc - REC_D - k)& HM];
            if ($signed(rb[(cyc - REC_D - k)& HM]) < $signed(mn_b)) mn_b = rb[(cyc - REC_D - k)& HM];
            if ($signed(rb[(cyc - REC_D - k)& HM]) > $signed(mx_b)) mx_b = rb[(cyc - REC_D - k)& HM];
          end
          if (fmt !== 2 || l0 !== mn_a || l1 !== mx_a || l2 !== mn_b || l3 !== mx_b) begin
            bad = bad + 1; $display("BAD peak cyc %0d fmt %0d got %h %h %h %h exp %h %h %h %h", cyc, fmt, l0, l1, l2, l3,
              mn_a, mx_a, mn_b, mx_b); end else ok = ok + 1;
        end else begin
          // DUAL / SINGLE / packed: the hi-res means (k = 0: the element's last sample, lanes as
          // before)
          kk = (`F_PEAK >> 1) & 15;
          efmt = (packed || `F_INTERLEAVE) ? 1 : 0;
          if (packed) begin e0 = wmean(cyc - REC_D - 1 - interval, kk, interval, 0); e1 = wmean(cyc - REC_D - 1, kk, interval, 0);
            o0 = wmean(cyc - REC_D - 1 - interval, k_old, interval, 0); o1 = wmean(cyc - REC_D - 1, k_old, interval, 0); end
          else begin e0 = wmean(cyc - REC_D - 1, kk, interval, 0); e1 = wmean(cyc - REC_D - 1, kk, interval, 1);
            o0 = wmean(cyc - REC_D - 1, k_old, interval, 0); o1 = wmean(cyc - REC_D - 1, k_old, interval, 1); end
          m_new = fmt === efmt && l0 === e0 && l1 === e1 && l2 === 0 && l3 === 0;
          m_old = kchg && fmt === efmt && l0 === o0 && l1 === o1 && l2 === 0 && l3 === 0;
          if (m_new && !m_old) kchg = 0;
          if (m_old && !m_new) kchg_old = kchg_old + 1;
          if (!(m_new || m_old) || kchg_old > 2) begin
            bad = bad + 1; $display("BAD %0s cyc %0d k %0d iv %0d fmt %0d got %h %h exp %h %h (old k %0d: %h %h, %0d)",
              packed ? "packed" : "elem", cyc, kk, interval, fmt, l0, l1, e0, e1, k_old, o0, o1, kchg_old);
          end else begin ok = ok + 1; if (packed) n_packed = n_packed + 1; end
        end
      end
      last_valid = cyc; last_idx = rec_elem[16:0];
    end
  end

  // change settings #1 after a negedge, then let the pipeline / element former settle. #1 in every
  // task that writes or reads what the checker (the negedge block above) reads or writes: the
  // checker of that negedge has run, the skip count starts at the next one (the order of two blocks
  // at one edge is not defined by the language)
  task set_acq(input integer div, input integer spc, input integer mode);
    begin
      @(negedge clk); #1; `F_SAMPLE_DIV = div; `F_INTERLEAVE = (spc >> 1) & 1; `F_PEAK = mode; lpk = 0;
      // interface v3 (docs/developer/46-register-map.md, "Block windows"): 0x20/0x21 = interval - 1 for every
      // mode (the MCU doubles dual PEAK)
      interval = div + 1;
      skip = 3 * 16 + LAT + 4; last_valid = -1;
    end
  endtask
  // interface v3: the MCU form of semantic limits hi / lo (signed 9) at offset off (signed 8), as
  // fw Fe::v3_clamp_rows
  function [9:0] over_thr(input [15:0] off, input [15:0] hi);
    integer h; begin h = sx(hi, 9); over_thr = ((h > 127 ? 127 : h) - sx(off, 8)) & 10'h3ff; end
  endfunction
  function [9:0] under_thr(input [15:0] off, input [15:0] lo);
    integer l; begin l = sx(lo, 9); under_thr = ((l < -128 ? -128 : l) - sx(off, 8)) & 10'h3ff; end
  endfunction
  function [7:0] clip8(input [15:0] v);
    integer x; begin x = sx(v, 9); clip8 = (x > 127 ? 127 : x < -128 ? -128 : x) & 8'hff; end
  endfunction
  task set_arith(input [15:0] off_a, off_b, hi_a, hi_b, lo_a, lo_b, gain_a, gain_b, cpl, pos_a, pos_b);
    begin
      @(negedge clk); #1; `F_ADC_OFS_A = off_a; `F_ADC_OFS_B = off_b;
      `F_OVER_THR_A = over_thr(off_a, hi_a); `F_OVER_THR_B = over_thr(off_b, hi_b);
      `F_UNDER_THR_A = under_thr(off_a, lo_a); `F_UNDER_THR_B = under_thr(off_b, lo_b);
      sem_hi_a = hi_a; sem_lo_a = lo_a; sem_hi_b = hi_b; sem_lo_b = lo_b;
      `F_CLAMP_VALS_A = {clip8(hi_a), clip8(lo_a)}; `F_CLAMP_VALS_B = {clip8(hi_b), clip8(lo_b)};
      `F_GAIN_A = gain_a; `F_GAIN_B = gain_b; `F_FE_CH1 = cpl & 3; `F_FE_CH2 = (cpl >> 2) & 3; `F_GND_POS_A = pos_a; `F_GND_POS_B = pos_b; skip = LAT + 4;
    end
  endtask
  // mode 0: all 256 codes (b reversed), 1: random
  task sweep(input integer cycles, input integer mode);
    integer i;
    begin
      for (i = 0; i < cycles; i = i + 1) begin
        @(negedge clk);
        if (mode == 0) begin adc_a = i; adc_b = 255 - i; end else begin adc_a = $random; adc_b = $random; end
      end
    end
  endtask

  // hi-res rows: acquisition {k, peak} at interval div + 1; checks resume after the element running
  // at the write (wr_cyc)
  task set_hires(input integer div, input integer spc, input integer pk, input integer kw);
    begin
      @(negedge clk); #1; `F_SAMPLE_DIV = div; `F_INTERLEAVE = (spc >> 1) & 1; `F_PEAK = (kw << 1) | (pk & 1);
      old_iv = interval; interval = div + 1; skip = LAT + 4; last_valid = -1; wr_cyc = cyc; kchg = 0; k_old = kw;
    end
  endtask
  // k change only (interval, mode kept; no settle): elements before the apply keep k_old, then the
  // new k
  task set_k(input integer kw);
    begin
      @(negedge clk); #1; k_old = (`F_PEAK >> 1) & 15; `F_PEAK = (kw << 1) | (`F_PEAK & 1); kchg = 1; kchg_old = 0;
    end
  endtask
  // random data until n more checked elements (bounded: a stall is a BAD row)
  task run_elems(input integer n);
    integer c0, lim;
    begin
      c0 = n_chk; lim = (n + 4) * 2 * interval + 2 * old_iv + 200;
      while (n_chk - c0 < n && lim > 0) begin @(negedge clk); #1; adc_a = $random; adc_b = $random; lim = lim - 1; end
      if (n_chk - c0 < n) begin bad = bad + 1; $display("BAD H checked %0d of %0d elements (iv %0d)", n_chk - c0, n, interval); end
    end
  endtask
  // next rec valid, bounded (a stalled element former must not hang the run: run_elems then FAILs)
  task wait_valid;
    integer lim;
    begin lim = 4 * interval + 100; @(posedge clk); while (!rec_valid && lim > 0) begin @(posedge clk); lim = lim - 1; end end
  endtask

  // L rows: acq_lp k at reload div, interleave spc (as set_acq), PEAK pk; the old filter drains and
  // the new one fills (2 setting registers + LP_LAT + 2 L <= FE_SETTLE_CLOCKS clocks) inside skip
  task set_lp(input integer kw, input integer div, input integer spc, input integer pk);
    begin
      @(negedge clk); #1; `F_SAMPLE_DIV = div; `F_INTERLEAVE = (spc >> 1) & 1; `F_PEAK = (kw << 5) | (pk & 1);
      lpk = kw > 4 ? 4 : kw; lps = (spc >> 1) & 1; interval = div + 1; skip = 3 * 16 + LAT + 4 + LP_LAT + 32; last_valid = -1; settle_row = 0;
    end
  endtask
  // S rows: as set_lp, but the checks start where the front end says that no old setting is left:
  // SETTLE_CLOCKS after the write, the element that leaves then is the last one that may still
  // carry an old setting (the one being formed; the record model drops it); every raw beat from
  // there on and every later element must match the new settings. Interval 1, so there is one
  // element per clock. Written #1 after the negedge: the skip count of the bench starts at the next
  // one (no race with the checker), the first checked raw beat is clock number FE_SETTLE_CLOCKS
  // after the write
  task set_lp_settle(input integer kw, input integer spc, input integer pk);
    begin
      @(negedge clk); #1;
      `F_SAMPLE_DIV = 0; `F_INTERLEAVE = (spc >> 1) & 1; `F_PEAK = (kw << 5) | (pk & 1);
      lpk = kw > 4 ? 4 : kw; lps = (spc >> 1) & 1; interval = 1; settle_row = 1;
      skip = `FE_SETTLE_CLOCKS - 1; last_valid = -1;
    end
  endtask
  // S rows of the sample path: the offset `off` (lane b: ~off) and the upper limit `hi`, with gain
  // 1.0 and no lower limit, are written `gap` clocks before the count of SETTLE_CLOCKS starts (the
  // record start, which writes acq_lp 4 and two lanes here). The sample path is not in
  // SETTLE_CLOCKS: a row written 1 clock or more before the start must have left the longest filter
  // at the first checked raw beat (the last tap of an old sample is 1 / 256 of the step)
  task set_path_settle(input integer gap, input [15:0] off, input [15:0] hi);
    begin
      @(negedge clk); #1;
      `F_ADC_OFS_A = off; `F_ADC_OFS_B = ~off; sem_hi_a = hi; sem_hi_b = hi; sem_lo_a = 16'h100; sem_lo_b = 16'h100;
      `F_OVER_THR_A = over_thr(off, hi); `F_OVER_THR_B = over_thr(~off, hi);
      `F_UNDER_THR_A = under_thr(off, 16'h100); `F_UNDER_THR_B = under_thr(~off, 16'h100);
      `F_CLAMP_VALS_A = {clip8(hi), clip8(16'h100)}; `F_CLAMP_VALS_B = {clip8(hi), clip8(16'h100)};
      `F_GAIN_A = 1024; `F_GAIN_B = 1024; `F_FE_CH1 = 0; `F_FE_CH2 = 0; `F_GND_POS_A = 0; `F_GND_POS_B = 0;
      skip = gap + `FE_SETTLE_CLOCKS;            // no check between the two writes
      repeat (gap) begin @(negedge clk); adc_a = $random; adc_b = $random; end
      #1; `F_SAMPLE_DIV = 0; `F_INTERLEAVE = 0; `F_PEAK = 4 << 5;
      lpk = 4; lps = 0; interval = 1; settle_row = 1;
      skip = `FE_SETTLE_CLOCKS - 1; last_valid = -1;
    end
  endtask
  // R rows: the interval `slow` (reload, spc 1 = interleave) runs for run_n clocks, then the reload
  // `div` is written together with the restart pulse (the record start). The element that the
  // restart cuts short may be valid up to FE_RESTART_CLOCKS after the write; the first element of
  // the new interval must follow exactly one element time later, whatever the phase of the old
  // interval and of its pair was. The element rows check the later ones. The filter stays on
  // (acq_lp 4): a change of the lane mode needs its settle time, like in set_lp_settle
  task restart_row(input integer slow, input integer spc, input integer run_n, input integer div);
    integer n, lim, clocks;
    begin
      @(negedge clk); #1; `F_SAMPLE_DIV = slow; `F_INTERLEAVE = spc; interval = slow + 1; last_valid = -1; wr_cyc = cyc;
      if (lps != spc) begin lps = spc; skip = `FE_SETTLE_CLOCKS - 1; end
      sweep(run_n, 1);
      @(negedge clk); #1; `F_SAMPLE_DIV = div; interval = div + 1; last_valid = -1; wr_cyc = cyc; restart = 1;
      @(negedge clk); #1; restart = 0;
      repeat (`FE_RESTART_CLOCKS - 1) @(negedge clk);
      clocks = ((spc && div != 0) ? 2 : 1) * (div + 1); n = 0; lim = clocks + 2500;
      while (lim > 0) begin @(negedge clk); #1; n = n + 1; lim = rec_valid ? 0 : lim - 1; end
      if (n !== clocks) begin bad = bad + 1; $display("BAD restart first element %0d clocks behind the cut one, exp %0d", n, clocks); end
      else ok = ok + 1;
      sweep(60, 1);
    end
  endtask
  // clamp rows: all 256 codes at the smallest (-2.0, the largest inverting one), 1.0 and largest
  // gain and at 1 / 1024, offsets -128, 0, 127 (lane b: 127, -1, -128), with no limits, the
  // full-range limits and narrow ones: no sum and no product may wrap
  task clamp_codes(input integer gain_no, input integer offset_no, input integer limit_no);
    reg [15:0] gain;
    reg [15:0] offset;
    reg [15:0] high;
    reg [15:0] low;
    begin
      case (gain_no) 0: gain = -2048; 1: gain = -2047; 2: gain = 1; 3: gain = 1024; default: gain = 2047; endcase
      case (offset_no) 0: offset = -128; 1: offset = 0; default: offset = 127; endcase
      case (limit_no) 0: high = 255; 1: high = 127; default: high = 100; endcase
      case (limit_no) 0: low = -256; 1: low = -128; default: low = -100; endcase
      set_arith(offset, ~offset, high, high, low, low, gain, gain, 0, 0, 0);
      sweep(280, 0);
    end
  endtask
  integer t, seed, d;
  integer gain_no;
  integer offset_no;
  integer limit_no;
  initial begin
    // default arithmetic: gain 1.0, wide limits, no offset
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 1024, 1024, 0, 0, 0);
    set_acq(0, 1, 0); sweep(600, 0);
    clamp_rows = 1;
    for (gain_no = 0; gain_no < 5; gain_no = gain_no + 1)
      for (offset_no = 0; offset_no < 3; offset_no = offset_no + 1)
        for (limit_no = 0; limit_no < 3; limit_no = limit_no + 1) clamp_codes(gain_no, offset_no, limit_no);
    // back to the default arithmetic, settled before the rows count as "arith" again
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 1024, 1024, 0, 0, 0); sweep(20, 0);
    clamp_rows = 0;
    // corner settings over all 256 codes: offset, limits (incl. lo > hi), gains (> 1
    // overflow, negative)
    set_arith(16'h0005, 16'h00fb, 16'h0050, 16'h007f, 16'h1b0, 16'h180, 1024, 1024, 0, 0, 0); sweep(600, 0);
    set_arith(16'h007f, 16'h0080, 16'h00c8, 16'h0f0, 16'h1f0, 16'h120, 2047, 1500, 0, 0, 0); sweep(600, 0);
    set_arith(16'h0000, 16'h0000, 16'h0010, 16'h0ff, 16'h020, 16'h100, 16'hf800, 16'h0fff, 0, 0, 0); sweep(600, 0);
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 900, 1300, 16'h000a, 16'h0055, 16'h00aa); sweep(600, 0);
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 1024, 1024, 16'h0006, 16'h0080, 16'h007f); sweep(600, 0);
    // rates, interleave, PEAK (random data)
    set_arith(16'h0003, 16'h00fd, 16'h0070, 16'h0ff, 16'h190, 16'h100, 1800, 1024, 0, 0, 0);
    for (t = 0; t < 12; t = t + 1) begin
      set_acq((t % 4 == 0) ? 0 : (t % 4 == 1) ? 1 : (t % 4 == 2) ? 4 : 7, (t % 3 == 2) ? 2 : 1, (t % 6) >= 3 ? 1 : 0);
      sweep(400, 1);
    end
    // random arithmetic settings, random data
    for (t = 0; t < 40; t = t + 1) begin
      set_arith($random, $random, $random, $random, $random, $random, $random, $random, $random, $random, $random);
      set_acq($random & 7, $random & 2, $random & 1); sweep(200, 1);
    end
    // P: packed SINGLE at div 5 (reload 4): lanes = consecutive group-a interval samples, idx once
    // per 2 intervals (spacing / raw.idx / idx rows above); then 250 MSa/s SINGLE (reload 0)
    // again = (a, b) per clock
    t = n_packed; set_acq(4, 2, 0); sweep(800, 1);
    if (n_packed - t < 60) begin bad = bad + 1; $display("BAD P packed elements checked %0d (exp >= 60 of 800 / 10)", n_packed - t); end else ok = ok + 1;
    set_acq(0, 2, 0); sweep(200, 1);
    $display("INFO packed SINGLE elements checked %0d", n_packed);
    set_acq(1, 0, 0); sweep(200, 1);
    // H: hi-res, default arithmetic, random data; small intervals first, then k = 0..15 at interval
    // 2^k and 2^k + 1 (DUAL), then the 1-2-5 intervals
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 1024, 1024, 0, 0, 0);
    // packed SINGLE with k: lanes = group-a means of intervals n, n + 1
    t = n_packed; set_hires(9, 2, 0, 3); run_elems(10); set_hires(15, 2, 0, 4); run_elems(10); set_hires(4, 2, 0, 1); run_elems(10);
    if (n_packed - t < 30) begin bad = bad + 1; $display("BAD H packed hi-res elements checked %0d (exp >= 30)", n_packed - t); end else ok = ok + 1;
    // PEAK with k != 0: k ignored (min/max rows above), DUAL and SINGLE; k = 15 above
    // log2(interval); reload 0
    set_hires(6, 1, 1, 2); run_elems(20); set_hires(6, 2, 1, 3); run_elems(20); set_hires(15, 1, 1, 15); run_elems(10);
    set_hires(0, 1, 1, 5); run_elems(40);
    // k change at every phase of an interval-10 element (written d clocks after a valid, d = 0..11,
    // k 3 <-> 2): every element = one k (the old one until the apply at an element end, then the
    // new one)
    set_hires(9, 1, 0, 3); run_elems(3);
    for (d = 0; d < 12; d = d + 1) begin
      wait_valid; repeat (d) @(negedge clk);
      set_k((d % 2) ? 3 : 2); run_elems(4);
      if (kchg) begin bad = bad + 1; $display("BAD H k change %0d never applied", d); end else ok = ok + 1;
    end
    // +short (verify.sh damage runs): k <= 10 and 1-2-5 <= 500 only (each damage FAILs there; the
    // long rows = the good run)
    for (t = 0; t < 16; t = t + 1) if (t <= 10 || !$test$plusargs("short")) begin   // k = t
      set_hires((1 << t) - 1, 1, 0, t); run_elems(t >= 11 ? 1 : 3);
      set_hires(1 << t, 1, 0, t); run_elems(t >= 11 ? 1 : 3);
    end
    // 1-2-5 intervals 1 .. 5000 at k = floor(log2(interval)) (the longest window inside it), DUAL;
    // packed SINGLE up to 1000 (k 13..15 at interval 2^k, 2^k + 1 above)
    for (t = 0; t < 12; t = t + 1) if (t < 9 || !$test$plusargs("short")) begin
      n = ((t % 3 == 0) ? 1 : (t % 3 == 1) ? 2 : 5) * ((t / 3 == 0) ? 1 : (t / 3 == 1) ? 10 : (t / 3 == 2) ? 100 : (t / 3 == 3) ? 1000 : 10000);
      kk = 0; while ((2 << kk) <= n) kk = kk + 1;
      set_hires(n - 1, 1, 0, kk); run_elems(n >= 1000 ? 1 : 3);
      if (n >= 2 && n <= 1000) begin set_hires(n - 1, 2, 0, kk); run_elems(3); end
    end
    $display("INFO hi-res checked elements %0d", n_chk);
    // L: acq_lp k = 1..4 and 7 (= 4), DUAL and SINGLE at 250/125 MSa/s, then slow rates, PEAK and
    // hi-res (the rec rows check rec against raw: trigger tap and record see the same filtered
    // samples); a step and the full-scale corners (sweep 0) for the rounding / range; then k = 0
    // again = the path without the low-pass (arith rows, LAT)
    set_arith(0, 0, 16'h0ff, 16'h0ff, 16'h100, 16'h100, 1024, 1024, 0, 0, 0);
    for (t = 1; t <= 5; t = t + 1) begin
      set_lp(t == 5 ? 7 : t, 0, 1, 0); sweep(300, 1); set_lp(t == 5 ? 7 : t, 0, 2, 0); sweep(300, 1);
      set_lp(t, 0, 2, 0); sweep(300, 0);
    end
    set_lp(3, 4, 1, 1); sweep(300, 1); set_lp(2, 4, 2, 0); sweep(300, 1); set_lp(4, 9, 2, 1); sweep(300, 1);
    // acq_lp 1 + hi-res k 2 at interval 7
    set_lp(1, 6, 1, 0); `F_PEAK = (1 << 5) | (2 << 1); sweep(300, 1);
    set_arith(16'h0003, 16'h00fd, 16'h0070, 16'h0ff, 16'h190, 16'h100, 1800, 1024, 16'h0008, 16'h0055, 16'h00aa);
    // GND coupling on b (constant through the filter), gain > 1 on a
    set_lp(2, 0, 2, 0); sweep(300, 1);
    set_acq(0, 1, 0); sweep(300, 1); set_acq(0, 2, 0); sweep(300, 1);
    $display("INFO acq_lp checked raw beats %0d", n_lp);
    // S (settle): k and mode changes at 250 MSa/s, checked from SETTLE_CLOCKS after the write on
    // (set_lp_settle); the longest filter (k 4) is entered from the bypass and left again; a row =
    // FE_SETTLE_CLOCKS + 24 clocks
    set_lp_settle(4, 2, 0); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // k 0 -> 4, single
    set_lp_settle(4, 1, 0); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // mode: single -> dual
    set_lp_settle(4, 1, 1); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // mode: dual -> PEAK
    set_lp_settle(1, 1, 1); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // k 4 -> 1 (PEAK)
    set_lp_settle(1, 2, 0); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // mode: PEAK -> single
    set_lp_settle(0, 2, 0); sweep(`FE_SETTLE_CLOCKS + 24, 1);   // k 1 -> 0 (bypass)
    // S, sample path (set_path_settle): offset steps of 120 codes and limit steps (none <-> -100),
    // written 1 clock before the count, then both written WRITE_GAP_MIN clocks before it (the
    // shortest distance of two bus writes)
    for (t = 0; t < 12; t = t + 1) begin
      set_path_settle(1, (t % 2) ? 16'h003c : 16'hffc4, 16'h0ff); sweep(`FE_SETTLE_CLOCKS + 24, 1);
    end
    for (t = 0; t < 4; t = t + 1) begin
      set_path_settle(1, 0, (t % 2) ? 16'h19c : 16'h0ff); sweep(`FE_SETTLE_CLOCKS + 24, 1);
    end
    set_path_settle(`WRITE_GAP_MIN, 16'hffc4, 16'h0ff); sweep(`FE_SETTLE_CLOCKS + 24, 1);
    set_path_settle(`WRITE_GAP_MIN, 16'h003c, 16'h19c); sweep(`FE_SETTLE_CLOCKS + 24, 1);
    // R (restart_row): reload 999 -> 0 at three phases of the old interval (without the restart the
    // first new element waits for the rest of it); packed SINGLE 999 -> 4 from the first and the
    // second interval of a pair; packed -> 0
    restart_row(999, 0, 1503, 0); restart_row(999, 0, 2004, 0); restart_row(999, 0, 2990, 0);
    restart_row(999, 1, 2300, 4); restart_row(999, 1, 3300, 4); restart_row(999, 1, 2300, 0);
    @(negedge clk); #1;                          // the checks of the last clock
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
endmodule
