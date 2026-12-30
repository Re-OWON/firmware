// Simulation model of the 1:4 input register of a pad, a cell of the netlist before place and
// route: d is taken at both edges of sclk, the four samples before a rising edge of pclk are its
// word, q0 first in time (docs/developer/50-lvds-board.md, "Checks without a scope"). pclk has
// half the rate of sclk and rises with it. rst clears it at once.
// HYPOTHESIS: the chip has the same order and one stage less or more only moves the word; the lane
// rows of a unit with a ramp on the lanes would prove it.
`timescale 1ns/1fs
module EG_LOGIC_IDDRx2 (output q3, q2, q1, q0, input pclk, sclk, d, rst);
  parameter ASYNCRST = "ENABLE";
  reg [3:0] shift = 0, word = 0;
  // $time > 0: the step from x to the first level of a clock is no edge
  always @(sclk or posedge rst) if (rst) shift <= 0; else if ($time > 0) shift <= {d, shift[3:1]};
  always @(posedge pclk or posedge rst) if (rst) word <= 0; else word <= shift;
  assign {q3, q2, q1, q0} = word;
endmodule
