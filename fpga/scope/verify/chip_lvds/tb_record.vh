  // Records of a ramp on the lanes, read over the bus: group A = n, group B = n ^ 55h, n counts the
  // samples at 500 MSa/s. The core takes one of four, so the code of a channel grows by 4 per
  // element, and its two low bits name the place of the sample in its lane word.
  // Ring of 2048 elements, exactly POST after the trigger element. The trigger waits for AT elements
  // before it, so the ring is full.
  localparam RING = 2048, POST = 536, AT = RING - 1 - POST;
  reg [7:0] ch1 [0:RING - 1], ch2 [0:RING - 1];
  reg record_ok;                                       // it ended by its trigger and was handed over
  integer w, wrong, wrong1, wrong2, first_place;       // first_place: S0 of the snapshot, modulo 4
  // both channels at every sample, front end neutral, rising edge of CH1 at +16, one record: the
  // values of chip/tb_chip.v, task adc_rows
  task record_setup; begin
    wr(`R_ADC_OFS_A, 16'h0000); wr(`R_OVER_THR_A, 16'h007F); wr(`R_UNDER_THR_A, 16'hFF80); wr(`R_CLAMP_VALS_A, 16'h7F80);
    wr(`R_ADC_OFS_B, 16'h0000); wr(`R_OVER_THR_B, 16'h007F); wr(`R_UNDER_THR_B, 16'hFF80); wr(`R_CLAMP_VALS_B, 16'h7F80);
    wr(`R_GAIN_A, 16'd1024); wr(`R_GND_POS_A, 16'h0000); wr(`R_FE_CH1, 16'h0001);
    wr(`R_GAIN_B, 16'd1024); wr(`R_GND_POS_B, 16'h0000); wr(`R_FE_CH2, 16'h0001);
    wr(`R_CH_ENABLE, 16'h0003); wr(`R_SAMPLE_RELOAD_LO, 16'h0000); wr(`R_SAMPLE_RELOAD_HI, 16'h0000);
    wr(`R_INTERLEAVE, 16'h0000); wr(`R_PEAK, 16'h0000); wr(`R_SEQUENCE, 16'h0000);
    wr(`R_RING_LOG2, 16'd4); wr(`R_PRE, AT); wr(`R_POST, POST);
    wr(`R_TRIG_HI_CH1, 16'h0010); wr(`R_TRIG_LO_CH1, 16'hFFF0); wr(`R_TRIG_LEVEL_MODE, 16'h0000);
    wr(`R_TRIG_SOURCE, 16'h0000); wr(`R_TRIG_SLOPE, 16'h0000); wr(`R_TRIG_SWEEP, 16'h0002); wr(`R_TRIG_TYPE, 16'h0000);
    wr(`R_ZIP_M1, 16'h0000); wr(`R_ROLL, 16'h0000); wr(`R_STOP_REQ, 16'h0000); wr(`R_RUN, 16'h0001);
  end endtask
  // one record; `words` elements from the trigger element + `offset` on go to ch1 and ch2
  task record(input integer offset, input integer words); begin
    wr(`R_WIN_OFFSET, offset); wr(`R_WIN_WORDS, words);
    wr(`R_CMD_RUN_HOLD, 16'h0001); wr(`R_CMD_ARM, 16'h0001);
    q = 0; k = 0; while (q[0] !== 1'b1 && k < 80) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    record_ok = q[1:0] === 2'b11;
    wr(`R_CMD_TAKE, 16'h0001);
    q = 0; k = 0; while (q[4] !== 1'b1 && k < 40) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    record_ok = record_ok && q[4] === 1'b1;
    for (w = 0; w < words; w = w + 1) begin rd(`R_RECORD_FIFO, q); {ch2[w], ch1[w]} = q; end
  end endtask

  // lane_pick 0 to 7 with a short record each; the snapshot says which sample is S0
  task pick_rows; reg [63:0] snap; reg [7:0] s [0:3], t [0:3]; integer pick, i; reg [7:0] a, b; begin
    mode = RAMP; late = 99; #500;
    wr(`R_CMD_LANE_SNAP, 16'h0001); #200;
    rd(`R_LANE_SNAP_0, snap[15:0]); rd(`R_LANE_SNAP_1, snap[31:16]);
    rd(`R_LANE_SNAP_2, snap[47:32]); rd(`R_LANE_SNAP_3, snap[63:48]);
    for (i = 0; i < 32; i = i + 1) begin s[i % 4][i / 4] = snap[i]; t[i % 4][i / 4] = snap[32 + i]; end
    wrong = (^snap === 1'bx) ? 1 : 0;
    for (i = 0; i < 4; i = i + 1) if (s[i] !== ((s[0] + i) & 8'hff) || t[i] !== (s[i] ^ 8'h55)) wrong = wrong + 1;
    $display("INFO lane_snap: group A %h %h %h %h, group B %h %h %h %h", s[0], s[1], s[2], s[3], t[0], t[1], t[2], t[3]);
    chk(wrong == 0, "lane_snap: not 4 samples in a row, S0 first");
    first_place = s[0] % 4;
    record_setup;
    for (pick = 0; pick < 8; pick = pick + 1) begin
      wr(`R_LANE_PICK, pick); record(0, 8);
      chk(record_ok, "record: it does not end by its trigger or is not handed over");
      wrong1 = 0; wrong2 = 0;
      for (i = 0; i < 8; i = i + 1) begin
        {a, b} = pick < 4 ? {ch1[i], ch2[i]} : {ch2[i], ch1[i]};
        if (b !== (a ^ 8'h55)) wrong2 = wrong2 + 1;
        if (a[1:0] !== ((first_place + pick) & 3)) wrong1 = wrong1 + 1;
      end
      // with the groups on the wrong channels the low bits say nothing
      if (pick < 4) chk(wrong1 == 0, "lane_pick: the record holds another sample of the word");
      else chk(wrong1 == 0 && wrong2 == 0, "lane_pick: bit 2 does not swap the groups");
    end
    wr(`R_LANE_PICK, 16'h0000);
  end endtask

  // the whole ring, oldest element first. A loss of 64 elements in one piece would not show
  task ramp_record; begin
    record(-AT, RING); wrong1 = 0; wrong2 = 0;
    for (w = 0; w < RING; w = w + 1) begin
      if (ch1[w][1:0] !== first_place[1:0] || (w > 0 && ch1[w] !== ((ch1[w - 1] + 4) & 8'hff))) wrong1 = wrong1 + 1;
      if (ch2[w] !== (ch1[w] ^ 8'h55)) wrong2 = wrong2 + 1;
    end
    rd(`R_TAKE_LEN, q);
    $display("INFO ramp record: %0d elements, %0d / %0d wrong, around the trigger %h %h %h", q, wrong1, wrong2, ch1[AT - 1], ch1[AT], ch1[AT + 1]);
    chk(record_ok && q == RING && wrong1 == 0, "ramp record: CH1 has a code lost, doubled or out of order");
    chk(record_ok && wrong2 == 0, "ramp record: CH2 is not the same sample as CH1");
    chk(ch1[AT] >= 8'd16 && ch1[AT] < 8'd20, "ramp record: the trigger element is not the first code from 16 on");
  end endtask
