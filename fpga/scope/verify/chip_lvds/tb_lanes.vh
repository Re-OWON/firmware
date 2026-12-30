  // Lane check: rows lane_align_a / _b after a clear and 3 us (375 words). Bit k = lane k does not
  // turn over together with lane 0 of its group, bit 8 = lane 0 turns over.
  reg [15:0] align_a, align_b;
  task lane_check(input integer new_mode, input integer late_lane); begin
    mode = new_mode; late = late_lane; #500;
    wr(`R_CMD_LANE_CLEAR, 16'h0001); #3000;
    rd(`R_LANE_ALIGN_A, align_a); rd(`R_LANE_ALIGN_B, align_b);
  end endtask
  task lane_rows; begin
    lane_check(PATTERN, 99);
    chk(align_a === 16'h0100 && align_b === 16'h0100, "lane check: good lanes do not read as good");
    lane_check(PATTERN, 3);
    chk(align_a === 16'h0108 && align_b === 16'h0100, "lane check: a late lane of group A is not named alone");
    lane_check(PATTERN, 13);
    chk(align_a === 16'h0100 && align_b === 16'h0120, "lane check: a late lane of group B is not named alone");
    // lane 0 of a ramp turns over at every sample, the others less often
    lane_check(RAMP, 99);
    chk(align_a === 16'h01FE && align_b === 16'h01FE, "lane check: a ramp reads as good lanes");
  end endtask
