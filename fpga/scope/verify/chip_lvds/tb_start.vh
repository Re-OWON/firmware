  // Start with the ADC silent: what the MCU needs answers without link_clk, a word leaves on each
  // set-up bus as written, and the link locks when link_clk comes.
  task start_rows; begin
    // the core leaves its reset by PLL3 alone
    q = 0; k = 0; while (q[0] !== 1'b1 && k < 1000) begin #1000; rd(`R_FPGA_READY, q); k = k + 1; end
    chk(q[0] === 1'b1, "start: fpga_ready waits for the link");
    rd(`R_IMAGE_ID, q); chk(q === `IMAGE_ID, "start: image_id without link_clk");
    rd(`R_MAP_REV, q);  chk(q === `MAP_REV, "start: map_rev without link_clk");
    rd(`R_IMAGE_KIND, q); chk(q[15:8] === 8'h01, "start: the board code in image_kind");
    rd(`R_BUILD, q); chk(q === `BUILD, "start: build without link_clk");
    n0 = n_clk0; n1 = n_clk1; #1000;
    chk(n_clk0 - n0 >= 499 && n_clk0 - n0 <= 501 && n_clk1 - n1 >= 499 && n_clk1 - n1 <= 501,
        "start: the clocks to the ADC are not 500 MHz");
    // all this with link_reset = 1; bit 1 (the DAC clock) alone does not stop them
    wr(`R_SLEEP, 16'h0001); #100; n0 = n_clk0; n1 = n_clk1; #1000;
    chk(n_clk0 == n0 && n_clk1 == n1 && {adc_clk0, adc_clk1} === 2'b00, "sleep: the clocks to the ADC run or stand high");
    wr(`R_SLEEP, 16'h0002); #100; n0 = n_clk0; n1 = n_clk1; #1000;
    chk(n_clk0 - n0 >= 499 && n_clk0 - n0 <= 501 && n_clk1 - n1 >= 499 && n_clk1 - n1 <= 501,
        "sleep: the clocks to the ADC do not come back with bit 0 = 0");
    wr(`R_SLEEP, 16'h0000);
    chk({line_r5, line_r7, line_p7} === 3'b111, "start: levels of the link lines at power-up");
    wr(`R_LINK_CTL, 16'h0005); #100;
    chk({line_r5, line_r7, line_p7} === 3'b010, "start: line_p7 does not follow link_ctl");
    wr(`R_LINK_CTL, 16'h0009); #100;
    chk({line_r5, line_r7, line_p7} === 3'b001, "start: line_r7 does not follow link_ctl");
    wr(`R_LINK_CTL, 16'h0003); #100;
    chk({line_r5, line_r7, line_p7} === 3'b100, "start: line_r5 does not follow link_ctl");
    // a word for each half, one for the clock chip; the bits differ in every byte
    send24(24'hA5C31E, 2'b01); rd(`R_LINK_STATUS, q); chk(q[4:3] === 2'b01, "start: link_status does not show the frame on S24");
    sent(3);
    chk(n24 == 1 && bits24 == 24 && word24 === 24'hA5C31E, "S24: the word is not the one written");
    chk(half24 === 2'b01, "S24: the word for T5 has another select line");
    send24(24'h29017E, 2'b10); sent(3);
    chk(n24 == 2 && bits24 == 24 && word24 === 24'h29017E && half24 === 2'b10, "S24: the word for P6");
    bits32 = 0; wr(`R_SETUP32_LO, 16'h3C5A); wr(`R_SETUP32_HI, 16'hB187);
    rd(`R_LINK_STATUS, q); chk(q[4:3] === 2'b10, "start: link_status does not show the frame on S32");
    sent(4);
    chk(n32 == 1 && bits32 == 32 && word32 === 32'hB1873C5A, "S32: the word is not the one written");
    // released without link_clk: no lock, no other bit
    link_start;
    chk(line_r5 === 1'b1, "start: the release of link_reset moves line_r5");
    chk(q === 16'h0000, "link: link_status without link_clk is not 0");
    rd(`R_LANE_SNAP_0, q); chk(q === 16'h0000, "link: a lane row without link_clk is not 0");
    rd(`R_LINK_RATE, q); chk(q === 16'h8000, "link: link_rate without link_clk is not the lower limit");
    adc_on = 1; link_start;
    chk(q === 16'h0001, "link: no clean lock on link_clk (link_status)");
    rd(`R_FPGA_READY, q); chk(q[0] === 1'b1, "link: the lock of PLL0 moved fpga_ready");
  end endtask
