  // CH2 alone, `interleave` = 1, on the ramp: its samples are those of group B alone (n ^ 55h), two
  // per element. At reload 0 they are 4 ns apart, places 0 and 2 of the lane word in turn. At reload 1
  // each interval of two core clocks gives one, always place 0: the setting of a 64K record.
  localparam SOLO_WORDS = 1024;
  task one_channel_record(input integer reload, input integer ring_log2, input integer step, output integer errors);
    integer ring; reg [15:0] element; reg [7:0] count, before; reg [1:0] place; begin
    ring = 32768 >> ring_log2;
    wr(`R_CMD_LANE_SNAP, 16'h0001); #200; rd(`R_LANE_SNAP_2, q); place = {q[4], q[0]} ^ 2'b01;
    record_setup;
    wr(`R_CH_ENABLE, 16'h0002); wr(`R_INTERLEAVE, 16'h0001); wr(`R_SAMPLE_RELOAD_LO, reload);
    wr(`R_TRIG_HI_CH2, 16'h0010); wr(`R_TRIG_LO_CH2, 16'hFFF0); wr(`R_TRIG_SOURCE, 16'h0001);
    wr(`R_RING_LOG2, ring_log2); wr(`R_PRE, ring - 1 - POST);
    // from the oldest element on
    wr(`R_WIN_OFFSET, -2 * (ring - 1 - POST)); wr(`R_WIN_WORDS, SOLO_WORDS);
    wr(`R_CMD_RUN_HOLD, 16'h0001); wr(`R_CMD_ARM, 16'h0001);
    q = 0; k = 0; while (q[0] !== 1'b1 && k < 2000) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    errors = q[1:0] === 2'b11 ? 0 : 1;
    wr(`R_CMD_TAKE, 16'h0001);
    q = 0; k = 0; while (q[4] !== 1'b1 && k < 100) begin #1000; rd(`R_STATUS, q); k = k + 1; end
    if (q[4] !== 1'b1) errors = errors + 1;
    rd(`R_TAKE_LEN, q); if (q !== ring) errors = errors + 1;
    for (w = 0; w < 2 * SOLO_WORDS; w = w + 1) begin
      if (w % 2 == 0) rd(`R_RECORD_FIFO, element);
      count = (w % 2 ? element[15:8] : element[7:0]) ^ 8'h55;
      if (w > 0 && count !== ((before + step) & 8'hff)) errors = errors + 1;
      if (count[0] !== place[0] || (reload != 0 && count[1] !== place[1])) errors = errors + 1;
      before = count;
    end
    $display("INFO one channel: reload %0d, take_len %0d, %0d errors, last sample %h", reload, q, errors, before);
  end endtask
  task one_channel_rows; begin
    one_channel_record(0, 4, 2, wrong);
    chk(wrong == 0, "one channel: CH2 at 250 MSa/s is not the ramp of group B");
    one_channel_record(1, 0, 8, wrong);
    chk(wrong == 0, "one channel: CH2 at 64K is not the ramp of group B");
  end endtask
