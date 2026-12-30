`timescale 1ns/1ps
// Co-simulation wrapper of the module `top` (fpga/build/top/top.v), Verilated by
// fpga/scope/verify/cosim/build.sh. Its ports are the ones that the C harness of the model (cosim_c.cpp,
// one of the build tools, not in this tree) drives: MCU bus, ADC stimulus, LCD pins. The bus bits
// are the MCU's data bits: the swap of the data bits 13 and 14 sits in the chip wrapper
// (docs/developer/43-top.md), which is not part of the model. ADC source, clocks and the switches
// CS_EXTCLK / CS_ONEEVAL: fpga/scope/verify/cosim/README.md.
module cosim_top (
`ifdef CS_EXTCLK
`ifdef CS_ONEEVAL
  // bit 0 core, 1 lcd: one vector port, so every clock pin of `top` is the same select of one
  // signal
  input [1:0] clk,
  input [7:0] adc_a, input [7:0] adc_b, output [7:0] lv,
`else
  input clk_core, input clk_lcd,
`endif
`endif
  input [7:0] mcu_a,
  input mcu_ne0, input mcu_nwe, input mcu_noe, input mcu_drive,
  input [15:0] mcu_d,
  output [15:0] bus_q,
`ifndef CS_ONEEVAL
  input ramp_on, input [4:0] rampsh, input [7:0] bofs, input binv,
  input adc_loop,
  output reg [31:0] rca,
`endif
  output [19:0] lcd_q, output lcd_pclk_q,
  output [31:0] probe0,
  output [31:0] probe1
);
`ifndef CS_EXTCLK
  reg clk_core = 0, clk_lcd = 0;
  always #4 clk_core = ~clk_core;
  // 6.49 MHz; both half periods also in cosim_c.cpp (CORE_HALF_PS, LCD_HALF_PS)
  always #77.042 clk_lcd = ~clk_lcd;
`endif
  wire [15:0] d_out;
  wire d_oe;
  assign bus_q = mcu_drive ? mcu_d : d_out;   // MCU sees the FPGA output while it does not drive
  wire [15:0] rgb;
  wire [13:0] dac_w;
  wire hsync, vsync, de;
  assign lcd_q = {1'b0, de, vsync, hsync, rgb};
`ifdef CS_ONEEVAL
  assign lcd_pclk_q = 1'b0;           // kept in cosim_c.cpp
  wire clk_core = clk[0];
`else
  reg [7:0] adc_a = 0, adc_b = 0;
  wire [1:0] clk = {clk_lcd, clk_core};
  assign lcd_pclk_q = clk_lcd;
`endif
`ifdef PROBE0
  assign probe0 = `PROBE0;
`else
  assign probe0 = {31'd0, d_oe};
`endif
// Diagnosis, the first WRLOG store writes (core clock): time in ns, byte address, data lanes 3..0,
// wide
`ifdef WRLOG
  integer wrlog_n = 0;
  always @(posedge clk_core) if (d.store_wr__we && wrlog_n < `WRLOG) begin
    $display("WR %0t %h %h %0d", $time, d.store_wr__addr, d.store_wr__data, d.store_wr__wide); wrlog_n = wrlog_n + 1;
  end
`endif
// Diagnosis of the host read-out (docs/developer/47-record-contract.md), the first RDLOG accepted store
// requests
`ifdef RDLOG
  // RA = accepted request (byte address), RD = its data (lanes 3..0), PU = word into the FIFO, PO =
  // word popped by 0x5E, GR = grant of a take (the raw RecordDesc word, fpga/scope/iface.py)
  integer rdlog_n = 0;
  always @(posedge clk_core) if (rdlog_n < `RDLOG) begin
    if (d.readout.rd__valid && d.readout.rd__ready) begin
      $display("RA %0t %h", $time, d.readout.rd__addr); rdlog_n = rdlog_n + 1;
    end
    if (d.readout.rd__rvalid) $display("RD %0t %h", $time, d.readout.rd__rdata);
    if (d.readout.prefetch.samples.o_valid) $display("PU %0t %h", $time, d.readout.prefetch.samples.o_data);
    if (d.readout.fifo__pop && d.readout.fifo__valid) $display("PO %0t %h", $time, d.readout.fifo__data);
    if (d.readout.take__want && d.readout.take__done) $display("GR %0t %h", $time, d.readout.take__record);
  end
`endif
`ifdef PROBE1
  assign probe1 = `PROBE1;
`else
  assign probe1 = {18'd0, dac_w};     // DAC register in pin order
`endif
  top d (
    .clk(clk),   // DOMAINS order core, lcd = bits 0..1
    .adc__a(adc_a), .adc__b(adc_b),
    .exmc__ncs(mcu_ne0), .exmc__nwe(mcu_nwe), .exmc__noe(mcu_noe), .exmc__addr(mcu_a), .exmc__d_in(mcu_d),
    .exmc__d_out(d_out), .exmc__d_oe(d_oe),
    // out: Top's own core timebase (top.py; read by the chip's unit bank)
    .timebase(),
    .dac(dac_w), .lcd__rgb(rgb), .lcd__hsync(hsync), .lcd__vsync(vsync), .lcd__de(de),
    .board__coupling(), .board__atten(), .board__bw_limit(), .board__gain(),
    .board__aux_sw(), .board__ofs_pwm(), .board__backlight(), .board__buzzer(), .board__adc_mux(), .board__adc_clk0_inv(),
    .board__toggle_1k(), .gen_pins__band_pwm(), .gen_pins__gen_off(), .cmd(), .top_settings(), .dac_clk_on());
  // DAC loopback: the top 8 bits of the DAC code (bits 13..6 = dac_w pins 11, 2, 8, 3, 9, 4, 12, 5,
  // PIN_OF_BIT in fpga/scope/gen.py). The DAC code is offset binary (8192 = 0 V) and the ADC pins
  // carry two's complement, so bit 13 is inverted: ADC = (code >> 6) - 128.
  // HYPOTHESIS: codes 0..16383 map to ADC -128..127 linearly, same polarity, no analog gain; a
  // measurement of the generator output at a scope input would prove it. Offset and bandwidth of
  // the analog path are not modelled
`ifndef CS_ONEEVAL
  wire [7:0] lv;
`endif
  assign lv = {~dac_w[11], dac_w[2], dac_w[8], dac_w[3], dac_w[9], dac_w[4], dac_w[12], dac_w[5]};
`ifndef CS_ONEEVAL   // else cosim_c.cpp core_fall() does this block without an eval of the model
  initial rca = 0;
  wire [31:0] rsh = rca >> rampsh;
  wire [7:0] rv = rsh[7:0];
  wire [7:0] rvb = binv ? ~rv : rv + bofs;
  always @(negedge clk_core) begin
    if (ramp_on) rca <= rca + 1;
    adc_a <= adc_loop ? lv : rv;
    adc_b <= adc_loop ? lv : rvb;
  end
`endif
endmodule
