// Behavioural simulation models for the EG_PHY_* primitives, for netlists that a bitstream decoder writes and for RTL that uses them.
// Own models (TD's are encrypted). Each rule was checked by oracle tests
// (TD synthesises RTL -> bitstream -> our decoder -> these models, compared with the RTL in iverilog).
// Rules:
//   LUT index = {d,c,b,a}; an unconnected LUT data input (1'bz) reads as 1.
//   RAMW: the write enable e0 is such an input: unconnected = the RAM is written at every clock.
//   RIPPLE: propagate = LUT4, generate = INIT[{0,0,b,a}], sum = p ^ cin, cout = p ? cin : g.
//   MSLICE: bits 0,1. LSLICE: 4 bits in chain order F0, G0, F1, G1; G's index uses e in place of c.
//   ce unconnected = enabled; sr unconnected reads 1 = reset ASSERTED behind the SIG mux (silicon test si2).
//   Missing CEMUX/SRMUX parameter = use the pin.
`timescale 1ns/1ps

// unconnected-pin test; Verilator is 2-state, there the netlist must tie unconnected pins to constants
`ifdef VERILATOR
`define EG4_Z(x) 1'b0
`else
`define EG4_Z(x) ((x) === 1'bz)
`endif

module eg4_cfg;   // global "configuration done" state for GSR-style initial values
endmodule

// ---------------------------------------------------------------- DFF
// the open flow's generic FF (eg4_cells_sim.v blackbox, eg4_cells_map.v of the yosys fork), instantiated directly by fpga
// eg4.keep_reg() (a register copy yosys does not merge). Do not load it together with another
// model of DFF. Open pins: unconnected CE = enabled, unconnected SR = no reset (eg4_cells_map.v); power-up = REGSET
module DFF (input D, input CLK, input CE, input SR, output reg Q);
  parameter DFFMODE = "FF";
  parameter CLKMUX = "CLK";
  parameter CEMUX = "CE";
  parameter SRMUX = "SR";
  parameter SRMODE = "ASYNC";
  parameter REGSET = "RESET";
  localparam RV = (REGSET == "SET") ? 1'b1 : 1'b0;
  wire c = (CLKMUX == "INV") ? ~CLK : CLK;
  wire e = `EG4_Z(CE) ? 1'b1 : (CEMUX == "INV") ? ~CE : CE;
  wire r = `EG4_Z(SR) ? 1'b0 : (SRMUX == "INV") ? ~SR : SR;
  initial Q = RV;
  generate
    if (SRMODE == "SYNC") begin : g_sync
      always @(posedge c) if (r) Q <= RV; else if (e) Q <= D;
    end else begin : g_async
      always @(posedge c or posedge r) if (r) Q <= RV; else if (e) Q <= D;
    end
  endgenerate
  initial if (DFFMODE != "FF") $display("DFF: DFFMODE %s not modelled", DFFMODE);
endmodule

// ---------------------------------------------------------------- MSLICE
module EG_PHY_MSLICE (a, b, c, d, mi, clk, ce, sr, fci, f, fx, q, fco,
                      dpram_mode, dpram_di, dpram_we, dpram_waddr, dpram_wclk);
  input [1:0] a, b, c, d, mi;
  input clk, ce, sr, fci;
  output [1:0] f, fx, q;
  output fco;
  input dpram_mode;
  input [1:0] dpram_di;
  input dpram_we, dpram_wclk;
  input [3:0] dpram_waddr;
  parameter INIT_LUT0 = 16'h0000;
  parameter INIT_LUT1 = 16'h0000;
  parameter MODE = "LOGIC";
  parameter ALUTYPE = "";
  parameter MSFXMUX = "OFF";
  parameter GSR = "ENABLE";
  parameter TESTMODE = "OFF";
  parameter CEMUX = "CE";
  parameter SRMUX = "SR";
  parameter CLKMUX = "CLK";
  parameter SRMODE = "ASYNC";
  parameter DFFMODE = "FF";
  parameter REG0_SD = "MI";
  parameter REG1_SD = "MI";
  parameter REG0_REGSET = "SET";
  parameter REG1_REGSET = "SET";

  function u1(input x); u1 = `EG4_Z(x) ? 1'b1 : x; endfunction
  wire [1:0] A = {u1(a[1]), u1(a[0])}, B = {u1(b[1]), u1(b[0])};
  wire [1:0] C = {u1(c[1]), u1(c[0])}, D = {u1(d[1]), u1(d[0])};

  reg [15:0] m0 = INIT_LUT0, m1 = INIT_LUT1;           // DPRAM: LUT contents are writable
  always @(posedge dpram_wclk)
    if (MODE == "DPRAM" && dpram_we === 1'b1) begin
      m0[dpram_waddr] <= dpram_di[0];
      m1[dpram_waddr] <= dpram_di[1];
    end
  // a LUT is a mux tree: an X on an input the selected entries do not depend on gives a defined output
  // (silicon); plain array indexing returns X (pessimism that turns whole read paths X)
  function lutx(input [15:0] m, input [3:0] i);
    integer k;
    reg seen, v;
    begin
      if (^i !== 1'bx) lutx = m[i];
      else begin
        seen = 0; v = 1'bx;
        for (k = 0; k < 16; k = k + 1)
          if (((k[0] == i[0]) || (i[0] !== 1'b0 && i[0] !== 1'b1)) && ((k[1] == i[1]) || (i[1] !== 1'b0 && i[1] !== 1'b1)) &&
              ((k[2] == i[2]) || (i[2] !== 1'b0 && i[2] !== 1'b1)) && ((k[3] == i[3]) || (i[3] !== 1'b0 && i[3] !== 1'b1))) begin
            if (!seen) begin v = m[k]; seen = 1; end else if (v !== m[k]) v = 1'bx;
          end
        lutx = v;
      end
    end
  endfunction
  wire l0 = lutx(m0, {D[0], C[0], B[0], A[0]});
  wire l1 = lutx(m1, {D[1], C[1], B[1], A[1]});
  wire g0 = m0[{2'b00, B[0], A[0]}];
  wire g1 = m1[{2'b00, B[1], A[1]}];
  wire cin0 = `EG4_Z(fci) ? 1'b0 : fci;
  wire cin1 = l0 ? cin0 : g0;
  assign fco = l1 ? cin1 : g1;
  wire rip = (MODE == "RIPPLE");
  assign f = rip ? {l1 ^ cin1, l0 ^ cin0} : {l1, l0};
  wire fx0 = (MSFXMUX == "ON") ? (u1(mi[0]) ? l1 : l0) : 1'bx;
  assign fx = {1'bx, fx0};

  wire [1:0] dsel;
  // an unconnected mi reads 1 (TD leaves mi open for constant-1 flip-flop data; oracle test t_const1)
  assign dsel[0] = (REG0_SD == "F") ? f[0] : (REG0_SD == "FX") ? fx[0] : u1(mi[0]);
  assign dsel[1] = (REG1_SD == "F") ? f[1] : (REG1_SD == "FX") ? fx[1] : u1(mi[1]);
  eg4_slice_regs #(.CEMUX(CEMUX), .SRMUX(SRMUX), .CLKMUX(CLKMUX), .SRMODE(SRMODE), .DFFMODE(DFFMODE),
                   .REG0_REGSET(REG0_REGSET), .REG1_REGSET(REG1_REGSET))
    regs (.d(dsel), .clk(clk), .ce(ce), .sr(sr), .q(q));
endmodule

// ---------------------------------------------------------------- LSLICE
module EG_PHY_LSLICE (a, b, c, d, e, mi, clk, ce, sr, fci, f, fx, q, fco,
                      dpram_mode, dpram_di, dpram_we, dpram_waddr, dpram_wclk);
  input [1:0] a, b, c, d, e, mi;
  input clk, ce, sr, fci;
  output [1:0] f, fx, q;
  output fco;
  output [3:0] dpram_di;
  output [3:0] dpram_waddr;
  output dpram_wclk, dpram_we, dpram_mode;
  parameter INIT_LUTF0 = 16'h0000;
  parameter INIT_LUTG0 = 16'h0000;
  parameter INIT_LUTF1 = 16'h0000;
  parameter INIT_LUTG1 = 16'h0000;
  parameter MODE = "LOGIC";
  parameter GSR = "ENABLE";
  parameter TESTMODE = "OFF";
  parameter CEMUX = "CE";          // TD's declaration says "1"; the decoder writes CEMUX only when set
  parameter SRMUX = "SR";
  parameter CLKMUX = "CLK";
  parameter SRMODE = "ASYNC";
  parameter DFFMODE = "FF";
  parameter REG0_SD = "MI";
  parameter REG1_SD = "MI";
  parameter REG0_REGSET = "SET";
  parameter REG1_REGSET = "SET";
  parameter DEMUX0 = "D";
  parameter DEMUX1 = "D";
  parameter CMIMUX0 = "C";
  parameter CMIMUX1 = "C";
  parameter LSFMUX0 = "LUTF";
  parameter LSFXMUX0 = "LUTG";
  parameter LSFMUX1 = "LUTF";
  parameter LSFXMUX1 = "LUTG";

  function u1(input x); u1 = `EG4_Z(x) ? 1'b1 : x; endfunction
  wire [1:0] A = {u1(a[1]), u1(a[0])}, B = {u1(b[1]), u1(b[0])}, C = {u1(c[1]), u1(c[0])};
  wire [1:0] D = {u1(d[1]), u1(d[0])}, E = {u1(e[1]), u1(e[0])};
  localparam [15:0] F0 = INIT_LUTF0, F1 = INIT_LUTF1, G0 = INIT_LUTG0, G1 = INIT_LUTG1;
  wire rip = (MODE == "RIPPLE");
  // a LUT is a mux tree: an X on an input the selected entries do not depend on gives a defined output
  // (silicon); plain array indexing returns X (pessimism that turns whole read paths X)
  function lutx(input [15:0] m, input [3:0] i);
    integer k;
    reg seen, v;
    begin
      if (^i !== 1'bx) lutx = m[i];
      else begin
        seen = 0; v = 1'bx;
        for (k = 0; k < 16; k = k + 1)
          if (((k[0] == i[0]) || (i[0] !== 1'b0 && i[0] !== 1'b1)) && ((k[1] == i[1]) || (i[1] !== 1'b0 && i[1] !== 1'b1)) &&
              ((k[2] == i[2]) || (i[2] !== 1'b0 && i[2] !== 1'b1)) && ((k[3] == i[3]) || (i[3] !== 1'b0 && i[3] !== 1'b1))) begin
            if (!seen) begin v = m[k]; seen = 1; end else if (v !== m[k]) v = 1'bx;
          end
        lutx = v;
      end
    end
  endfunction
  wire lf0 = lutx(F0, {D[0], C[0], B[0], A[0]});
  wire lf1 = lutx(F1, {D[1], C[1], B[1], A[1]});
  wire lg0 = rip ? lutx(G0, {C[0], E[0], B[0], A[0]}) : lutx(G0, {D[0], C[0], B[0], A[0]});
  wire lg1 = rip ? lutx(G1, {C[1], E[1], B[1], A[1]}) : lutx(G1, {D[1], C[1], B[1], A[1]});
  // carry chain F0 -> G0 -> F1 -> G1
  wire c0 = `EG4_Z(fci) ? 1'b0 : fci;
  wire c1 = lf0 ? c0 : F0[{2'b00, B[0], A[0]}];
  wire c2 = lg0 ? c1 : G0[{2'b00, B[0], A[0]}];
  wire c3 = lf1 ? c2 : F1[{2'b00, B[1], A[1]}];
  assign fco = lg1 ? c3 : G1[{2'b00, B[1], A[1]}];
  wire f5_0 = (LSFMUX0 == "FUNC5") ? (E[0] ? lg0 : lf0) : lf0;
  wire f5_1 = (LSFMUX1 == "FUNC5") ? (E[1] ? lg1 : lf1) : lf1;
  assign f = rip ? {lf1 ^ c2, lf0 ^ c0} : {f5_1, f5_0};
  // FUNC6: fx0 = mi0 ? FUNC5 of half 1 : FUNC5 of half 0 (TD oracle t_lut6); FUNC7 (fx1,
  // combining two slices) has no oracle: TD builds 7-input functions from two FUNC6 slices and a LUT
  assign fx[0] = (LSFXMUX0 == "SUM") ? lg0 ^ c1 : (LSFXMUX0 == "FUNC6") ? (u1(mi[0]) ? f5_1 : f5_0) : lg0;
  assign fx[1] = (LSFXMUX1 == "SUM") ? lg1 ^ c3 : lg1;

  // RAMW: write port for the distributed RAM of the two MSLICEs in the same tile:
  // address {d0,c0,b0,a0}, data {d1,c1,b1,a1}, write enable e0, write clock clk (oracle test t_mem)
  assign dpram_mode = (MODE == "RAMW");
  assign dpram_waddr = {D[0], C[0], B[0], A[0]};
  assign dpram_di = {D[1], C[1], B[1], A[1]};
  assign dpram_we = E[0];
  assign dpram_wclk = (CLKMUX == "INV") ? ~clk : clk;

  wire [1:0] dsel;
  // an unconnected mi reads 1 (TD leaves mi open for constant-1 flip-flop data; oracle test t_const1)
  assign dsel[0] = (REG0_SD == "F") ? f[0] : (REG0_SD == "FX") ? fx[0] : u1(mi[0]);
  assign dsel[1] = (REG1_SD == "F") ? f[1] : (REG1_SD == "FX") ? fx[1] : u1(mi[1]);
  eg4_slice_regs #(.CEMUX(CEMUX), .SRMUX(SRMUX), .CLKMUX(CLKMUX), .SRMODE(SRMODE), .DFFMODE(DFFMODE),
                   .REG0_REGSET(REG0_REGSET), .REG1_REGSET(REG1_REGSET))
    regs (.d(dsel), .clk(clk), .ce(ce), .sr(sr), .q(q));
endmodule

// ---------------------------------------------------------------- slice registers (2 FF or latches)
module eg4_slice_regs (d, clk, ce, sr, q);
  input [1:0] d;
  input clk, ce, sr;
  output reg [1:0] q;
  parameter CEMUX = "CE";
  parameter SRMUX = "SR";
  parameter CLKMUX = "CLK";
  parameter SRMODE = "ASYNC";
  parameter DFFMODE = "FF";
  parameter REG0_REGSET = "SET";
  parameter REG1_REGSET = "SET";
  localparam [1:0] RV = {REG1_REGSET == "SET", REG0_REGSET == "SET"};
  wire ck = (CLKMUX == "INV") ? ~clk : clk;
  wire en = (CEMUX == "1") ? 1'b1 : (CEMUX == "0") ? 1'b0 :
            (CEMUX == "INV") ? (`EG4_Z(ce) ? 1'b0 : ~ce) : (`EG4_Z(ce) ? 1'b1 : ce);
  wire rs = (SRMUX == "0") ? 1'b0 : (SRMUX == "1") ? 1'b1 :
            (SRMUX == "INV") ? (`EG4_Z(sr) ? 1'b0 : ~sr) : (`EG4_Z(sr) ? 1'b1 : sr);   // open sr reads 1 (silicon test si2)
  initial q = RV;
  generate
    if (DFFMODE == "LATCH") begin : l
      // transparent while the muxed clock is low; zero-width openings (delta races) are filtered out
      wire open = !ck && en && !rs;
      wire open_f;
`ifdef VERILATOR
      assign open_f = open;    // no delta races to filter in Verilator
`else
      assign #0.01 open_f = open;
`endif
      always @* if (rs) q = RV; else if (open && open_f) q = d;
    end else if (SRMODE == "ASYNC") begin : fa
      // $time > 0: a clock that starts at 1 gives an x->1 edge at time 0, while d and en are still z; it loaded z over the
      // power-up value (seen on the flip-flops of exmc_nwe in the netlist bench). Silicon powers up at REGSET (silicon test si1).
      always @(posedge ck or posedge rs) if (rs) q <= RV; else if (en && $time > 0) q <= d;
    end else begin : fs
      always @(posedge ck) if (rs) q <= RV; else if (en && $time > 0) q <= d;
    end
  endgenerate
endmodule

// ---------------------------------------------------------------- IO pad
// do[0] = output data (do[1] second DDR phase), di = input; IO registers modelled for the modes the
// decoder writes: DO_DFFMODE FF/LATCH on osclk, ODDRMODE DDRX1; input registers (IDDR) via diq.
module EG_PHY_PAD (ipad, opad, bpad, rst, ce, isclk, ipclk, osclk, opclk, ts, do, di, diq, clk);
  input clk;     // local clock pin of the IO tile (decoder pin "clk"; only in netlists of the bitstream decoder)
  input ipad;
  output opad;
  inout bpad;
  input rst, ce, isclk, ipclk, osclk, opclk, ts;
  input [3:0] do;
  output di;
  output [3:0] diq;
  parameter MODE = "IN";
  parameter IOTYPE = "LVCMOS33";
  parameter DRIVE = "8";
  parameter TSMUX = "0";
  parameter DO_DFFMODE = "NONE";
  parameter ODDRMODE = "OFF";
  parameter IDDRMODE = "OFF";
  parameter OUTSCLKMUX = "CLK";
  parameter INSCLKMUX = "CLK";
  parameter OUTCEMUX = "CE";
  parameter OUTRSTMUX = "0";
  parameter SRMODE = "ASYNC";
  parameter DO_REGSET = "RESET";
  // remaining TD parameters accepted and ignored for simulation
  parameter LOCCLK = 1;          // local clock pin connected; read only in the VERILATOR build
  parameter DEDCLK = "DISABLE";
  parameter GSR = "ENABLE";
  parameter IDDRPIPEMODE = "PIPED";   // bit-less value (NONE carries the bit): cached decodes without the param = PIPED
  parameter INDELMUX = "NODEL";
  parameter INDEL = 0;
  parameter OUTDELMUX = "NODEL";
  parameter OUTDEL = 0;
  parameter TO_DFFMODE = "NONE";
  parameter TO_REGSET = "RESET";
  parameter INPCLKMUX = "CLK";
  parameter OUTPCLKMUX = "CLK";
  parameter INRSTMUX = "0";
  parameter INCEMUX = "CE";
  parameter PULLMODE = "NONE";
  parameter SLEWRATE = "SLOW";
  parameter IN_DFFMODE = "NONE";
  parameter IN_REGSET = "RESET";
  parameter DI_DFFMODE = "NONE";
  parameter DI_REGSET = "RESET";
  parameter ISCLKSWI = "NONE";
  parameter ODDRSLEW = "NONE";
  parameter IODELAY = "NONE";
  parameter TSDDR = "NONE";

  // open pins read 1 on the chip (measured on the HDS307S): an open do[1] of a DDR output forwards the clock
  // (dac_clk, adc_clk1: tied to 0 they stop and the traces go flat); an open ts of a pad with a TO register/latch
  // disables the output (the stock LCD red pins tie ts to GND; open, red was lost)
  function u1p(input x); u1p = `EG4_Z(x) ? 1'b1 : x; endfunction
  wire [3:0] dov = {u1p(do[3]), u1p(do[2]), u1p(do[1]), u1p(do[0])};
  wire oclk = (OUTSCLKMUX == "INV") ? ~osclk : osclk;
  wire oen = (OUTCEMUX == "1") ? 1'b1 : (OUTCEMUX == "INV") ? ~ce : (`EG4_Z(ce) ? 1'b1 : ce);
  wire orst = (OUTRSTMUX == "RST") ? (rst === 1'b1) : (OUTRSTMUX == "INV") ? (rst === 1'b0) : 1'b0;
  reg oq = 1'b0, oq_n = 1'b0, oq_c = 1'b0;
  generate
    if (ODDRMODE == "DDRX1") begin : ddr
      // as TD's EG_LOGIC_ODDR (sim_release eg_logic_io.v): do[0] and do[1] both captured on the rising edge,
      // do[1] moved to the low phase on the falling edge (oracle test t_s7idel o[3] vs TD decode; a falling-edge
      // sample of do[1] does not match TD).
      // HYPOTHESIS: the silicon has this order; a forwarded clock edge measured against its data pad edge would prove it.
      always @(posedge oclk or posedge orst) if (orst) {oq, oq_c} <= 2'b00; else {oq, oq_c} <= {dov[0], dov[1]};
      always @(negedge oclk or posedge orst) if (orst) oq_n <= 1'b0; else if ($time > 0) oq_n <= oq_c;   // ignore the time-0 x->0 edge
    end else if (DO_DFFMODE == "FF") begin : ff
      always @(posedge oclk or posedge orst) if (orst) oq <= DO_REGSET == "SET"; else if (oen) oq <= dov[0];
    end else if (DO_DFFMODE == "LATCH") begin : lt
      wire open = !oclk && oen && !orst;
      wire open_f;
`ifdef VERILATOR
      assign open_f = open;    // no delta races to filter in Verilator
`else
      assign #0.01 open_f = open;
`endif
      always @* if (orst) oq = DO_REGSET == "SET"; else if (open && open_f) oq = dov[0];   // transparent while low
    end
  endgenerate
  wire odata = (ODDRMODE == "DDRX1") ? (oclk ? oq : oq_n) : (DO_DFFMODE == "NONE") ? dov[0] : oq;
  wire oe = (TSMUX == "0") ? 1'b1 : (TSMUX == "1") ? 1'b0 : (TSMUX == "INV") ? (ts === 1'b1) : (ts === 1'b0);
  wire to_off = (TO_DFFMODE != "NONE") && u1p(ts);   // tristate register path: ts = 1 -> output off
  assign opad = to_off ? 1'bz : odata;
  assign bpad = (MODE == "BI" && oe) ? odata : 1'bz;
  assign di = (MODE == "BI") ? bpad : ipad;
  // input register: clock = local clk pin if connected (INSCLKMUX), else the global ipclk (INPCLKMUX);
  // IN_DFFMODE FF (rising edge) or LATCH (transparent while the muxed clock is low); diq[0] = register,
  // diq[1] = falling-edge capture; IDDRMODE DDRX1 = TD's EG_LOGIC_IDDR model: diq[1] = the
  // falling-edge sample retimed at the next rising edge, IDDRPIPEMODE PIPED: diq[0] one more rising-edge stage
`ifdef VERILATOR
  wire loc = LOCCLK;       // the netlist sets it: Verilator cannot see an open pin
`else
  wire loc = (clk !== 1'bz);
`endif
  wire iclk = loc ? ((INSCLKMUX == "INV") ? ~clk : clk) : ((INPCLKMUX == "INV") ? ~ipclk : ipclk);
  wire ien = (INCEMUX == "1") ? 1'b1 : (INCEMUX == "INV") ? ~ce : (`EG4_Z(ce) ? 1'b1 : ce);
  wire irst = (INRSTMUX == "RST") ? (rst === 1'b1) : (INRSTMUX == "INV") ? (rst === 1'b0) : 1'b0;
  wire iset = (IN_REGSET == "SET");
  reg iq0 = 1'b0, iq1 = 1'b0;
  generate
    if (IN_DFFMODE == "LATCH") begin : il
      wire open = !iclk && ien && !irst;
      wire open_f;
`ifdef VERILATOR
      assign open_f = open;    // no delta races to filter in Verilator
`else
      assign #0.01 open_f = open;
`endif
      always @* if (irst) iq0 = iset; else if (open && open_f) iq0 = di;
    end else if (SRMODE == "ASYNC") begin : ifa
      always @(posedge iclk or posedge irst) if (irst) iq0 <= iset; else if (ien) iq0 <= di;
    end else begin : ifs
      always @(posedge iclk) if (irst) iq0 <= iset; else if (ien) iq0 <= di;
    end
  endgenerate
  wire iddr = (IDDRMODE == "DDRX1");
  // DDRX1: iq1 / retime / PIPED regs reset to 0 like TD's EG_LOGIC_IDDR (comp_reg, true_reg[1]);
  // HYPOTHESIS: the IOL CE gates every IDDR stage like iq0; a chip test with CE low over a data change would prove it (TD's EG_LOGIC_IDDR has no ce pin)
  reg iq1r = 1'b0, iq0p = 1'b0;
  generate
    if (IDDRMODE != "DDRX1") begin : ifn
      always @(negedge iclk) if ($time > 0) iq1 <= di;   // a tb's 'reg clk = 0' is an x->0 negedge at time 0
    end else if (SRMODE == "ASYNC") begin : ifda
      always @(negedge iclk or posedge irst) if (irst) iq1 <= 1'b0; else if (ien && $time > 0) iq1 <= di;
      always @(posedge iclk or posedge irst) if (irst) {iq1r, iq0p} <= 2'b00; else if (ien) {iq1r, iq0p} <= {iq1, iq0};
    end else begin : ifds
      always @(negedge iclk) if ($time == 0) ; else if (irst) iq1 <= 1'b0; else if (ien) iq1 <= di;
      always @(posedge iclk) if (irst) {iq1r, iq0p} <= 2'b00; else if (ien) {iq1r, iq0p} <= {iq1, iq0};
    end
  endgenerate
  // DDRX2 (1:4): isclk takes a bit on each edge, the word clock (ipclk, else clk) at half its rate hands out 4;
  // diq[0] is the first bit in time. At coincident rising edges the word holds the values before the edge.
`ifdef VERILATOR
  wire x2_wclk = iclk;     // an open ipclk is not visible to Verilator: LOCCLK names the pin
`else
  wire x2_wclk = (ipclk !== 1'bz) ? ((INPCLKMUX == "INV") ? ~ipclk : ipclk) : iclk;
`endif
  reg x2_first = 1'b0;
  reg [1:0] x2_pair = 2'b00, x2_hold = 2'b00, x2_old = 2'b00;
  reg [3:0] x2_word = 4'b0000;
  generate
    if (IDDRMODE == "DDRX2") begin : ix2
      always @(posedge isclk or posedge irst) if (irst) x2_first <= 1'b0; else x2_first <= di;
      always @(negedge isclk or posedge irst) if (irst) x2_pair <= 2'b00; else if ($time > 0) x2_pair <= {di, x2_first};
      always @(posedge isclk or posedge irst) if (irst) x2_hold <= 2'b00; else x2_hold <= x2_pair;
      always @(negedge x2_wclk or posedge irst) if (irst) x2_old <= 2'b00; else if ($time > 0) x2_old <= x2_hold;
      always @(posedge x2_wclk or posedge irst) if (irst) x2_word <= 4'b0000; else x2_word <= {x2_hold, x2_old};
    end
  endgenerate
  assign diq = (IDDRMODE == "DDRX2") ? x2_word :
               {2'b00, iddr ? iq1r : iq1, (iddr && IDDRPIPEMODE == "PIPED") ? iq0p : iq0};
endmodule

module EG_PHY_GCLK (clki, clko);
  input clki;
  output clko;
  assign clko = clki;
endmodule

// ---------------------------------------------------------------- 9K block RAM (DP8K / PDPW8K)
// Storage: 1024 words x 9 bit. Address = bit-level 13-bit address: x9 word = addr[12:3], x18 (PDPW) word
// pair = addr[12:4] with {dob,doa} / {dib,dia} = {word 2k+1, word 2k}; x1/x2/x4 use 8 of the 9 bits per word.
// Data pins in narrow modes (oracle t_mem/t_mem2): x1 dia[1] / dob[0], x2 dia[2],dia[5] / dob[1:0].
// Port enable = ce && cs (all three CS muxes 1); write = enable && we. Reads are synchronous (NOREG).
module EG_PHY_BRAM (dia, csa, addra, cea, ocea, clka, wea, rsta, dib, csb, addrb, ceb, oceb, clkb, web, rstb, doa, dob);
  output [8:0] doa, dob;
  input [8:0] dia, dib;
  input [2:0] csa, csb;
  input cea, ocea, clka, wea, rsta, ceb, oceb, clkb, web, rstb;
  input [12:0] addra, addrb;
  parameter MODE = "DP8K";
  parameter DATA_WIDTH_A = "9";
  parameter DATA_WIDTH_B = "9";
  parameter READBACK = "OFF";
  parameter REGMODE_A = "NOREG";
  parameter REGMODE_B = "NOREG";
  parameter WRITEMODE_A = "NORMAL";
  parameter WRITEMODE_B = "NORMAL";
  parameter GSR = "ENABLE";
  parameter RESETMODE = "SYNC";
  parameter ASYNC_RESET_RELEASE = "SYNC";
  parameter CEAMUX = "SIG";
  parameter CEBMUX = "SIG";
  parameter OCEAMUX = "SIG";
  parameter OCEBMUX = "SIG";
  parameter RSTAMUX = "SIG";
  parameter RSTBMUX = "SIG";
  parameter CLKAMUX = "SIG";
  parameter CLKBMUX = "SIG";
  parameter WEAMUX = "SIG";
  parameter WEBMUX = "SIG";
  parameter CSA0 = "SIG";
  parameter CSA1 = "SIG";
  parameter CSA2 = "SIG";
  parameter CSB0 = "SIG";
  parameter CSB1 = "SIG";
  parameter CSB2 = "SIG";
  parameter INIT_FILE = "NONE";
  // initial contents (TD layout, TD oracle): physical 9-bit word k =
  // {INITP bit k, INIT byte k} (INIT_00[7:0] = word 0); x1/x2/x4 ports address bits of INIT linearly
  parameter [255:0] INIT_00 = 256'h0;
  parameter [255:0] INIT_01 = 256'h0;
  parameter [255:0] INIT_02 = 256'h0;
  parameter [255:0] INIT_03 = 256'h0;
  parameter [255:0] INIT_04 = 256'h0;
  parameter [255:0] INIT_05 = 256'h0;
  parameter [255:0] INIT_06 = 256'h0;
  parameter [255:0] INIT_07 = 256'h0;
  parameter [255:0] INIT_08 = 256'h0;
  parameter [255:0] INIT_09 = 256'h0;
  parameter [255:0] INIT_0A = 256'h0;
  parameter [255:0] INIT_0B = 256'h0;
  parameter [255:0] INIT_0C = 256'h0;
  parameter [255:0] INIT_0D = 256'h0;
  parameter [255:0] INIT_0E = 256'h0;
  parameter [255:0] INIT_0F = 256'h0;
  parameter [255:0] INIT_10 = 256'h0;
  parameter [255:0] INIT_11 = 256'h0;
  parameter [255:0] INIT_12 = 256'h0;
  parameter [255:0] INIT_13 = 256'h0;
  parameter [255:0] INIT_14 = 256'h0;
  parameter [255:0] INIT_15 = 256'h0;
  parameter [255:0] INIT_16 = 256'h0;
  parameter [255:0] INIT_17 = 256'h0;
  parameter [255:0] INIT_18 = 256'h0;
  parameter [255:0] INIT_19 = 256'h0;
  parameter [255:0] INIT_1A = 256'h0;
  parameter [255:0] INIT_1B = 256'h0;
  parameter [255:0] INIT_1C = 256'h0;
  parameter [255:0] INIT_1D = 256'h0;
  parameter [255:0] INIT_1E = 256'h0;
  parameter [255:0] INIT_1F = 256'h0;
  parameter [255:0] INITP_00 = 256'h0;
  parameter [255:0] INITP_01 = 256'h0;
  parameter [255:0] INITP_02 = 256'h0;
  parameter [255:0] INITP_03 = 256'h0;
  localparam [8191:0] INIT_ALL = {INIT_1F, INIT_1E, INIT_1D, INIT_1C, INIT_1B, INIT_1A, INIT_19, INIT_18, INIT_17, INIT_16, INIT_15, INIT_14, INIT_13, INIT_12, INIT_11, INIT_10, INIT_0F, INIT_0E, INIT_0D, INIT_0C, INIT_0B, INIT_0A, INIT_09, INIT_08, INIT_07, INIT_06, INIT_05, INIT_04, INIT_03, INIT_02, INIT_01, INIT_00};
  localparam [1023:0] INITP_ALL = {INITP_03, INITP_02, INITP_01, INITP_00};

  function mx(input [8*4-1:0] sel, input s);
    mx = (sel == "1") ? 1'b1 : (sel == "0") ? 1'b0 : (sel == "INV") ? ~s : s;
  endfunction
  reg [8:0] mem [0:1023];
  integer k;
  initial for (k = 0; k < 1024; k = k + 1) mem[k] = {INITP_ALL[k], INIT_ALL[8*k +: 8]};
  wire ena = mx(CEAMUX, cea) & mx(CSA0, csa[0]) & mx(CSA1, csa[1]) & mx(CSA2, csa[2]);
  wire enb = mx(CEBMUX, ceb) & mx(CSB0, csb[0]) & mx(CSB1, csb[1]) & mx(CSB2, csb[2]);
  wire wa = ena & mx(WEAMUX, wea), wb = enb & mx(WEBMUX, web);
  wire cka = (CLKAMUX == "INV") ? ~clka : clka, ckb = (CLKBMUX == "INV") ? ~clkb : clkb;
  reg [8:0] ra = 9'd0, rb = 9'd0;
  wire rsa = (mx(RSTAMUX, rsta) === 1'b1), rsb = (mx(RSTBMUX, rstb) === 1'b1);   // silicon test si5 (RESETMODE SYNC measured)
  wire pdpw = (MODE == "PDPW8K");
  // silicon test si4: PDPW8K x18 ignores addr[3:0] on writes (all 16 patterns write both 9-bit
  // halves) and reads (all 16 return the full word): no low-bit gate / X in PDPW mode (x9 alone has addr[0] = write).
  // NOT for GND ties: on the unit a RAM with addr[3:0] on GND (cea writes) was never written; sim cannot see a
  // GND route vs a 0 signal, so the netlist check has to flag PDPW8K low address pins on GND.
  // narrow-port helpers: read field / write field of width w at bit position given by the address
  function [8:0] rd(input [8*2-1:0] w, input [12:0] ad, input [8:0] word);
    case (w)
      // silicon test si7: x1 read = word[addr[2:0]] REPLICATED on doa[7:0], doa[8] = 0
      "1":  rd = {1'b0, {8{word[ad[2:0]]}}};
      // silicon test si8: x2 read = pair word[2k+1:2k], k = addr[2:1] (addr[0] ignored), REPLICATED on doa[7:0]
      "2":  rd = {1'b0, {4{word[{ad[2:1], 1'b1}], word[{ad[2:1], 1'b0}]}}};
      "4":  rd = {5'd0, ad[2] ? word[7:4] : word[3:0]};
      default: rd = word;
    endcase
  endfunction
  function [8:0] wr(input [8*2-1:0] w, input [12:0] ad, input [8:0] word, input [8:0] d);
    begin
      wr = word;
      case (w)
        "1": wr[ad[2:0]] = d[1];
        "2": begin wr[{ad[2:1], 1'b0}] = d[2]; wr[{ad[2:1], 1'b1}] = d[5]; end
        "4": if (ad[2]) wr[7:4] = d[3:0]; else wr[3:0] = d[3:0];   // x4 pin order: hypothesis
        default: wr = d;
      endcase
    end
  endfunction
  // unused low address bits (x9: [2:0], x4: [1:0], x2: [0], x18/PDPW8K: [3:0]) must be OPEN (= 1) as TD and
  // the stock design leave them; tied to 0 the chip misbehaves (on the HDS307S, GND on [2:0] of the x9
  // frame-buffer RAMs scrambles the LCD; exact silicon function unknown) -> modelled as X on that port.
  // Open pins: 1'b1 in netlists of the bitstream decoder, 1'bz in those of its older versions (iverilog: z accepted).
  // note for the 2-state sim: the netlist ties open address bits to 1, explicit GND ties stay 0.
  // Poisoned port: iverilog X, Verilator 0 (2-state).
  function lowbad(input [8*2-1:0] w, input [12:0] ad);
    lowbad = (w == "9") ? (ad[2:0] !== 3'b111 && ad[2:0] !== 3'bzzz) :
             (w == "4") ? (ad[1:0] !== 2'b11 && ad[1:0] !== 2'bzz) :
             1'b0;   // x2: addr[0] ignored on writes and reads (silicon test si8), no poison
  endfunction
`ifdef VERILATOR
  function lowbad2(input [8*2-1:0] w, input [12:0] ad);   // 2-state: no z literals
    lowbad2 = (w == "9") ? (ad[2:0] != 3'b111) : (w == "4") ? (ad[1:0] != 2'b11) : 1'b0;   // x2: silicon test si8
  endfunction
  wire bada = pdpw ? 1'b0 : lowbad2(DATA_WIDTH_A, addra);
  wire badb = pdpw ? 1'b0 : lowbad2(DATA_WIDTH_B, addrb);
`else
  wire bada = pdpw ? 1'b0 : lowbad(DATA_WIDTH_A, addra);
  wire badb = pdpw ? 1'b0 : lowbad(DATA_WIDTH_B, addrb);
`endif
  // x9 write gate (silicon tests si2 + si3): an x9 write happens exactly when addr[0] = 1
  // (001/011/101/111 write the whole word; 000/010/100/110 do NOT, the old word stays: the LCD scramble of GND ties
  // on the frame-buffer RAMs' low bits); addr[2:1] are irrelevant; open reads 1 = write. x4 writes (si3): every
  // addr[1:0] writes (low bits ignored), nibble = addr[2] (1 = bits [7:4]). Other widths keep the low-bit X rule.
  // 0 = no write, 1 = write, 2 = unknown
  function [1:0] wgate(input [8*2-1:0] w, input [12:0] ad, input bad);
    begin
      if (w == "9") wgate = (ad[0] === 1'b0) ? 2'd0 : (ad[0] === 1'b1 || `EG4_Z(ad[0])) ? 2'd1 : 2'd2;
      else if (w == "4") wgate = 2'd1;
      else wgate = bad ? 2'd2 : 2'd1;
    end
  endfunction
  wire [1:0] wga = wgate(DATA_WIDTH_A, addra, bada), wgb = wgate(DATA_WIDTH_B, addrb, badb);
  always @(posedge cka) begin
    if (pdpw) begin
      if (wa) begin mem[{addra[12:4], 1'b0}] <= bada ? 9'bx : dia; mem[{addra[12:4], 1'b1}] <= bada ? 9'bx : dib; end
    end else begin
      if (wa && wga != 2'd0) mem[addra[12:3]] <= (wga == 2'd2) ? 9'bx : wr(DATA_WIDTH_A, addra, mem[addra[12:3]], dia);
    end
  end
  // silicon test si10: RESETMODE ASYNC clears the output latch while rst is high with the clock stopped; it stays 0
  // after the release until the next read (a real clear, not an output override); rst wins over a read
  wire ara = (RESETMODE == "ASYNC") && rsa, arb = (RESETMODE == "ASYNC") && rsb;
  always @(posedge cka or posedge ara) begin
    if (ara) ra <= 9'd0;
    else if (!pdpw) begin   // (PDPW8K: both halves are read by port B into rpa / rb, see below)
      // silicon test si1: x9 READS ignore addr[2:0] (all 8 values and open give the word)
      // x4 reads ignore addr[1:0] too (si2)
      // silicon test si5: rst clears the output latch (sync, without cs / ce); during a write the output shows
      // NORMAL: unchanged, WRITETHROUGH: the new word, READBEFOREWRITE: the old word
      if (rsa) ra <= 9'd0;
      else if (wa && wga == 2'd1 && WRITEMODE_A == "WRITETHROUGH") ra <= rd(DATA_WIDTH_A, addra, wr(DATA_WIDTH_A, addra, mem[addra[12:3]], dia));
      else if (wa && wga == 2'd1 && WRITEMODE_A == "READBEFOREWRITE") ra <= rd(DATA_WIDTH_A, addra, mem[addra[12:3]]);
      else if (ena && !wa) ra <= (bada && DATA_WIDTH_A != "9" && DATA_WIDTH_A != "4") ? 9'bx : rd(DATA_WIDTH_A, addra, mem[addra[12:3]]);
    end
  end
  reg [8:0] rpa = 9'd0;   // PDPW8K low half (read by port B, appears on doa)
  always @(posedge ckb)
    if (!pdpw && wb && wgb != 2'd0) mem[addrb[12:3]] <= (wgb == 2'd2) ? 9'bx : wr(DATA_WIDTH_B, addrb, mem[addrb[12:3]], dib);
  always @(posedge ckb) if (pdpw && enb) rpa <= badb ? 9'bx : mem[{addrb[12:4], 1'b0}];
  always @(posedge ckb or posedge arb) begin
    if (arb) rb <= 9'd0;
    else if (pdpw) begin
      if (enb) rb <= badb ? 9'bx : mem[{addrb[12:4], 1'b1}];
    end else begin
      if (rsb) rb <= 9'd0;
      else if (wb && wgb == 2'd1 && WRITEMODE_B == "WRITETHROUGH") rb <= rd(DATA_WIDTH_B, addrb, wr(DATA_WIDTH_B, addrb, mem[addrb[12:3]], dib));
      else if (wb && wgb == 2'd1 && WRITEMODE_B == "READBEFOREWRITE") rb <= rd(DATA_WIDTH_B, addrb, mem[addrb[12:3]]);
      else if (enb && !wb) rb <= (badb && DATA_WIDTH_B != "9" && DATA_WIDTH_B != "4") ? 9'bx : rd(DATA_WIDTH_B, addrb, mem[addrb[12:3]]);   // x9 / x4 reads (si1, si2)
    end
  end
  // output registers (REGMODE OUTREG): load the latch while oce (si5: oce 0 holds); not reset directly (si5:
  // rst with oce 0 leaves the register, which then loads the cleared latch when oce returns)
  reg [8:0] ra2 = 9'd0, rb2 = 9'd0;
  always @(posedge cka) if (mx(OCEAMUX, ocea) === 1'b1) ra2 <= ra;
  always @(posedge ckb) if (mx(OCEBMUX, oceb) === 1'b1) rb2 <= rb;
  assign doa = pdpw ? rpa : (REGMODE_A == "OUTREG") ? ra2 : ra, dob = (REGMODE_B == "OUTREG" && !pdpw) ? rb2 : rb;
endmodule

// ---------------------------------------------------------------- 32K block RAM
// Storage 2048 x 16. 16-bit port: word = addr; 8-bit port: byte address {addr, byte}, byte 0 = low byte,
// data on di[7:0] / do[7:0]. Port enable = CS mux; write = enable && we (bytewe: byte write in 16-bit mode).
module EG_PHY_BRAM32K (doa, dia, addra, bytea, bytewea, csa, wea, clka, rsta, ocea,
                       dob, dib, addrb, byteb, byteweb, csb, web, clkb, rstb, oceb);
  output [15:0] doa, dob;
  input [15:0] dia, dib;
  input [10:0] addra, addrb;
  input bytea, bytewea, byteb, byteweb;
  input csa, wea, csb, web, clka, rsta, clkb, rstb, ocea, oceb;
  parameter MODE = "DP16K";
  parameter DATA_WIDTH_A = "16";
  parameter DATA_WIDTH_B = "16";
  parameter REGMODE_A = "NOREG";
  parameter REGMODE_B = "NOREG";
  parameter WRITEMODE_A = "NORMAL";
  parameter WRITEMODE_B = "NORMAL";
  parameter SRMODE = "SYNC";
  parameter CSAMUX = "SIG";
  parameter CSBMUX = "SIG";
  parameter OCEAMUX = "SIG";
  parameter OCEBMUX = "SIG";
  parameter RSTAMUX = "SIG";
  parameter RSTBMUX = "SIG";
  parameter CLKAMUX = "SIG";
  parameter CLKBMUX = "SIG";
  parameter WEAMUX = "SIG";
  parameter WEBMUX = "SIG";
  parameter READBACK = "OFF";
  parameter INIT_FILE = "";
  // initial contents (TD layout): 16-bit word k = INIT[16k+15:16k] (INIT_00[15:0] = word 0)
  parameter [255:0] INIT_00 = 256'h0;
  parameter [255:0] INIT_01 = 256'h0;
  parameter [255:0] INIT_02 = 256'h0;
  parameter [255:0] INIT_03 = 256'h0;
  parameter [255:0] INIT_04 = 256'h0;
  parameter [255:0] INIT_05 = 256'h0;
  parameter [255:0] INIT_06 = 256'h0;
  parameter [255:0] INIT_07 = 256'h0;
  parameter [255:0] INIT_08 = 256'h0;
  parameter [255:0] INIT_09 = 256'h0;
  parameter [255:0] INIT_0A = 256'h0;
  parameter [255:0] INIT_0B = 256'h0;
  parameter [255:0] INIT_0C = 256'h0;
  parameter [255:0] INIT_0D = 256'h0;
  parameter [255:0] INIT_0E = 256'h0;
  parameter [255:0] INIT_0F = 256'h0;
  parameter [255:0] INIT_10 = 256'h0;
  parameter [255:0] INIT_11 = 256'h0;
  parameter [255:0] INIT_12 = 256'h0;
  parameter [255:0] INIT_13 = 256'h0;
  parameter [255:0] INIT_14 = 256'h0;
  parameter [255:0] INIT_15 = 256'h0;
  parameter [255:0] INIT_16 = 256'h0;
  parameter [255:0] INIT_17 = 256'h0;
  parameter [255:0] INIT_18 = 256'h0;
  parameter [255:0] INIT_19 = 256'h0;
  parameter [255:0] INIT_1A = 256'h0;
  parameter [255:0] INIT_1B = 256'h0;
  parameter [255:0] INIT_1C = 256'h0;
  parameter [255:0] INIT_1D = 256'h0;
  parameter [255:0] INIT_1E = 256'h0;
  parameter [255:0] INIT_1F = 256'h0;
  parameter [255:0] INIT_20 = 256'h0;
  parameter [255:0] INIT_21 = 256'h0;
  parameter [255:0] INIT_22 = 256'h0;
  parameter [255:0] INIT_23 = 256'h0;
  parameter [255:0] INIT_24 = 256'h0;
  parameter [255:0] INIT_25 = 256'h0;
  parameter [255:0] INIT_26 = 256'h0;
  parameter [255:0] INIT_27 = 256'h0;
  parameter [255:0] INIT_28 = 256'h0;
  parameter [255:0] INIT_29 = 256'h0;
  parameter [255:0] INIT_2A = 256'h0;
  parameter [255:0] INIT_2B = 256'h0;
  parameter [255:0] INIT_2C = 256'h0;
  parameter [255:0] INIT_2D = 256'h0;
  parameter [255:0] INIT_2E = 256'h0;
  parameter [255:0] INIT_2F = 256'h0;
  parameter [255:0] INIT_30 = 256'h0;
  parameter [255:0] INIT_31 = 256'h0;
  parameter [255:0] INIT_32 = 256'h0;
  parameter [255:0] INIT_33 = 256'h0;
  parameter [255:0] INIT_34 = 256'h0;
  parameter [255:0] INIT_35 = 256'h0;
  parameter [255:0] INIT_36 = 256'h0;
  parameter [255:0] INIT_37 = 256'h0;
  parameter [255:0] INIT_38 = 256'h0;
  parameter [255:0] INIT_39 = 256'h0;
  parameter [255:0] INIT_3A = 256'h0;
  parameter [255:0] INIT_3B = 256'h0;
  parameter [255:0] INIT_3C = 256'h0;
  parameter [255:0] INIT_3D = 256'h0;
  parameter [255:0] INIT_3E = 256'h0;
  parameter [255:0] INIT_3F = 256'h0;
  parameter [255:0] INIT_40 = 256'h0;
  parameter [255:0] INIT_41 = 256'h0;
  parameter [255:0] INIT_42 = 256'h0;
  parameter [255:0] INIT_43 = 256'h0;
  parameter [255:0] INIT_44 = 256'h0;
  parameter [255:0] INIT_45 = 256'h0;
  parameter [255:0] INIT_46 = 256'h0;
  parameter [255:0] INIT_47 = 256'h0;
  parameter [255:0] INIT_48 = 256'h0;
  parameter [255:0] INIT_49 = 256'h0;
  parameter [255:0] INIT_4A = 256'h0;
  parameter [255:0] INIT_4B = 256'h0;
  parameter [255:0] INIT_4C = 256'h0;
  parameter [255:0] INIT_4D = 256'h0;
  parameter [255:0] INIT_4E = 256'h0;
  parameter [255:0] INIT_4F = 256'h0;
  parameter [255:0] INIT_50 = 256'h0;
  parameter [255:0] INIT_51 = 256'h0;
  parameter [255:0] INIT_52 = 256'h0;
  parameter [255:0] INIT_53 = 256'h0;
  parameter [255:0] INIT_54 = 256'h0;
  parameter [255:0] INIT_55 = 256'h0;
  parameter [255:0] INIT_56 = 256'h0;
  parameter [255:0] INIT_57 = 256'h0;
  parameter [255:0] INIT_58 = 256'h0;
  parameter [255:0] INIT_59 = 256'h0;
  parameter [255:0] INIT_5A = 256'h0;
  parameter [255:0] INIT_5B = 256'h0;
  parameter [255:0] INIT_5C = 256'h0;
  parameter [255:0] INIT_5D = 256'h0;
  parameter [255:0] INIT_5E = 256'h0;
  parameter [255:0] INIT_5F = 256'h0;
  parameter [255:0] INIT_60 = 256'h0;
  parameter [255:0] INIT_61 = 256'h0;
  parameter [255:0] INIT_62 = 256'h0;
  parameter [255:0] INIT_63 = 256'h0;
  parameter [255:0] INIT_64 = 256'h0;
  parameter [255:0] INIT_65 = 256'h0;
  parameter [255:0] INIT_66 = 256'h0;
  parameter [255:0] INIT_67 = 256'h0;
  parameter [255:0] INIT_68 = 256'h0;
  parameter [255:0] INIT_69 = 256'h0;
  parameter [255:0] INIT_6A = 256'h0;
  parameter [255:0] INIT_6B = 256'h0;
  parameter [255:0] INIT_6C = 256'h0;
  parameter [255:0] INIT_6D = 256'h0;
  parameter [255:0] INIT_6E = 256'h0;
  parameter [255:0] INIT_6F = 256'h0;
  parameter [255:0] INIT_70 = 256'h0;
  parameter [255:0] INIT_71 = 256'h0;
  parameter [255:0] INIT_72 = 256'h0;
  parameter [255:0] INIT_73 = 256'h0;
  parameter [255:0] INIT_74 = 256'h0;
  parameter [255:0] INIT_75 = 256'h0;
  parameter [255:0] INIT_76 = 256'h0;
  parameter [255:0] INIT_77 = 256'h0;
  parameter [255:0] INIT_78 = 256'h0;
  parameter [255:0] INIT_79 = 256'h0;
  parameter [255:0] INIT_7A = 256'h0;
  parameter [255:0] INIT_7B = 256'h0;
  parameter [255:0] INIT_7C = 256'h0;
  parameter [255:0] INIT_7D = 256'h0;
  parameter [255:0] INIT_7E = 256'h0;
  parameter [255:0] INIT_7F = 256'h0;
  localparam [32767:0] INIT_ALL = {INIT_7F, INIT_7E, INIT_7D, INIT_7C, INIT_7B, INIT_7A, INIT_79, INIT_78, INIT_77, INIT_76, INIT_75, INIT_74, INIT_73, INIT_72, INIT_71, INIT_70, INIT_6F, INIT_6E, INIT_6D, INIT_6C, INIT_6B, INIT_6A, INIT_69, INIT_68, INIT_67, INIT_66, INIT_65, INIT_64, INIT_63, INIT_62, INIT_61, INIT_60, INIT_5F, INIT_5E, INIT_5D, INIT_5C, INIT_5B, INIT_5A, INIT_59, INIT_58, INIT_57, INIT_56, INIT_55, INIT_54, INIT_53, INIT_52, INIT_51, INIT_50, INIT_4F, INIT_4E, INIT_4D, INIT_4C, INIT_4B, INIT_4A, INIT_49, INIT_48, INIT_47, INIT_46, INIT_45, INIT_44, INIT_43, INIT_42, INIT_41, INIT_40, INIT_3F, INIT_3E, INIT_3D, INIT_3C, INIT_3B, INIT_3A, INIT_39, INIT_38, INIT_37, INIT_36, INIT_35, INIT_34, INIT_33, INIT_32, INIT_31, INIT_30, INIT_2F, INIT_2E, INIT_2D, INIT_2C, INIT_2B, INIT_2A, INIT_29, INIT_28, INIT_27, INIT_26, INIT_25, INIT_24, INIT_23, INIT_22, INIT_21, INIT_20, INIT_1F, INIT_1E, INIT_1D, INIT_1C, INIT_1B, INIT_1A, INIT_19, INIT_18, INIT_17, INIT_16, INIT_15, INIT_14, INIT_13, INIT_12, INIT_11, INIT_10, INIT_0F, INIT_0E, INIT_0D, INIT_0C, INIT_0B, INIT_0A, INIT_09, INIT_08, INIT_07, INIT_06, INIT_05, INIT_04, INIT_03, INIT_02, INIT_01, INIT_00};

  function mx(input [8*4-1:0] sel, input s);
    mx = (sel == "1") ? 1'b1 : (sel == "0") ? 1'b0 : (sel == "INV") ? ~s : s;
  endfunction
  integer k;
  wire cka = (CLKAMUX == "INV") ? ~clka : clka, ckb = (CLKBMUX == "INV") ? ~clkb : clkb;
  // silicon test si11: after configuration a port ignores its first TWO clock edges (pulse clock:
  // pulses 1 and 2 did not load the read latch, pulse 3 did) - modelled as a 2-edge wake-up per port.
  // The read latch powers up with an arbitrary word (si11: 0x1b1b / 0x1c1c, si8: 0x2950), not 0: kept 0 here
  // (define EG4_BRAM_PU_X for X).
  reg [1:0] wka = 2'd0, wkb = 2'd0;
  always @(posedge cka) if (wka != 2'd2) wka <= wka + 2'd1;
  always @(posedge ckb) if (wkb != 2'd2) wkb <= wkb + 2'd1;
  // The wake-up gates the read latch (si11 / si13) AND the writes: silicon test si14 lost a write on
  // the port's 2nd edge (p0 E2 d=1201 -> read back the init word a920) while a write on a later edge landed (E8).
  wire ena = mx(CSAMUX, csa), enb = mx(CSBMUX, csb);
  wire wua = (wka == 2'd2), wub = (wkb == 2'd2);
  wire wa = ena & mx(WEAMUX, wea) & wua, wb = enb & mx(WEBMUX, web) & wub;
`ifdef EG4_BRAM_PU_X
  reg [15:0] ra = 16'bx, rb = 16'bx;
`else
  reg [15:0] ra = 16'd0, rb = 16'd0;
`endif
  // Two bodies of the array and the read latches with the same behaviour. g_x8 (Verilator only, for speed): both ports 8 bits wide
  // and port B never writes = one byte array and one load per port; g_any: every other parameter set, and all of Icarus.
`ifdef VERILATOR
  localparam X8 = (DATA_WIDTH_A == "8") && (DATA_WIDTH_B == "8") && (WEBMUX == "0");
`else
  localparam X8 = 1'b0;
`endif
  generate if (X8) begin : g_x8
  reg [7:0] mem [0:4095];
  initial for (k = 0; k < 4096; k = k + 1) mem[k] = INIT_ALL[8*k +: 8];
  always @(posedge cka) begin
    if (wa) mem[{addra, bytea}] <= dia[7:0];
    if (wa && WRITEMODE_A == "WRITETHROUGH") ra <= {8'd0, dia[7:0]};
    else if (ena && wua && !wa) ra <= {8'd0, mem[{addra, bytea}]};
  end
  always @(posedge ckb) if (enb && wub) rb <= {8'd0, mem[{addrb, byteb}]};
  end else begin : g_any
  reg [15:0] mem [0:2047];
  initial for (k = 0; k < 2048; k = k + 1) mem[k] = INIT_ALL[16*k +: 16];
  function [15:0] wr(input w8, input byt, input bwe, input [15:0] word, input [15:0] d);
    begin
      wr = word;
      if (w8) begin if (byt) wr[15:8] = d[7:0]; else wr[7:0] = d[7:0]; end
      else if (bwe === 1'b1) begin if (byt) wr[15:8] = d[15:8]; else wr[7:0] = d[7:0]; end
      else wr = d;
    end
  endfunction
  wire a8 = (DATA_WIDTH_A == "8"), b8 = (DATA_WIDTH_B == "8");
  // silicon test si5: during a write the output shows NORMAL: unchanged, WRITETHROUGH: the new word
  function [15:0] rd32(input w8, input byt, input [15:0] word);
    rd32 = w8 ? {8'd0, (byt !== 1'b0) ? word[15:8] : word[7:0]} : word;
  endfunction
  always @(posedge cka) begin
    if (wa) mem[addra] <= wr(a8, bytea, bytewea, mem[addra], dia);
    if (wa && WRITEMODE_A == "WRITETHROUGH") ra <= rd32(a8, bytea, wr(a8, bytea, bytewea, mem[addra], dia));
    else if (ena && wua && !wa) ra <= rd32(a8, bytea, mem[addra]);   // si5
  end
  always @(posedge ckb) begin
    if (wb) mem[addrb] <= wr(b8, byteb, byteweb, mem[addrb], dib);
    // an open byte select reads 1 = high byte (silicon test si1)
    if (wb && WRITEMODE_B == "WRITETHROUGH") rb <= rd32(b8, byteb, wr(b8, byteb, byteweb, mem[addrb], dib));
    else if (enb && wub && !wb) rb <= rd32(b8, byteb, mem[addrb]);
  end
  end endgenerate
  // output registers (REGMODE_x = OUTREG, clock enable ocex via OCExMUX): one more clock of read latency
  // (oracle test t_bram32k_oreg)
  // silicon test si5: rst acts on the output REGISTER only (REGMODE OUTREG: cleared, with or without oce / cs;
  // the latch keeps its word); a NOREG port (SRMODE SYNC measured) ignores rst. SRMODE ASYNC: cleared while rst is
  // high (measured); SYNC on an OUTREG port: at the clock (not measured yet)
  wire rsa = (mx(RSTAMUX, rsta) === 1'b1), rsb = (mx(RSTBMUX, rstb) === 1'b1);
  reg [15:0] ra2 = 16'd0, rb2 = 16'd0;
  // silicon test si8 (first 32K RAM): SRMODE SYNC rst acts only with oce = 1 (rst with oce 0 kept the register,
  // also after the release); silicon si10: SRMODE ASYNC is a real asynchronous clear of the register (stays 0 after
  // the release until the next oce load), independent of oce (si5)
  wire asy = (SRMODE == "ASYNC");
  wire ara2 = asy && rsa, arb2 = asy && rsb;
  wire oea = (mx(OCEAMUX, ocea) === 1'b1), oeb = (mx(OCEBMUX, oceb) === 1'b1);
  always @(posedge cka or posedge ara2) if (ara2) ra2 <= 16'd0; else if (oea) ra2 <= rsa ? 16'd0 : ra;
  always @(posedge ckb or posedge arb2) if (arb2) rb2 <= 16'd0; else if (oeb) rb2 <= rsb ? 16'd0 : rb;
  assign doa = (REGMODE_A == "OUTREG") ? ra2 : ra,
         dob = (REGMODE_B == "OUTREG") ? rb2 : rb;
endmodule

// ---------------------------------------------------------------- MULT18
// MULT18X18C: p = a * b (signed per SIGNEDA/B mux); MULT9X9C: two 9x9 products, p[17:0] = a[8:0]*b[8:0],
// p[35:18] = a[17:9]*b[17:9] (hypothesis). Optional input registers (cea/ceb) and output register (cepd).
module EG_PHY_MULT18 (acout, bcout, p, signeda, signedb, a, b, acin, bcin, cea, ceb, cepd, clk,
                      rstan, rstbn, rstpdn, sourcea, sourceb);
  output [17:0] acout, bcout;
  output [35:0] p;
  input signeda, signedb;
  input [17:0] a, b, acin, bcin;
  input cea, ceb, cepd, clk, rstan, rstbn, rstpdn, sourcea, sourceb;
  parameter INPUTREGA = "ENABLE";
  parameter INPUTREGB = "ENABLE";
  parameter OUTPUTREG = "ENABLE";
  parameter SRMODE = "ASYNC";
  parameter MODE = "MULT18X18C";
  parameter CEAMUX = "SIG";
  parameter CEBMUX = "SIG";
  parameter CEPDMUX = "SIG";
  parameter RSTANMUX = "SIG";
  parameter RSTBNMUX = "SIG";
  parameter RSTPDNMUX = "SIG";
  parameter CLKMUX = "SIG";
  parameter SIGNEDAMUX = "SIG";
  parameter SIGNEDBMUX = "SIG";
  parameter SOURCEAMUX = "SIG";
  parameter SOURCEBMUX = "SIG";

  function mx(input [8*4-1:0] sel, input s);
    mx = (sel == "1") ? 1'b1 : (sel == "0") ? 1'b0 : (sel == "INV") ? ~s : s;
  endfunction
  // unconnected operand bits read as 1 like every open fabric input (stock
  // leaves a/b[17:9] open). The bitstream decoder writes them 1'b1; z only in older netlists
  function [17:0] zz(input [17:0] v);
    integer j;
    for (j = 0; j < 18; j = j + 1) zz[j] = `EG4_Z(v[j]) ? 1'b1 : v[j];
  endfunction
  wire ck = (CLKMUX == "INV") ? ~clk : clk;
  // reset pins are active low (rstan = reset A, negative); a mux value "1" means "not in reset"
  wire ra_ = ~mx(RSTANMUX, rstan), rb_ = ~mx(RSTBNMUX, rstbn), rp_ = ~mx(RSTPDNMUX, rstpdn);
  reg [17:0] ar = 0, br = 0;
  reg sar = 0, sbr = 0;
  // operand source (TD's model, confirmed by silicon test si6: SOURCEAMUX/BMUX "0" made all five probe DSPs ignore
  // their a/b pins): source 1 = a / b pins, 0 = cascade acin / bcin; open source pin = 1 (TD: tri1)
`ifdef VERILATOR
  // 2-state simulator, no z: an OPEN source pin read 0 = the unconnected cascade input =
  // a silent zero product for RTL that instantiates this cell directly (e.g. gen_top_h). Verilator does model a pullup
  // on an unconnected input (open -> 1 = TD tri1) while a driven 0 stays 0 (t_si_mult m3).
  pullup (sourcea); pullup (sourceb);
`endif
  wire srca = mx(SOURCEAMUX, `EG4_Z(sourcea) ? 1'b1 : sourcea), srcb = mx(SOURCEBMUX, `EG4_Z(sourceb) ? 1'b1 : sourceb);
  wire [17:0] ia = srca ? zz(a) : zz(acin), ib = srcb ? zz(b) : zz(bcin);
  always @(posedge ck) begin
    if (ra_) begin ar <= 0; sar <= 0; end else if (mx(CEAMUX, cea)) begin ar <= ia; sar <= mx(SIGNEDAMUX, signeda); end
    if (rb_) begin br <= 0; sbr <= 0; end else if (mx(CEBMUX, ceb)) begin br <= ib; sbr <= mx(SIGNEDBMUX, signedb); end
  end
  wire [17:0] A = (INPUTREGA == "ENABLE") ? ar : ia;
  wire [17:0] B = (INPUTREGB == "ENABLE") ? br : ib;
  wire sa = (INPUTREGA == "ENABLE") ? sar : mx(SIGNEDAMUX, signeda);
  wire sb = (INPUTREGB == "ENABLE") ? sbr : mx(SIGNEDBMUX, signedb);
  wire signed [36:0] a18 = sa ? {{19{A[17]}}, A} : {19'd0, A};
  wire signed [36:0] b18 = sb ? {{19{B[17]}}, B} : {19'd0, B};
  wire signed [36:0] p18 = a18 * b18;
  wire signed [18:0] al = sa ? {{10{A[8]}}, A[8:0]} : {10'd0, A[8:0]};
  wire signed [18:0] bl = sb ? {{10{B[8]}}, B[8:0]} : {10'd0, B[8:0]};
  wire signed [18:0] ah = sa ? {{10{A[17]}}, A[17:9]} : {10'd0, A[17:9]};
  wire signed [18:0] bh = sb ? {{10{B[17]}}, B[17:9]} : {10'd0, B[17:9]};
  wire signed [18:0] pl = al * bl, ph = ah * bh;
  wire [35:0] pc = (MODE == "MULT9X9C") ? {ph[17:0], pl[17:0]} : p18[35:0];
  reg [35:0] pr = 0;
  always @(posedge ck) if (rp_) pr <= 0; else if (mx(CEPDMUX, cepd)) pr <= pc;
  assign p = (OUTPUTREG == "ENABLE") ? pr : pc;
  assign acout = A, bcout = B;
endmodule

// ---------------------------------------------------------------- FIFO8K
// Depth = 8192 bits / width; thresholds AE/AF/F/E are in bit units (TD writes AF=8186 for a 1-bit FIFO and
// AF=8040, F=8192 for the 4-bit FIFOs of the HDS307S). Write when we && cs, read when re && cs; read data
// registered on clkr. Flags follow the true fill level immediately (both clocks; the real cross-clock flag
// latency of a few cycles is not modelled).
module EG_PHY_FIFO (rst, dia, dib, csw, we, clkw, dob, doa, csr, re, clkr, rprst, orea, oreb,
                    empty_flag, aempty_flag, afull_flag, full_flag);
  input [8:0] dia, dib;
  input [2:0] csr, csw;
  input we, re, clkw, clkr, rst, rprst, orea, oreb;
  output [8:0] dob, doa;
  output empty_flag, aempty_flag, afull_flag, full_flag;
  parameter MODE = "FIFO8K";
  parameter DATA_WIDTH_A = "9";    // a FIFO with no width setting is 9 bits wide (all-zero encoding, as for the 9K RAM)
  parameter DATA_WIDTH_B = "9";
  parameter READBACK = "OFF";
  parameter REGMODE_A = "NOREG";
  parameter REGMODE_B = "NOREG";
  parameter [13:0] AE = 14'b00000001100000;
  parameter [13:0] AF = 14'b01111110010000;
  parameter [13:0] F = 14'b01111111110000;
  parameter [13:0] AEP1 = 14'b00000001110000;
  parameter [13:0] AFM1 = 14'b01111110000000;
  parameter [13:0] FM1 = 14'b01111111100000;
  parameter [4:0] E = 5'b00000;
  parameter [5:0] EP1 = 6'b010000;
  parameter GSR = "ENABLE";
  parameter RESETMODE = "ASYNC";
  parameter ASYNC_RESET_RELEASE = "SYNC";
  parameter CEA = "SIG";
  parameter CEB = "SIG";
  parameter OCEA = "SIG";
  parameter OCEB = "SIG";
  parameter RSTA = "SIG";
  parameter RSTB = "SIG";
  parameter CLKA = "SIG";
  parameter CLKB = "SIG";
  parameter WEA = "SIG";
  parameter WEB = "SIG";
  parameter CSA0 = "SIG";
  parameter CSA1 = "SIG";
  parameter CSA2 = "SIG";
  parameter CSB0 = "SIG";
  parameter CSB1 = "SIG";
  parameter CSB2 = "SIG";

  function u1(input x); u1 = `EG4_Z(x) ? 1'b1 : x; endfunction
  // write width from DATA_WIDTH_A, read width from DATA_WIDTH_B (TD oracle t_s7fifo: mixed widths = one block)
  localparam W = (DATA_WIDTH_A == "1") ? 1 : (DATA_WIDTH_A == "2") ? 2 : (DATA_WIDTH_A == "4") ? 4 :
                 (DATA_WIDTH_A == "9") ? 9 : 18;
  localparam WR = (DATA_WIDTH_B == "1") ? 1 : (DATA_WIDTH_B == "2") ? 2 : (DATA_WIDTH_B == "4") ? 4 :
                  (DATA_WIDTH_B == "9") ? 9 : 18;
  // fill level unit: bits, x9 / x18 counted as 8 / 16 (TD oracle t_fifo9: AE 10 words -> field 160 for x18);
  // the pointers count these units (8192 per block + wrap bit), a write adds BW, a read BR
  localparam BW = (W == 18) ? 16 : (W == 9) ? 8 : W;
  localparam BR = (WR == 18) ? 16 : (WR == 9) ? 8 : WR;
  localparam DEPTH = 8192 / BW;
  // one bit per cell, 8 data cells + 1 parity cell per 9: a word at unit pointer p starts at cell p + p / 8 (TD's
  // sim_release eg_phy_fifo.v: WADDR * W + WADDR / (8 / W) for x1 / x2 / x4, WADDR * W for x9 / x18) -> an x18 word
  // = two x9 words, low half first. HYPOTHESIS: this holds for mixed widths; a chip test that writes x18 and reads x9 would prove it
  reg mem [0:9215];
  // silicon tests si9 / si12 / si12b: a FIFO site has no init block; its memory powers up with arbitrary content that
  // differs per configuration (si12: 031 1de 196 101 ..., si12b: 177 / 1bb alternating; an underflow read returns
  // it). Default: uninitialised (Icarus X, Verilator 0); define EG4_BRAM_PU_X for explicit X in every simulator.
`ifdef EG4_BRAM_PU_X
  integer pk;
  initial for (pk = 0; pk < 9216; pk = pk + 1) mem[pk] = 1'bx;
`endif
  // silicon test si9 (FIFO8K x9, one clock): NO overflow / underflow protection - a write when
  // full and a read when empty move the pointers anyway (pointers one bit wider than the address; the fill level is
  // wp - rp modulo 2 * DEPTH: reading an empty FIFO makes it show FULL + AFULL, the next write makes it EMPTY again;
  // a write beyond full overwrites the oldest word, which the first read then returns). Flags are registered in
  // their own domain (F / AF on clkw, E / AE on clkr) from the other side's current pointer: a flag ASSERTS one clock
  // after its own side's pointer moves, every other change (deassert, or caused by the other side) takes two.
  // rst clears both pointers, the read data register (d = 000 after rst) and sets the flags to empty.
  localparam PW = $clog2(DEPTH) + 1;
  reg [13:0] wp = 0, rp = 0;
  reg [17:0] q = 0, qo = 0;
  reg fe = 1'b1, fae = 1'b1, ff = 1'b0, faf = 1'b0;
  wire wr = (we === 1'b1) && u1(csw[0]) && u1(csw[1]) && u1(csw[2]);
  wire rd = (re === 1'b1) && u1(csr[0]) && u1(csr[1]) && u1(csr[2]);
  wire [17:0] din = (W == 18) ? {dib, dia} : (W == 9) ? {9'd0, dia} : (W == 2) ? {16'd0, dia[5], dia[2]} :
                    {9'd0, dia} >> ((W == 1) ? 1 : 0);
  // x1 data enters on dia[1], x2 on dia[2] / dia[5] (TD oracle t_fifo9), x4 on dia[3:0] (t_fifo4), as for
  // the 9K RAM
  // fill level in bits (count x BW) for the flag thresholds
  function [13:0] lvl(input [13:0] w, input [13:0] r);
    lvl = w - r;
  endfunction
  wire [13:0] wpn = wp + (wr ? BW : 0), rpn = rp + (rd ? BR : 0);
  wire [13:0] nu = wp - rp;
  wire [PW-1:0] n = nu / BW;   // fill level in write words (a testbench may probe it)
  wire [13:0] wc = wp[12:0] + wp[12:3], rc = rp[12:0] + rp[12:3];   // first cell of the word at the pointer
  integer k;
  // silicon test si15 (FIFO8K x9, rst = rprst from one FF on the FIFO clock): the reset RELEASE is
  // synchronous - the internal reset stays asserted until the first clkw (clkr) edge after rst (rst | rprst) falls,
  // and that edge does nothing (a write on it is dropped: first word RL+2, not RL+1). = TD 5.0.3's vendor model with
  // ASYNC_RESET_RELEASE "SYNC" (its default; our decoder emits no value). "ASYNC" (release at once) is TD's other
  // value, not seen on silicon. -DEG4_FIFO_ASYNC_RELEASE = release at once (damaged check of t_si_fifo3).
`ifdef EG4_FIFO_ASYNC_RELEASE
  localparam RSYNC = 0;
`else
  localparam RSYNC = (ASYNC_RESET_RELEASE != "ASYNC");
`endif
  reg wrs = 1'b0, rrsd = 1'b0;      // reset still held for the first edge after the release
  always @(posedge clkw or posedge rst) if (RSYNC) wrs <= (rst === 1'b1);
  always @(posedge clkw or posedge rst)
    if (rst === 1'b1) begin wp <= 0; ff <= 1'b0; faf <= 1'b0; end
    else if (wrs) begin wp <= 0; ff <= 1'b0; faf <= 1'b0; end
    else begin
      if (wr) begin for (k = 0; k < W; k = k + 1) mem[wc + k] <= din[k]; wp <= wpn; end
      ff <= (lvl(wpn, rp) >= F) || (lvl(wp, rp) >= F);
      faf <= (lvl(wpn, rp) >= AF) || (lvl(wp, rp) >= AF);
    end
  // silicon test si12: rprst alone (rst 0) resets the READ side only, asynchronously and for as
  // long as it is high: read pointer 0, read data 0, E / AE forced (unit: -faE while held = AF still from the write
  // side's count with rp = 0); after the release the reads restart at word 0 (the words are still there).
  wire rrs = (rst === 1'b1) || (rprst === 1'b1);
  always @(posedge clkr or posedge rrs) if (RSYNC) rrsd <= rrs;
  always @(posedge clkr or posedge rrs)
    if (rrs) begin rp <= 0; q <= 18'd0; fe <= 1'b1; fae <= 1'b1; end
    else if (rrsd) begin rp <= 0; q <= 18'd0; fe <= 1'b1; fae <= 1'b1; end
    else begin
      if (rd) begin for (k = 0; k < 18; k = k + 1) q[k] <= (k < WR) ? mem[rc + k] : 1'b0; rp <= rpn; end
      fe <= (lvl(wp, rpn) <= E) || (lvl(wp, rp) <= E);
      fae <= (lvl(wp, rpn) <= AE) || (lvl(wp, rp) <= AE);
    end
  assign empty_flag = fe;
  assign aempty_flag = fae;
  assign full_flag = ff;
  assign afull_flag = faf;
  // REGMODE_B OUTREG: output register on clkr, enable orea & oreb, cleared with the read side (TD's eg_phy_fifo.v:
  // REGMODE = REGMODE_B, ore = ocea & oceb; TD sets REGMODE_A and _B together, t_s7fifo f_e). HYPOTHESIS: the silicon registers as that model; a chip test of a FIFO with OUTREG would prove it.
  always @(posedge clkr or posedge rrs)
    if (rrs) qo <= 18'd0;
    else if (rrsd) qo <= 18'd0;
    else if (u1(orea) && u1(oreb)) qo <= q;
  wire [17:0] qd = (REGMODE_B == "OUTREG") ? qo : q;
  assign dob = (WR == 18) ? qd[17:9] : qd[8:0];
  assign doa = qd[8:0];
endmodule

// ---------------------------------------------------------------- PLL (functional clock generator)
// Measures the reference period, VCO period = T_ref * REFCLK_DIV / (FBCLK_DIV * DIV of the feedback output),
// output k: period T_vco * CLKCk_DIV, 50 percent duty, delay ((CPHASE+1) mod DIV + FPHASE/8) VCO cycles after
// lock (CPHASE = DIV-1 is read as phase 0; assumption). Outputs stay low in reset (PLLRST_ENA) and
// until the lock; after a reset they start again with the next lock. Lock time, dynamic phase shift: see below.
module EG_PHY_PLL (clkc, extlock, stdby, refclk, fbclk, reset, load_reg, psdone, psclk, psdown, psstep, psclksel,
                   do, dclk, dcs, dwe, di, daddr);
  output [4:0] clkc;
  output extlock;
  input stdby, refclk, fbclk, reset, load_reg, psclk, psdown, psstep, dclk, dcs, dwe;
  input [2:0] psclksel;
  output [7:0] do;
  output psdone;
  input [7:0] di;
  input [5:0] daddr;
  parameter DYNCFG = "DISABLE";
  parameter IF_ESCLKSTSW = "DISABLE";
  parameter REFCLK_SEL = "INTERNAL";
  parameter FIN = "100.0000";
  parameter REFCLK_DIV = 1;
  parameter FBCLK_DIV = 1;
  parameter CLKC0_DIV = 1;
  parameter CLKC1_DIV = 1;
  parameter CLKC2_DIV = 1;
  parameter CLKC3_DIV = 1;
  parameter CLKC4_DIV = 1;
  parameter CLKC0_ENABLE = "DISABLE";
  parameter CLKC1_ENABLE = "DISABLE";
  parameter CLKC2_ENABLE = "DISABLE";
  parameter CLKC3_ENABLE = "DISABLE";
  parameter CLKC4_ENABLE = "DISABLE";
  parameter CLKC0_DIV2_ENABLE = "DISABLE";
  parameter CLKC1_DIV2_ENABLE = "DISABLE";
  parameter CLKC2_DIV2_ENABLE = "DISABLE";
  parameter CLKC3_DIV2_ENABLE = "DISABLE";
  parameter CLKC4_DIV2_ENABLE = "DISABLE";
  parameter FEEDBK_MODE = "NORMAL";
  parameter FEEDBK_PATH = "VCO_PHASE_0";
  parameter STDBY_ENABLE = "ENABLE";
  parameter CLKC0_FPHASE = 0;
  parameter CLKC1_FPHASE = 0;
  parameter CLKC2_FPHASE = 0;
  parameter CLKC3_FPHASE = 0;
  parameter CLKC4_FPHASE = 0;
  parameter CLKC0_CPHASE = 1;
  parameter CLKC1_CPHASE = 1;
  parameter CLKC2_CPHASE = 1;
  parameter CLKC3_CPHASE = 1;
  parameter CLKC4_CPHASE = 1;
  parameter GMC_GAIN = 7;
  parameter GMC_TEST = 14;
  parameter ICP_CURRENT = 14;
  parameter KVCO = 7;
  parameter LPF_CAPACITOR = 3;
  parameter LPF_RESISTOR = 1;
  parameter PLLRST_ENA = "ENABLE";
  parameter PLLMRST_ENA = "DISABLE";
  parameter PLLC2RST_ENA = "DISABLE";
  parameter PLLC34RST_ENA = "DISABLE";
  parameter PREDIV_MUXC0 = "VCO";
  parameter PREDIV_MUXC1 = "VCO";
  parameter PREDIV_MUXC2 = "VCO";
  parameter PREDIV_MUXC3 = "VCO";
  parameter PREDIV_MUXC4 = "VCO";
  parameter ODIV_MUXC0 = "DIV";
  parameter ODIV_MUXC1 = "DIV";
  parameter ODIV_MUXC2 = "DIV";
  parameter ODIV_MUXC3 = "DIV";
  parameter ODIV_MUXC4 = "DIV";
  parameter FREQ_LOCK_ACCURACY = 2;
  parameter PLL_LOCK_MODE = 0;
  parameter INTFB_WAKE = "DISABLE";
  parameter DPHASE_SOURCE = "DISABLE";
  parameter VCO_NORESET = "DISABLE";
  parameter STDBY_VCO_ENA = "DISABLE";
  parameter NORESET = "DISABLE";
  parameter SYNC_ENABLE = "ENABLE";
  parameter DERIVE_PLL_CLOCKS = "DISABLE";
  parameter GEN_BASIC_CLOCK = "DISABLE";
  // DRP (after the vendor's simulation model of the PLL): 32 x 8 registers, a write on posedge
  // dclk with dcs & dwe (DYNCFG ENABLE), the read address registered on posedge dclk with dcs, do = that register.
  // Registers only (no effect on the clocks). Start values + writable set = silicon map (DRP self-test of docs/44,
  // tpll_a config of the FPGA's PLL): writable (all 8 bits) 1..12, 16, 17;
  // writes to the other addresses are dropped. Start values of other PLL configs: not measured (only tpll_a uses DRP).
  // HYPOTHESIS: the silicon times a write and a read as this model; a read in the clock after a write on the chip would prove it.
  function [7:0] drp_init(input [4:0] a);
    case (a)
      5'd3, 5'd4: drp_init = 8'h31;   5'd5, 5'd7, 5'd11: drp_init = 8'h01;   5'd9, 5'd10: drp_init = 8'h09;
      5'd14: drp_init = 8'h08;   5'd15: drp_init = 8'h0C;   5'd18: drp_init = 8'h6D;   5'd19: drp_init = 8'h5B;
      5'd22, 5'd23: drp_init = 8'h04;   5'd24: drp_init = 8'h8A;   5'd26: drp_init = 8'h41;   5'd27: drp_init = 8'hC0;
      5'd28: drp_init = 8'h29;   5'd29: drp_init = 8'hA8;   5'd30: drp_init = 8'h42;   5'd31: drp_init = 8'h32;
      default: drp_init = 8'h00;
    endcase
  endfunction
  function drp_writable(input [4:0] a);
    drp_writable = (a >= 5'd1 && a <= 5'd12) || a == 5'd16 || a == 5'd17;
  endfunction
  reg [7:0] drp_mem [0:31];
  reg [4:0] drp_raddr = 5'd0;
  integer drp_i;
  initial for (drp_i = 0; drp_i < 32; drp_i = drp_i + 1) drp_mem[drp_i] = drp_init(drp_i);
  always @(posedge dclk)
    if (dcs && DYNCFG == "ENABLE") begin
      if (dwe && drp_writable(daddr[4:0])) drp_mem[daddr[4:0]] <= di;
      drp_raddr <= daddr[4:0];
    end
  assign do = drp_mem[drp_raddr];
  realtime t0 = 0, tref = 0;
  reg [4:0] c = 5'd0;
  localparam integer FBN = (FEEDBK_PATH == "CLKC0_EXT") ? CLKC0_DIV : (FEEDBK_PATH == "CLKC1_EXT") ? CLKC1_DIV :
                           (FEEDBK_PATH == "CLKC2_EXT") ? CLKC2_DIV : (FEEDBK_PATH == "CLKC3_EXT") ? CLKC3_DIV :
                           (FEEDBK_PATH == "CLKC4_EXT") ? CLKC4_DIV :
                           (FEEDBK_PATH == "CLKC0_INT") ? CLKC0_DIV : 1;   // vendor eg_phy_pll.v:388
  wire rs = (PLLRST_ENA == "ENABLE") && (reset === 1'b1);
  // Lock: low in reset, high with reference clock LOCK_CLOCKS in a row after it. The count of 256 (PLL_LOCK_MODE 0; each
  // mode doubles it) is that of the vendor's simulation model of the PLL, which counts oscillator clocks from its reset.
  // HYPOTHESIS: it is counted in reference clocks here, because a loop settles at the rate of its phase comparison;
  // a capture of extlock against refclk on the device would prove it.
  // The outputs use `locked`, so a testbench can force the net on extlock and the clocks run on.
  localparam integer LOCK_CLOCKS = 256 << PLL_LOCK_MODE;
  reg locked = 1'b0;
  integer lock_cnt = 0;
  assign extlock = locked;
  always @(posedge refclk or posedge rs)
    if (rs) begin locked = 1'b0; lock_cnt = 0; end
    else if (!locked) begin
      tref = $realtime - t0; t0 = $realtime;   // the last period before the lock counts
      lock_cnt = lock_cnt + 1;
      if (lock_cnt == LOCK_CLOCKS) locked = 1'b1;
    end
  // dynamic phase shift (DPHASE_SOURCE ENABLE), after TD's eg_dphase_sel: psstep is shifted in on psclk;
  // its rising edge, two psclk cycles later, moves output psclksel by one VCO eighth (psdown 0: later, 1:
  // earlier), applied to that output's next low phase. psdone as the vendor eg_dphase_sel (eg_phy_pll.v:539, 921):
  // ~phdone_r[1] | phdone_r[3] on the same psstep shift register = idles high, one low psclk cycle per step.
  integer dsh [0:4];
  reg [3:0] phr = 4'd0;
  assign psdone = ~phr[1] | phr[3];
  initial begin dsh[0] = 0; dsh[1] = 0; dsh[2] = 0; dsh[3] = 0; dsh[4] = 0; end
  always @(posedge psclk) if (DPHASE_SOURCE == "ENABLE") begin
    phr <= {phr[2:0], psstep === 1'b1};
    if (phr[1] && !phr[2])
      dsh[(psclksel[0] !== 1'b0) + 2 * (psclksel[1] !== 1'b0) + 4 * (psclksel[2] !== 1'b0)] =
        dsh[(psclksel[0] !== 1'b0) + 2 * (psclksel[1] !== 1'b0) + 4 * (psclksel[2] !== 1'b0)] + ((psdown === 1'b1) ? -1 : 1);
  end
  // PREDIV_MUXCn REFCLK (used by a unit-test image, docs/44) = the output divider counts the reference clock itself
  // (vendor eg_phy_pll.v:651 premux d[3] = refclk); CLKMINUS1 / CLKPLUS1 / ODIV_MUXCn REFCLK are not modelled (stop).
  initial if (PREDIV_MUXC0 != "VCO" && PREDIV_MUXC0 != "REFCLK" || PREDIV_MUXC1 != "VCO" && PREDIV_MUXC1 != "REFCLK"
              || PREDIV_MUXC2 != "VCO" && PREDIV_MUXC2 != "REFCLK" || PREDIV_MUXC3 != "VCO" && PREDIV_MUXC3 != "REFCLK"
              || PREDIV_MUXC4 != "VCO" && PREDIV_MUXC4 != "REFCLK"
              || {ODIV_MUXC0, ODIV_MUXC1, ODIV_MUXC2, ODIV_MUXC3, ODIV_MUXC4} !== {"DIV", "DIV", "DIV", "DIV", "DIV"}) begin
    $display("EG_PHY_PLL %m: PREDIV_MUX CLKMINUS1/CLKPLUS1 or ODIV_MUX REFCLK not modelled"); $finish;
  end
  `define EG4_PLL_OUT(K, DIV, CPH, FPH, EN, MUX) \
    initial begin : out_``K \
      realtime tv; integer ds; \
      if (EN != "DISABLE") forever begin \
        wait (locked); \
        tv = (MUX == "REFCLK") ? tref : tref * REFCLK_DIV / (FBCLK_DIV * FBN); \
        #((((CPH + 1) % DIV) + FPH / 8.0) * tv); \
        while (locked) begin c[K] = 1'b1; #(tv * DIV / 2.0); c[K] = 1'b0; ds = dsh[K]; dsh[K] = 0; \
          #(tv * DIV / 2.0 + ds * tv / 8.0); end \
      end \
    end
  `EG4_PLL_OUT(0, CLKC0_DIV, CLKC0_CPHASE, CLKC0_FPHASE, CLKC0_ENABLE, PREDIV_MUXC0)
  `EG4_PLL_OUT(1, CLKC1_DIV, CLKC1_CPHASE, CLKC1_FPHASE, CLKC1_ENABLE, PREDIV_MUXC1)
  `EG4_PLL_OUT(2, CLKC2_DIV, CLKC2_CPHASE, CLKC2_FPHASE, CLKC2_ENABLE, PREDIV_MUXC2)
  `EG4_PLL_OUT(3, CLKC3_DIV, CLKC3_CPHASE, CLKC3_FPHASE, CLKC3_ENABLE, PREDIV_MUXC3)
  `EG4_PLL_OUT(4, CLKC4_DIV, CLKC4_CPHASE, CLKC4_FPHASE, CLKC4_ENABLE, PREDIV_MUXC4)
  `undef EG4_PLL_OUT
  assign clkc = c;
endmodule

// Internal oscillator. Free-running clock; with STDBY = "ENABLE" a high osc_dis stops it (low).
// HYPOTHESIS: the silicon runs near the period of the vendor simulation library (1.9 ns half period); a count of osc_clk
// against the 10 MHz input on the chip would prove it. Only its existence matters to the round-trip regress.
module EG_PHY_OSC (input osc_dis, output osc_clk);
  parameter STDBY = "DISABLE";
  reg run = 1'b0;
  always #1.9 run = ~run;
  assign osc_clk = run & ~(STDBY == "ENABLE" && osc_dis === 1'b1);
endmodule

// Multiboot request (config block, not fabric). The real config controller reloads the FPGA from
// {address, 16'h0000} on a low pulse of rebootn; that is not modelled. The model counts falling edges and
// reports them, so testbenches can check when (and whether) a design requests a reboot.
module EG_LOGIC_MBOOT(input rebootn, input [7:0] dynamic_addr);
  parameter ADDR_SOURCE_SEL = "STATIC";
  parameter STATIC_ADDR = 8'b00000000;
  integer reboots = 0;
  wire [7:0] addr = (ADDR_SOURCE_SEL == "DYNAMIC") ? dynamic_addr : STATIC_ADDR;
  // count only 1 -> 0 transitions; X during the time-0 initialisation of the netlist is not a request,
  // but an X (or 0 without a preceding 1) later on is reported
  reg last = 1'bx;
  always @(rebootn) begin
    if (last === 1'b1 && rebootn === 1'b0) begin
      reboots = reboots + 1;
      $display("MBOOT: rebootn fell at %0t -> reload from 0x%02x0000 (%0d)", $time, addr, reboots);
    end else if ($time > 0 && rebootn !== 1'b1 && last !== 1'b1)
      $display("MBOOT: WARNING rebootn=%b at %0t without a preceding 1", rebootn, $time);
    last = rebootn;
  end
endmodule

// ---------------------------------------------------------------- clock primitives
// EG_PHY_CSB (gclk_csb, dynamic clock switch / gating): per input an enable = sel & ce (unconnected = 1), latched
// while that input clock is low (glitch-free gating as a latch-based clock gate); output = OR of the gated inputs.
// TD's own model is encrypted; HOLD / INITOUT / PRESELECT / TESTMODE are accepted but not modelled.
module EG_PHY_CSB (clko, ce, clki, sel, ignr);
  output clko;
  input [1:0] ce, clki, sel, ignr;
  parameter HOLD = "YES";
  parameter INITOUT = "0";
  parameter PRESELECT = "NONE";
  parameter TESTMODE = "DISABLE";
  wire [1:0] en;
  reg [1:0] el = 2'b00;
  assign en[0] = (`EG4_Z(sel[0]) ? 1'b1 : sel[0]) & (`EG4_Z(ce[0]) ? 1'b1 : ce[0]);
  assign en[1] = (`EG4_Z(sel[1]) ? 1'b1 : sel[1]) & (`EG4_Z(ce[1]) ? 1'b1 : ce[1]);
  always @* if (clki[0] !== 1'b1) el[0] = en[0];
  always @* if (clki[1] !== 1'b1) el[1] = en[1];
  assign clko = (clki[0] === 1'b1 && el[0]) || (clki[1] === 1'b1 && el[1]);
endmodule

module EG_LOGIC_BUFG (o, i);
  output o;
  input i;
  assign o = i;
endmodule

// TD's wrapper: CSB with ce = 11, sel = {s, ~s}
module EG_LOGIC_BUFGMUX (o, i0, i1, s);
  output o;
  input i0, i1, s;
  parameter INIT_OUT = "0";
  parameter PRESELECT_I0 = "TRUE";
  parameter PRESELECT_I1 = "FALSE";
  EG_PHY_CSB m (.clko(o), .ce(2'b11), .clki({i1, i0}), .sel({s, ~s}), .ignr(2'b00));
endmodule

// IO clock of a bank (TD model: with STOPCLK ENABLE, stop gates the clock after two falling edges)
module EG_PHY_IOCLK (clki, stop, clko);
  input clki, stop;
  output clko;
  parameter STOPCLK = "DISABLE";
  reg e1 = 1'b0, e2 = 1'b0;
  wire st = (STOPCLK == "ENABLE") && (stop === 1'b1);
  always @(negedge clki) begin e1 <= !st; e2 <= e1; end
  assign clko = (STOPCLK == "ENABLE") ? (clki & e2) : clki;
endmodule

// clock divider of a bank (TD model without GSR): clkdiv1 = clki gated by the synchronised reset, clkdivx = a
// down counter (DIV 2: bit 0, DIV 4: bit 1) held at 0 while rst or !rls
module EG_PHY_CLKDIV (clki, rst, rls, clkdiv1, clkdivx);
  output clkdiv1, clkdivx;
  input clki, rst, rls;
  parameter GSR = "DISABLE";
  parameter DIV = 2;
  wire sr = (rst === 1'b1);
  wire rl = `EG4_Z(rls) ? 1'b1 : rls;
  reg s1 = 1'b0, s2 = 1'b0, rd = 1'b0;
  reg [2:0] cnt = 3'b000;
  always @(posedge clki) begin s1 <= sr; s2 <= s1; end
  always @(posedge clki or posedge sr) if (sr) rd <= 1'b0; else rd <= 1'b1;
  wire setn = rd & rl;
  always @(posedge clki or negedge setn) if (!setn) cnt <= 3'b000; else cnt <= cnt - 1'b1;
  assign clkdiv1 = clki & ~s1 & ~s2;
  assign clkdivx = (DIV == 2) ? cnt[0] : cnt[1];
endmodule

module EG_LOGIC_BUFIO (clki, rst, coe, clko, clkdiv1, clkdivx);
  input clki, rst, coe;
  output clko, clkdiv1, clkdivx;
  parameter GSR = "DISABLE";
  parameter DIV = 2;
  parameter STOPCLK = "DISABLE";
  // as TD's wrapper: STOPCLK and GSR are not passed on (TD also writes no IOCLK.STOP bit for it, t_bufio4)
  EG_PHY_IOCLK io (.clki(clki), .stop(rst), .clko(clko));
  EG_PHY_CLKDIV #(.DIV(DIV)) dv (.clki(clko), .rst(rst), .rls(coe), .clkdiv1(clkdiv1), .clkdivx(clkdivx));
endmodule
