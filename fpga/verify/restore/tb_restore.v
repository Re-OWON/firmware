// Testbench of the restore chip on its pins (docs/developer/43-top.md, "Restore image"), with the models of
// the hard blocks in toolchain/sim. Board side: a 10 MHz oscillator and the MCU bus; the board
// swaps data bits 13 and 14 on the way to the pads. restore.vh: names and numbers from the sources
// (mk_restore_vh.py). +frame=FILE writes one frame of the LCD pins (README.md).
// Last line RESULT ok=<checks passed> bad=<checks failed>, or TIMEOUT for a void run.
`timescale 1ns/1ps
`include "restore.vh"
module tb;
  reg clk_in = 0;
  always #50 clk_in = ~clk_in;
  reg ne0 = 1, nwe = 1, noe = 1, drive = 0;
  reg [7:0] addr = 0;
  reg [15:0] wdata = 0;
  wire [15:0] bus = drive ? wdata : 16'hzzzz;        // MCU side, MCU bit order
  wire lcd_pclk, out20;
  wire [19:0] lcd;                                   // lcd_<n> pads
  wire `LEVEL_PINS;
  hds307s_fpga dut (
    .clk_in(clk_in),
    .exmc_a16(addr[0]), .exmc_a17(addr[1]), .exmc_a18(addr[2]), .exmc_a19(addr[3]),
    .exmc_a20(addr[4]), .exmc_a21(addr[5]), .exmc_a22(addr[6]), .exmc_a23(addr[7]),
    .exmc_ne0(ne0), .exmc_nwe(nwe), .exmc_noe(noe),
    .exmc_d0(bus[0]), .exmc_d1(bus[1]), .exmc_d2(bus[2]), .exmc_d3(bus[3]), .exmc_d4(bus[4]),
    .exmc_d5(bus[5]), .exmc_d6(bus[6]), .exmc_d7(bus[7]), .exmc_d8(bus[8]), .exmc_d9(bus[9]),
    .exmc_d10(bus[10]), .exmc_d11(bus[11]), .exmc_d12(bus[12]), .exmc_d13(bus[14]),
    .exmc_d14(bus[13]), .exmc_d15(bus[15]),
    .lcd_pclk(lcd_pclk), .lcd_0(lcd[0]), .lcd_1(lcd[1]), .lcd_2(lcd[2]), .lcd_3(lcd[3]), .lcd_4(lcd[4]),
    .lcd_5(lcd[5]), .lcd_6(lcd[6]), .lcd_7(lcd[7]), .lcd_8(lcd[8]), .lcd_9(lcd[9]), .lcd_10(lcd[10]),
    .lcd_11(lcd[11]), .lcd_12(lcd[12]), .lcd_13(lcd[13]), .lcd_14(lcd[14]), .lcd_15(lcd[15]),
    .lcd_16(lcd[16]), .lcd_17(lcd[17]), .lcd_18(lcd[18]), .lcd_19(lcd[19]),
    .out20(out20), `LEVEL_PORTS);
  // The multiboot block: its inputs start a configuration, which the simulation does not model
  `define MBOOT dut.u_pads.u_mboot.mboot

  integer ok = 0, bad = 0;
  task chk(input good, input [8*80-1:0] what); begin
    if (good) ok = ok + 1; else begin bad = bad + 1; $display("BAD %0s", what); end
  end endtask

  // Bus timing of the firmware (mcu/fw/src/fpga_bus.rs), HCLK = 8.33 ns: a write with the shortest
  // strobe of the instrument (NWE low for 5 HCLK), a read with NOE low for 12 HCLK.
  // `select` = the level of NE0, 0 = this chip
  task wr_at(input select, input [7:0] a, input [15:0] d); begin
    addr = a; ne0 = select; wdata = d; drive = 1; #41.667 nwe = 0; #41.667 nwe = 1; #8.333 ne0 = 1; drive = 0; #8.333;
  end endtask
  task wr(input [7:0] a, input [15:0] d); wr_at(0, a, d); endtask
  task rd(input [7:0] a, output [15:0] q); begin
    addr = a; ne0 = 0; #25.0 noe = 0; #100.0 q = bus; noe = 1; ne0 = 1; #16.667;
  end endtask

  reg [15:0] id, map_rev, build, word;
  task identity_read(output good); begin
    rd(`R_IMAGE_ID, id); rd(`R_MAP_REV, map_rev); rd(`R_BUILD, build);
    good = id === `IMAGE_ID && map_rev === `MAP_REV && build === `BUILD;
    if (!good) $display("INFO image ID %h, map_rev %h, build %h", id, map_rev, build);
  end endtask

  // reload pulses: falls of rebootn, the address at the last one, a move of the address while low
  integer falls = 0;
  reg [7:0] fall_address = 8'hxx;
  reg moved = 0;
  always @(negedge `MBOOT.rebootn) begin #0.1 falls = falls + 1; fall_address = `MBOOT.addr; end
  always @(`MBOOT.addr) if (`MBOOT.rebootn === 1'b0) moved = 1;
  // key, key, 0: one low pulse, which ends with the write of 0, at the address of the slot
  integer falls_before;
  task reload(input [15:0] key, input [7:0] address, output good); begin
    falls_before = falls; moved = 0;
    wr(`R_IMAGE_ID, key); wr(`R_IMAGE_ID, key);
    good = `MBOOT.rebootn === 1'b0;
    wr(`R_IMAGE_ID, 16'h0000);
    good = good && `MBOOT.rebootn === 1'b1 && falls == falls_before + 1 && fall_address === address && !moved;
    if (!good) $display("INFO reload by %h: %0d falls, address %h", key, falls - falls_before, fall_address);
  end endtask

  // ---- LCD pins, sampled at the falling edge of the pixel clock. `at` = the position that the pins
  // show, in pixel clocks from the start of the frame; known from the first rise of vsync on, which
  // comes one clock before hsync. The pad order is that of docs/developer/43-top.md, "Pin table"
  localparam integer FRAME = `H_TOTAL * `V_TOTAL, V_RISE = `V_SYNC_FIRST * `H_TOTAL + `H_SYNC_FIRST - 1;
  localparam integer V_FALL = (`V_SYNC_LAST + 1) * `H_TOTAL + `H_SYNC_FIRST - 1;
  wire [15:0] rgb = {lcd[9], lcd[5], lcd[10], lcd[6], lcd[1], lcd[2], lcd[19], lcd[0],
                     lcd[16], lcd[17], lcd[15], lcd[14], lcd[7], lcd[8], lcd[4], lcd[3]};
  wire hsync = lcd[12], vsync = lcd[11], de = lcd[13], lcd_on = lcd[18];
  integer at = -1, column, line, judged = 0;
  integer hsync_bad = 0, vsync_bad = 0, de_bad = 0, colour_bad = 0, lcd_on_bad = 0, lamp_bad = 0;
  reg in_picture, white, want_lcd_on = 0, want_lamp = 0;
  reg [0:`WIDTH-1] picture [0:`HEIGHT-1];            // the text from the device font, 1 = white
  initial $readmemb(`PICTURE_FILE, picture);
  integer frame_file = 0;
  reg [8*200-1:0] frame_name;
  initial if ($value$plusargs("frame=%s", frame_name)) frame_file = $fopen(frame_name, "w");
  // the pin takes its first level at time 0: no clock edge
  always @(negedge lcd_pclk) if ($realtime > 0) begin
    if (at >= 0) at = (at + 1) % FRAME; else if (vsync === 1'b1) at = V_RISE;
    if (at >= 0) begin
      column = at % `H_TOTAL; line = at / `H_TOTAL; judged = judged + 1;
      in_picture = column >= `H_START && column < `H_START + `WIDTH && line >= `V_START && line < `V_START + `HEIGHT;
      if (hsync !== (column >= `H_SYNC_FIRST && column <= `H_SYNC_LAST)) hsync_bad = hsync_bad + 1;
      if (vsync !== (at >= V_RISE && at < V_FALL)) vsync_bad = vsync_bad + 1;
      if (de !== in_picture) de_bad = de_bad + 1;
      white = in_picture ? picture[line - `V_START][column - `H_START] : 1'b0;
      if (rgb !== {16{white}}) colour_bad = colour_bad + 1;
      if (at == `LCD_ON_DELAY) want_lcd_on = 1;
      if (at == 0 && lcd_on === 1'b1) want_lamp = 1;
      if (frame_file != 0 && judged <= FRAME) $fdisplay(frame_file, "%h %b%b%b", rgb, hsync, vsync, de);
    end
    if (lcd_on !== want_lcd_on) lcd_on_bad = lcd_on_bad + 1;
    if (out20 !== want_lamp) lamp_bad = lamp_bad + 1;
  end

  integer a, wrong;
  reg good;
  realtime t_frame;
  initial begin
    #1000;                                           // PLL3 is not locked yet
    identity_read(good); chk(good, "identity rows");
    rd(`R_READY, word); chk(word === 16'h0000, "ready row is not the lock of PLL3");
    good = bus === 16'hzzzz;
    addr = `R_IMAGE_ID;
    noe = 0; #50 good = good && bus === 16'hzzzz; noe = 1; #50;
    ne0 = 0; #50 good = good && bus === 16'hzzzz; ne0 = 1; #50;
    chk(good, "data pads driven without NE0 and NOE low");

    @(posedge hsync);                                // PLL3 runs, `lcd` has left its reset
    rd(`R_READY, word); chk(word === 16'h0001, "ready row is not the lock of PLL3");
    // each of these writes would start a reload if it reached the trigger
    for (a = 0; a < 256; a = a + 1) if (a != `R_IMAGE_ID) wr(a[7:0], `KEY_A);
    wr_at(1, `R_IMAGE_ID, `KEY_A);
    identity_read(good); chk(good, "identity rows");
    chk(falls == 0 && `MBOOT.rebootn === 1'b1, "a write that is not to 0xBE starts a reload");
    wrong = 0;
    for (a = 0; a < 256; a = a + 1) if (a != `R_IMAGE_ID && a != `R_MAP_REV && a != `R_BUILD && a != `R_READY) begin
      rd(a[7:0], word); if (word !== 16'h0000) wrong = wrong + 1;
    end
    chk(wrong == 0, "an address without a row does not read 0");
    if ({`LEVEL_PINS} !== `LEVEL_BITS) $display("INFO pins %b, table %b", {`LEVEL_PINS}, `LEVEL_BITS);
    chk({`LEVEL_PINS} === `LEVEL_BITS, "pin level differs from the table LEVELS");
    reload(`KEY_A, `ADDRESS_A, good); chk(good, "reload of slot A");
    reload(`KEY_B, `ADDRESS_B, good); chk(good, "reload of slot B");
    reload(`KEY_A, `ADDRESS_A, good); chk(good, "reload of slot A");

    wait (at == 0); t_frame = $realtime;
    wait (judged > FRAME);
    @(posedge lcd_pclk);
    chk(hsync_bad == 0, "LCD hsync pin");
    chk(vsync_bad == 0, "LCD vsync pin");
    chk(de_bad == 0, "LCD data enable pin");
    chk(colour_bad == 0, "LCD colour is not the two text lines, white on black");
    chk(lcd_on_bad == 0, "lcd_18 does not rise LCD_ON_DELAY pixel clocks after the start of the scan");
    chk(lamp_bad == 0, "backlight pin does not rise at the first frame start after lcd_18");
    $display("INFO frame 2 starts at %0.3f ms; clocks judged %0d, wrong: hsync %0d vsync %0d de %0d colour %0d lcd_18 %0d lamp %0d",
             t_frame / 1.0e6, judged, hsync_bad, vsync_bad, de_bad, colour_bad, lcd_on_bad, lamp_bad);
    force dut.u_clocks.lock = 1'b0; #100;
    rd(`R_READY, word); chk(word === 16'h0000, "ready row is not the lock of PLL3");
    $display("RESULT ok=%0d bad=%0d", ok, bad);
    $finish;
  end
  // a frame takes 15.3 ms
  initial begin #40000000 $display("TIMEOUT"); $finish; end
endmodule
