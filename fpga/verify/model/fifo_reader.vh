// The bus side of the FIFO port (docs/developer/47-record-contract.md, "Window and FIFO") for tb_prefetch.v
// and tb_readout.v, included after reader_bench.vh. Step: words COUNT BURST GAP LIMIT WORD...: the
// next COUNT words. The first BURST are there without waiting, each later one within LIMIT clocks.
// GAP = clocks between two pops; ffff: `pop` is 1 in every clock, also without a word.
  wire fifo_valid; wire [15:0] fifo_data; reg fifo_pop = 0;
  reg [15:0] word_count, burst, gap, word; reg [31:0] word_limit; integer w, waited; reg late;

  task read_words;
    begin
      got = $fscanf(file, "%h %h %h %h", word_count, burst, gap, word_limit); expect_fields(4); late = 0;
      for (w = 0; w < word_count; w = w + 1) begin
        got = $fscanf(file, "%h", word); expect_fields(1); waited = 0;
        while (fifo_valid !== 1 && waited < word_limit) begin
          fifo_pop = gap == 16'hffff; tick; waited = waited + 1;
        end
        if (w < burst && waited != 0) late = 1;
        if (fifo_valid !== 1) fail("no word", fifo_valid, 1); else check("word", fifo_data, word);
        fifo_pop = 1; tick; fifo_pop = 0;
        if (gap != 16'hffff) repeat (gap) tick;
      end
      if (burst != 0) check("burst", late, 0);
    end
  endtask
