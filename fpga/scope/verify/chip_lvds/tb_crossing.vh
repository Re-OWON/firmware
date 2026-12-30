  // The crossing from the clock of the lanes to the core. 100 ppm move the store by one word per
  // 80 us, and it has room for one to three.
  task crossing_rows; begin
    #400000 rd(`R_LINK_STATUS, q);
    chk(q === 16'h0001, "crossing: link_clk made from adc_clk0 and link_status is not a clean lock");
    // equal within the one word that a window may begin or end late
    q = 16'h8000; k = 0;
    while (q !== 16'h0000 && q !== 16'h0001 && q !== 16'hffff && k < 1100) begin #1000; rd(`R_LINK_RATE, q); k = k + 1; end
    chk(k < 1100, "crossing: link_clk made from adc_clk0 and link_rate is not 0");
    own_half = 1.0001; own_on = 1; link_start;
    k = 0; while (q[2] !== 1'b1 && k < 400) begin #1000; rd(`R_LINK_STATUS, q); k = k + 1; end
    $display("INFO crossing: 100 ppm off, link_status %h after %0d polls", q, k);
    chk(q === 16'h0005, "crossing: link_clk 100 ppm off and slip reads 0");
    own_on = 0; link_start;
    chk(q === 16'h0001, "crossing: slip stays after a restart of the link");
  end endtask
