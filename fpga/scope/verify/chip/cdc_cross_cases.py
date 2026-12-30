"""The cases of `cdc_cross_check.py --selftest`: damages of the design per board (DAMAGES) and texts
of small chips (TEXTS). Constants only."""
# (name, file, old, new, expected text of the failure): the damages of the board HDS307S, then
# those of the LVDS board
DAMAGES = {"hds307s": [
    ("core signal read in an m.d.lcd statement of compose.py", "compose.py",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1) ^ self.settings.ref_show[0])", "without a cdc.py cell and without a row: /u_core/compose/hpos"),
    ("core signal left of an unsigned compare in an m.d.lcd statement of compose.py", "compose.py",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))",
     "m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1) ^ (self.settings.shot_start <= 2))", "without a cdc.py cell and without a row: /u_core/compose/hpos"),
    ("XOR of the two sleep bits of the facade into the input of adc_sleep_sync", "pads.py",
     "cross_flag(m, self.sleep.sleep_adc, adc_asleep,", "cross_flag(m, self.sleep.sleep_adc ^ self.sleep.sleep_dac, adc_asleep,",
     "sources changed: /u_pads/adc_sleep_sync/stage0 reads /u_core/facade/r_sleep, row says /u_core/facade/r_sleep[0]"),
    ("a second register of the same domain in the lcd statement of a listed sink (capturing)", "compose.py",
     "m.d.lcd += [capturing.eq(1), count.eq(count + 1)]", "m.d.lcd += [capturing.eq(1 ^ self.settings.ref_show[0]), count.eq(count + 1)]",
     "sources changed: /u_core/compose/capturing reads "),
], "hds2102_ls": [
    ("logic of two registers and not one register on the reset of the clock pads of the ADC", "link_pads.py",
     "rst=self.adc_clock_off)", "rst=self.adc_clock_off | self.link_reset)",
     "sources changed: /u_pads/pad_iol4_r_x40y41_2 reads "),
    ("the snapshot takes the lane registers and not the word behind the store", "lvds_capture.py",
     "self.cmd_lane_snap, word_core, self.snap_word", "self.cmd_lane_snap, self.lanes, self.snap_word",
     "without a cdc.py cell and without a row: /u_link/capture/snap (core) <- lane_word"),
    ("the read count follows the write count without Gray code", "lvds_capture.py",
     'written = cross_count(m, "write_count", write_next, "lane_word", "sync")',
     'written = Signal(COUNT_BITS)\n        cross_flag(m, write_count, written, "sync", name="write_count_sync")',
     "sources changed: /u_link/capture/write_count_sync/stage0 reads /u_link/capture/write_count, row says"),
    ("link_up reads the lock output of PLL0 without lock_sync", "lvds_capture.py",
     "link_up.eq(settled & ~quiet[-1])", "link_up.eq(settled & self.pll0_lock & ~quiet[-1])",
     "without a cdc.py cell and without a row: /u_link/capture/link_up (core) <- async"),
]}
# the first case damages the clock pads of the ADC, which this board has not
# and its lane registers are in the domain `lane_pad`
DAMAGES["hds2202_ls"] = [row[:4] + (row[4].replace("snap (core) <- lane_word", "snap (core) <- lane_pad"),)
                         for row in DAMAGES["hds2102_ls"][1:]] + [
    ("the word store takes the later pad word straight from the lane registers and not from `pair`", "lvds_capture.py",
     "return pair\n", "return Cat(pair[:WORD], self.lanes)\n",
     "sources changed: /u_link/capture/store_write__data reads /u_link/capture/pair[63:0],/u_pads/$23,"),
]

# Texts of small chips in the form of the emit (chip.v: clocked blocks `always @(posedge clk)`,
# `assign \$n  = a <= 2'h2;` as in the compose lcd statements, a synchroniser module as
# `ps_load_sync.ff_sync`, a primitive as `EG_LOGIC_ODDR ... dacq_d0`, a DFF as `DFF ...
# \compose_released$225`). clk_a and clk_b are pins without a driver = two clock domains; the table
# is empty, so every crossing that is not a synchroniser cell of one bit must be reported. TEXTS
# rows: (name, text between the declarations and endmodule, modules after the top, expected text of
# a failure or None = the chip passes, optional: the table, default no rows)
TEXT_TOP = "hds307s_fpga"
TOP = """module \\hds307s_fpga (clk_a, clk_b, x);
  input clk_a;
  wire clk_a;
  input clk_b;
  wire clk_b;
  input x;
  wire x;
  reg [3:0] ra = 4'h0;
  reg [3:0] rb = 4'h0;
  reg rf = 1'h0;
  reg rg = 1'h0;
  reg rc = 1'h0;
  reg rd = 1'h0;
  wire \\$n ;
  wire w1;
  wire w2;
  always @(posedge clk_a)
    ra <= { x, x, x, x };
  always @(posedge clk_a)
    rf <= x;
  always @(posedge clk_a)
    rg <= ~x;
%s
endmodule
%s"""
SYNC = """
(* generator = "Amaranth" *)
module \\hds307s_fpga.bus_sync (clk, i, stage1);
  input clk;
  wire clk;
  input %(w)s i;
  wire %(w)s i;
  output %(w)s stage1;
  reg %(w)s stage1 = %(z)s;
  reg %(w)s stage0 = %(z)s;
  always @(posedge clk)
    stage0 <= i;
  always @(posedge clk)
    stage1 <= stage0;
endmodule
"""
SYNC1, SYNC4 = SYNC % {"w": "", "z": "1'h0"}, SYNC % {"w": "[3:0]", "z": "4'h0"}
SYNCSEL = """
(* generator = "Amaranth" *)
module \\hds307s_fpga.sel_sync (clk, i, stage1);
  input clk;
  wire clk;
  input [1:0] i;
  wire [1:0] i;
  output stage1;
  reg stage1 = 1'h0;
  reg stage0 = 1'h0;
  always @(posedge clk)
    stage0 <= i[0];
  always @(posedge clk)
    stage1 <= stage0;
endmodule
"""
ROW = "/rc\tclk_b\tclk_a\t%s\ta row of the text cases\n"
ROWU = "/u/stage0\tclk_b\tclk_a\t%s\ta row of the text cases\n"
IDDRX2 = ("  EG_LOGIC_IDDRx2 #(\n    .ASYNCRST(\"ENABLE\")\n  ) pad_lane (\n    .d(x),\n    .pclk(clk_a),\n    .q0(w1),\n"
          "    .rst(1'h0),\n    .sclk(clk_b)\n  );\n  always @(posedge %s)\n    rc <= w1;")
ROWP = "read port\tclk_b\tclk_a\t%s\ta row of the text cases\n"
MEM = """  reg [3:0] mem [1:0];
  reg [3:0] _0_;
  reg [3:0] _7_;
  always @(posedge clk_a)
    mem[x] <= ra;
  always @(posedge clk_b) begin
    %s
  end"""
SELINST = "  \\hds307s_fpga.sel_sync  u (\n    .clk(clk_b),\n    .i(%s),\n    .stage1(w1)\n  );"
TEXTS = [
    ("a register read in another clock (the sample every case below departs from)", "  always @(posedge clk_b)\n    rc <= rf;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("a register of the negative edge of another clock", "  always @(negedge clk_b)\n    rc <= rf;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("a register of the same clock passes", "  always @(posedge clk_b)\n    rc <= rd;\n  always @(posedge clk_b)\n    rd <= x;", "", None),
    ("unsigned compare, register on the left of <= in an assign", "  assign \\$n  = ra <= 4'h2;\n  always @(posedge clk_b)\n    rc <= \\$n ;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("unsigned compare, register on the right of <= in an assign", "  assign \\$n  = 4'h2 <= ra;\n  always @(posedge clk_b)\n    rc <= \\$n ;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("unsigned compare after the nonblocking assignment", "  always @(posedge clk_b)\n    rc <= ra <= 4'h2;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("concatenation on the left of an assign", "  assign { w1, w2 } = rf;\n  always @(posedge clk_b)\n    rc <= w1;", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("concatenation on the left of <=", "  always @(posedge clk_b)\n    { rc, rd } <= { rf, rg };", "",
     "crossing without a cdc.py cell and without a row: /rc"),
    ("an assignment target of a form the parser does not know", "  always @(posedge clk_b)\n    ( rc ) <= rf;", "", "cannot parse"),
    ("a one bit register of the other clock into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(rf),\n    .stage1(w1)\n  );",
     SYNC1, None),
    ("a bus into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(ra),\n    .stage1(w1)\n  );", SYNC4,
     "needs a row: /u/stage0"),
    ("logic of two registers into a synchroniser cell", "  \\hds307s_fpga.bus_sync  u (\n    .clk(clk_b),\n    .i(rf | rg),\n    .stage1(w1)\n  );",
     SYNC1, "needs a row: /u/stage0"),
    ("a net of the other clock on the reset pin of a DDR output", "  EG_LOGIC_ODDR #(\n    .ASYNCRST(\"ENABLE\")\n  ) dacq_d0 (\n    .clk(clk_b),\n"
     "    .d0(1'h0),\n    .d1(1'h0),\n    .q(w1),\n    .rst(rf)\n  );", "", "crossing without a cdc.py cell and without a row: /dacq_d0"),
    ("a net of the other clock on the enable pin of a DFF", "  (* keep = 1 *)\n  DFF #(\n    .CLKMUX(\"CLK\"),\n    .REGSET(\"RESET\")\n  ) ffce  (\n"
     "    .CE(rf),\n    .CLK(clk_b),\n    .D(rd),\n    .Q(w1)\n  );", "", "crossing without a cdc.py cell and without a row: /ffce"),
    ("a net of the same clock on the reset pin of a DDR output", "  EG_LOGIC_ODDR #(\n    .ASYNCRST(\"ENABLE\")\n  ) dacq_d0 (\n    .clk(clk_b),\n"
     "    .d0(1'h0),\n    .d1(1'h0),\n    .q(w1),\n    .rst(rd)\n  );\n  always @(posedge clk_b)\n    rd <= x;", "", None),
    ("a 1:4 input register read on its bit clock", IDDRX2 % "clk_b", "", "crossing without a cdc.py cell and without a row: /rc (clk_b) <- clk_a"),
    ("a 1:4 input register read on its word clock", IDDRX2 % "clk_a", "", None),
    ("a row with the register of its crossing", "  always @(posedge clk_b)\n    rc <= rf;", "", None, ROW % "/rf"),
    ("a second register of the same clock in the crossing of a row", "  always @(posedge clk_b)\n    rc <= rf ^ rg;", "",
     "sources changed: /rc reads /rf,/rg, row says /rf; not in the row: /rg", ROW % "/rf"),
    ("another register than the row names", "  always @(posedge clk_b)\n    rc <= rg;", "",
     "sources changed: /rc reads /rg, row says /rf; not in the row: /rg; in the row only: /rf", ROW % "/rf"),
    ("a row with the bit of its crossing", "  always @(posedge clk_b)\n    rc <= ra[1];", "", None, ROW % "/ra[1]"),
    ("a second bit of the register in the crossing of a row", "  always @(posedge clk_b)\n    rc <= ra[1] ^ ra[2];", "",
     "sources changed: /rc reads /ra[2:1], row says /ra[1]", ROW % "/ra[1]"),
    ("the row says the whole register, the sink reads one bit", "  always @(posedge clk_b)\n    rc <= ra[1];", "",
     "sources changed: /rc reads /ra[1], row says /ra", ROW % "/ra"),
    ("the bit through a copy of a slice and a port select", "  assign w2 = ra[3:2];\n" + SELINST % "w2", SYNCSEL, None, ROWU % "/ra[2]"),
    ("a port select of a slice", SELINST % "ra[3:1]", SYNCSEL,
     "sources changed: /u/stage0 reads /ra[1], row says /ra", ROWU % "/ra"),
    ("two rows for the same sink", "  always @(posedge clk_b)\n    rc <= rf;", "", "2 rows for the same sink: rc", ROW % "/rf" * 2),
    ("a memory read port with the row of its memory", MEM % "_0_ <= mem[x];", "", None, ROWP % "/mem"),
    ("the same read port with another emit number and an enable", MEM % "if (rd) _7_ <= mem[x];", "", None, ROWP % "/mem"),
    ("a memory read port without a row", MEM % "_0_ <= mem[x];", "", "without a row: read port of /mem"),
    ("a row by the emit number of the read port", MEM % "_0_ <= mem[x];", "", "without a row: read port of /mem",
     (ROW % "/mem").replace("/rc", "/_0_")),
    ("logic behind the memory in the read register", MEM % "_0_ <= mem[x] ^ 4'h1;", "", "without a row: /_0_", ROWP % "/mem"),
    ("another register of the other clock at the read port", MEM % "_0_ <= mem[rf];", "", "without a row: /_0_", ROWP % "/mem"),
    ("a named register that reads the memory", MEM % "rc <= mem[x];", "", "without a row: /rc", ROWP % "/mem"),
    ("a second read port of the memory of a row", MEM % "_0_ <= mem[x];" + "\n  always @(posedge clk_b)\n    _7_ <= mem[rd];", "",
     "more than one crossing at a read port of /mem", ROWP % "/mem"),
    ("a memory in two read port rows", MEM % "_0_ <= mem[x];", "", "2 rows for the same sink: read port of /mem", ROWP % "/mem" * 2),
    ("a memory in a row without a crossing", MEM % "_0_ <= mem[x];", "", "stale row (no such crossing any more): read port of /rom",
     ROWP % "/mem,/rom"),
]
