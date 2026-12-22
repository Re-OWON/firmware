// Simulation models of the logic-level IO DDR cells that a netlist before place and route still contains
// (made by the netlist writer with its infer-io option): EG_LOGIC_IDDR (ADC inputs) and EG_LOGIC_ODDR (DAC / clock
// outputs). Behaviour = what toolchain/sim/eg4_prims.v EG_PHY_PAD does for the same cells after place and route and decode:
// IDDR -> IN_DFFMODE FF, SRMODE ASYNC, INRSTMUX RST; ODDR -> ODDRMODE DDRX1. Used by the simulations of the netlist before
// place and route: the chip testbench and emit_check.
module EG_LOGIC_IDDR (q1, q0, clk, d, rst);
  // q1 = falling-edge sample retimed at the next rising edge; q0 = rising-edge sample, PIPED: one more rising-edge
  // stage; rst resets asynchronously to 0 also for ASYNCRST DISABLE, as the cell does on the chip (SRMODE ASYNC +
  // INRSTMUX RST); a functional model that ignores rst for DISABLE would differ there
  output q1, q0;
  input clk, d, rst;
  parameter ASYNCRST = "ENABLE";
  parameter PIPEMODE = "PIPED";
  // $time > 0: a tb's 'reg clk = 0' is an x->0 negedge at time 0 that samples d before its init (X into q1);
  // silicon has no edge at configuration end (FFs = INIT)
  wire ar = (rst === 1'b1);
  reg f0 = 1'b0, f1 = 1'b0, r0 = 1'b0, r1 = 1'b0;
  always @(negedge clk or posedge ar) if (ar) f0 <= 1'b0; else if ($time > 0) f0 <= d;
  always @(posedge clk or posedge ar) if (ar) {f1, r0, r1} <= 3'b000; else {f1, r0, r1} <= {f0, d, r0};
  assign q0 = (PIPEMODE == "PIPED") ? r1 : r0;
  assign q1 = f1;
endmodule

module EG_LOGIC_ODDR (q, clk, d1, d0, rst);
  // d0 and d1 are sampled on the rising edge, d1 moved to the falling-edge register (q = clk ? d0-reg : d1-reg);
  // rst resets asynchronously to 0 for both ASYNCRST values, as the cell does on the chip
  output q;
  input clk, d1, d0, rst;
  parameter ASYNCRST = "ENABLE";
  wire ar = (rst === 1'b1);
  reg p = 1'b0, c = 1'b0, n = 1'b0;
  always @(posedge clk or posedge ar) if (ar) {p, c} <= 2'b00; else {p, c} <= {d0, d1};
  always @(negedge clk or posedge ar) if (ar) n <= 1'b0; else if ($time > 0) n <= c;   // ignore the time-0 x->0 edge, as for f0 of the IDDR
  assign q = clk ? p : n;
endmodule
// LUT4 = the cell of the place-and-route tool that the unit-test image instantiates (time-to-digital stages); simulation model for
// the simulations before place and route (chip testbench, emit_check), never part of a netlist
module LUT4 #(parameter [15:0] INIT = 0) (input I0, I1, I2, I3, output F);
  assign F = INIT[{I3 !== 1'b0, I2 !== 1'b0, I1 !== 1'b0, I0}];
endmodule
