# chip/ - bench of the scope chip

What each script of this folder checks, one section per file. The file header is the short form of its section.
Place and route and the checks on the routed design: `fpga/common/flow/README.md`.

### verify.sh

Whole chip on its pins: tb_chip.v on the emitted chip of three images (regmap_v3.IMAGE_KINDS),
damages, the ADC pin order of the emitted chip against the board (adc_pins_check.py), quick
synthesis with the block RAM and multiplier budget of the EG4X20. Variants: product = the default
emit; test = HDS_IMAGE=debug (debug rows 0x91-0x9F); unit = HDS_IMAGE=unit (product + timing test
bank, with the debug rows). Damages that must be caught: damages.tsv. Checks per undamaged run:
checks.tsv. Exit 0 only when the last line is `VERDICT chip PASS ...` (format:
fpga/common/verify/README.md; other results: FAIL, FAIL-budget, FAIL-synth). Run from the directory that
holds fpga/ and toolchain/:
  AMARANTH_PY=<python with amaranth> bash fpga/scope/verify/chip/verify.sh
With HDS_BOARD=hds2102_ls the script judges the product image, the only one of that board: pin check, crossing check with its
self-test, budget. There is no testbench for that chip yet: the script prints that none ran, and the verdict has the fields
`board=hds2102_ls sim=not-run dmg=not-run pins=PASS|FAIL`. The function `board_bench` is the place of its call. The netlist mode
and the argument `damages` are refused for that board.
Netlist mode, only the pin and bus rows on the netlist after place and route (fpga/common/flow/pnr.sh writes
hds_s7pnr_s<S>.v). A product image also gets the signal path rows and, when they pass, one damage
run on the same netlist: a dead ADC pad (testbench plusarg +adc_bit_stuck) that must be caught:
  NETLIST_V=<netlist> [HDS_IMAGE=debug for a test image] HDS_BUILD_NL=<build word of the image> bash fpga/scope/verify/chip/verify.sh
Its last line is `VERDICT chip-netlist PASS|FAIL-sim|FAIL-mboot|FAIL-dmg ok=<n> bad=<n>
dmg=<caught/run> mboot=<line of mboot_log_check.sh>`.

### tb_chip.v

Testbench of the whole chip: the emitted top hds307s_fpga on its pins, with models of the PLLs
and the other hard blocks (toolchain/sim). Run by fpga/scope/verify/chip/verify.sh; damages.tsv lists
the faults it must catch.

Board side: a 10 MHz oscillator, the MCU bus (GD32 EXMC, extended mode A at 120 MHz: tasks wr and
rd; the board swaps data bits 13 and 14 on the way to the pads) and, in the product image, the
two analog-to-digital converters (task adc_rows: the signal path from the ADC pins to the bus).

Images, one per define (regmap_v3.IMAGE_KINDS):
  none      product image: the debug rows 0x91-0x9F (page 1) are absent (read 0, writes ignored); the
            screenshot rows 0x60-0x65 answer
  -DTEST    test image (emitted with HDS_IMAGE=debug): page 1
  -DUT      unit-test image (HDS_IMAGE=unit): product + timing test bank
  -DNETLIST netlist after place and route: pin and bus rows only, in the product image with the signal path; with -DTEST
            for a test image
+adc_bit_stuck (product image, also with -DNETLIST): the pad of CH1 bit 3 stays 0; the run ends
after the signal path rows. The last line is RESULT ok=<checks passed> bad=<checks failed>, or
TIMEOUT for a void run.

### adc_pins_check.py

Which pad feeds which sample bit in the emitted chip, against the wiring of the circuit board that is typed into the script. The
environment variable HDS_BOARD names the board of the chip.
 - Parallel converters: every bit of the front end inputs `adc__a` (CH1) and `adc__b` (CH2), followed through the module instances
   to the output q0 of an input register EG_LOGIC_IDDR and from its input to the pin of the chip.
 - LVDS link: every bit of `lanes` of the capture part (4n .. 4n+3 = lane n; 0 to 7 = group A, 8 to 15 = group B), followed to the
   outputs q0 .. q3 of a 1:4 input register EG_LOGIC_IDDRx2, from its input to the pin and by pins.csv of the board to the ball;
   both clock pins of the register, followed through their clock buffer and PLL to the ball of the reference (K3), the word clock
   with half the rate of the bit clock. The rate and the phase of the clocks are not judged.
A run on a good chip also has to find the damaged copies of the same text. What the chip computes with these inputs is shown by a
testbench.

### cdc_cross_check.py

Clock crossings of the emitted chip: every flip-flop whose data input depends on a flip-flop of another clock domain
must be a flip-flop of a synchroniser cell (fpga/common/cdc.py) or be listed with its reason: in cdc_cross.tsv (crossings
that every board has), in cdc_cross_link.tsv (the boards with a serial link to the ADC), in cdc_cross_<board>.tsv or, for the test image alone, in cdc_cross_test.tsv. The environment variable HDS_BOARD names the board of the chip; its
package gives the top module and the clock net of each domain.

    python3 -I cdc_cross_check.py CHIP.v [TABLE ...]       the check (exit 0 = PASS, 1 = FAIL)
    AMARANTH_PY=<python with amaranth> python3 -I cdc_cross_check.py --selftest     the check on damaged trees of that board (cdc_cross_cases.py)

Model of the text (the Verilog of `python -m scope.emit chip`, hierarchical, one module per block):
 - a state element is a reg written in `always @(posedge clk)`, a memory written there, a DFF instance and the outputs of the
   clocked primitives (EG_LOGIC_IDDR/IDDRx2/ODDR, EG_PHY_MULT18, EG_PHY_BRAM32K; BRAM pins ending in a/b follow clka/clkb;
   of the 1:4 input register IDDRx2 only d follows sclk, the bit clock, every other pin follows pclk, the word clock);
   the outputs extlock and psdone of a PLL count as state elements of the domain `async`, which no flip-flop is in: a
   synchroniser cell of one bit takes them without a row, any other reader needs one;
 - its domain is the root of the clock net: followed backwards through plain assigns and plain port connections up to the net
   that a primitive (EG_PHY_GCLK) drives or that has no driver, named as in DOMAIN_CLOCK / LINK_CLOCK of the board package
   (a domain of one part only: the net without `_clk`; the bus strobe: its pin); pins of the board have no domain;
 - the data input of a state element is every net read in its always block (conditions, address and enable too) or on a pin
   of the primitive, followed through assigns, always @* blocks and ports back to state elements (signal granularity: a
   vector counts as one signal); inout nets are pads and carry no domain;
 - an assignment target is `name`, `name[..]` or a concatenation `{ a, b }` left of `=` / `<=` outside any bracket; a `<=` right
   of an assignment is the unsigned compare (both operands are read); a target of any other form fails the check with the tokens;
 - a crossing = a state element with an input from a state element of another domain. Allowed without a row: the first flip-flop
   of a synchroniser cell (all regs of its module are named stage<N>: the library FFSynchronizer that cdc.py builds) that takes
   exactly one bit, copied through plain assigns / port connections of one bit nets from one register of the other domain. Every
   other crossing, a cell with a bus or logic on its input included, needs a row of a table: sink net (path/name; several
   with commas between them = one row for each), sink domain,
   source domains, source registers, reason. The source registers are compared exactly with the registers the sink reads from the
   other domains; a register read in part is written with its bits (`reg[3]`, `reg[9:8]`, runs comma separated). The bits follow
   a copy `a[3:2] = b`, `assign a = b[7:6]` and a connection `.p(b[7:6])` of a module port or of an input pin of a primitive;
   any other logic reads every bit of its inputs.
   A row that matches no crossing fails (stale), a row whose domains or registers differ fails with the registers named;
 - the output register of a synchronous memory read port is the register `_<N>_` that is assigned one word of the memory and
   nothing else. N is the emit order, so when the memory is its only source of another domain the crossing is named
   `read port of <memory>`; a table row with the sink `read port` stands for that crossing of every memory in its source field;
 - a pin of a primitive that PRIMS does not list is an input (clock enable, reset, ...): a net of another domain on it is a crossing.
Not judged: the unit image (its timing test bank crosses the domains on purpose), the clock pins
themselves, the inputs of the PLL / MBOOT, pins of the board (no domain).

### mk_held_vh.py

Not seen by the held-register list: the output registers of memories and of hard blocks (RAM, multiplier). They have
no reset either; what they feed is a register with a reset or data under a valid bit.
