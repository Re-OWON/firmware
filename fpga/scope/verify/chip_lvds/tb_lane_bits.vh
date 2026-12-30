  // Every bit of a lane word at its place. Mode NUMBERS: each of the 64 bits (16 lanes, 4 samples)
  // sends a number of its own in 8 words, so two bits that changed places are seen and named. The
  // ramp cannot show that alone: it repeats a fault of the picked sample and of no other. Read with
  // the snapshot (8 words) and in one record for each lane_pick 0 to 3; the INFO lines name the
  // bits that changed places.
  localparam PLACES = 32;                              // samples in one turn of the numbers
  reg [511:0] seen;                                    // the snapshot, first word in bits 63:0
  integer place;                                       // sample of the turn that is S0 of the first word
  function integer bits_wrong(input integer from); integer b; begin
    bits_wrong = 0;
    for (b = 0; b < 512; b = b + 1)
      if (seen[b] !== number_level((b % 64) / 4, from + b % 4 + 4 * (b / 64))) bits_wrong = bits_wrong + 1;
  end endfunction
  // 1 = the 8 bits that arrived for lane n, sample s are those of lane m, sample r of the word
  function shows(input integer n, input integer s, input integer m, input integer r); integer i; begin
    shows = 1;
    for (i = 0; i < 8; i = i + 1)
      if (seen[64 * i + 4 * n + s] !== number_level(m, place + r + 4 * i)) shows = 0;
  end endfunction
  task name_places; integer n, s, m, r; reg found; begin
    for (n = 0; n < 16; n = n + 1) for (s = 0; s < 4; s = s + 1) if (!shows(n, s, n, s)) begin
      found = 0;
      for (m = 0; m < 16; m = m + 1) for (r = 0; r < 4; r = r + 1) if (shows(n, s, m, r)) begin
        found = 1; $display("INFO lane bits: at lane %0d sample %0d stands lane %0d sample %0d", n, s, m, r);
      end
      if (!found) $display("INFO lane bits: at lane %0d sample %0d stands no bit of this word", n, s);
    end
  end endtask
  task lane_bit_rows; reg good1, good2; integer pick, i, n, from, best, least; begin
    mode = NUMBERS; late = 99; #500;
    wr(`R_CMD_LANE_SNAP, 16'h0001); #200;
    for (i = 0; i < 8; i = i + 1) begin
      wr(`R_LANE_PICK, i << 4);
      rd(`R_LANE_SNAP_0, seen[64 * i +: 16]); rd(`R_LANE_SNAP_1, seen[64 * i + 16 +: 16]);
      rd(`R_LANE_SNAP_2, seen[64 * i + 32 +: 16]); rd(`R_LANE_SNAP_3, seen[64 * i + 48 +: 16]);
    end
    // the turn may stand anywhere against the words of the chip: the place with the fewest wrong bits
    place = 0; least = 513;
    for (i = 0; i < PLACES; i = i + 1) begin best = bits_wrong(i); if (best < least) begin least = best; place = i; end end
    $display("INFO lane bits: S0 of the snapshot is sample %0d of the turn, %0d of 512 bits wrong", place, least);
    if (least != 0) name_places;
    chk(least == 0, "lane bits: the snapshot has a bit of a lane at another place");
    // an element of the record is sample `pick` of a word, so its place in the turn is known modulo 4
    good1 = 1; good2 = 1;
    for (pick = 0; pick < 4; pick = pick + 1) begin
      wr(`R_LANE_PICK, pick); record(0, 16); wrong = 257;
      for (from = (place + pick) % 4; from < PLACES; from = from + 4) begin
        wrong1 = 0; wrong2 = 0;
        for (i = 0; i < 16; i = i + 1) for (n = 0; n < 8; n = n + 1) begin
          if (ch1[i][n] !== number_level(n, from + 4 * i)) wrong1 = wrong1 + 1;
          if (ch2[i][n] !== number_level(n + 8, from + 4 * i)) wrong2 = wrong2 + 1;
        end
        if (wrong1 + wrong2 < wrong) begin wrong = wrong1 + wrong2; best = wrong1; least = wrong2; end
      end
      if (!record_ok || wrong != 0) $display("INFO lane bits: lane_pick %0d, record %0s, %0d / %0d of 128 bits wrong",
                                             pick, record_ok ? "taken" : "not taken", best, least);
      good1 = good1 && record_ok && best == 0; good2 = good2 && record_ok && least == 0;
    end
    chk(good1, "lane bits: a record of CH1 has a bit of a lane at another place");
    chk(good2, "lane bits: a record of CH2 has a bit of a lane at another place");
    wr(`R_LANE_PICK, 16'h0000); mode = RAMP;
  end endtask
