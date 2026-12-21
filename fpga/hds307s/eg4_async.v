// Asynchronous corner of the FPGA design (docs/43): logic Amaranth cannot express, instantiated from Amaranth with
// Instance like a primitive. Not emitted: fpga/verify/chip/pnr.sh appends this file to the emitted chip.v, and the
// chip testbench (fpga/verify/chip/verify.sh) compiles it next to it.
// eg4_latch: a level-sensitive latch with a power-up value (transparent while en = 1). Used for the multiboot key and
// address latches mb_key_<slot> / mb_addr<k> (fpga/hds307s/clk_io.py MultibootTrigger); they must hold without any clock running.
module eg4_latch #(parameter INIT = 1'b0) (input en, input d, output q);
  reg l = INIT;
  always @* if (en) l = d;
  assign q = l;
endmodule
