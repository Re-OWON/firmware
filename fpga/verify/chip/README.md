# chip checks

What each check of this folder proves, one section per file. The file header is the short form of
its section. Names in capitals that a script reads or prints (PNR_*, HDS_*, NET_TERMS_CHECK, ...) are
code and are written as the script has them.

The build tools named below (the scripts that connect the yosys, nextpnr and prjeagle forks, and the
chip data they read) are not part of this tree. Which script needs which of them:
`fpga/verify/README.md`, "Flow scripts that need files this tree does not contain".

### cdc_cross_check.py

Clock crossings of the emitted chip: every flip-flop whose data input depends on a flip-flop of another clock domain
must be a flip-flop of a synchroniser cell (fpga/hds307s/cdc.py) or be listed in cdc_cross.tsv with its reason.

    python3 -I cdc_cross_check.py CHIP.v [cdc_cross.tsv]       the check (exit 0 = PASS, 1 = FAIL)
    AMARANTH_PY=<python with amaranth> python3 -I cdc_cross_check.py --selftest     the check on damaged trees

Model of the text (the Verilog of `python -m hds307s.emit chip`, hierarchical, one module per block):
 - a state element is a reg written in `always @(posedge clk)`, a memory written there, a DFF instance and the outputs of the
   clocked primitives (EG_LOGIC_IDDR/ODDR, EG_PHY_MULT18, EG_PHY_BRAM32K; BRAM pins ending in a/b follow clka/clkb);
 - its domain is the root of the clock net: followed backwards through plain assigns and plain port connections up to the net
   that a primitive (EG_PHY_GCLK) drives or that has no driver; pins of the board and the PLL have no domain;
 - the data input of a state element is every net read in its always block (conditions, address and enable too) or on a pin
   of the primitive, followed through assigns, always @* blocks and ports back to state elements (signal granularity: a
   vector counts as one signal); inout nets are pads and carry no domain;
 - an assignment target is `name`, `name[..]` or a concatenation `{ a, b }` left of `=` / `<=` outside any bracket; a `<=` right
   of an assignment is the unsigned compare (both operands are read); a target of any other form fails the check with the tokens;
 - a crossing = a state element with an input from a state element of another domain. Allowed without a row: the first flip-flop
   of a synchroniser cell (all regs of its module are named stage<N>: the library FFSynchronizer that cdc.py builds) that takes
   exactly one bit, copied through plain assigns / port connections of one bit nets from one register of the other domain. Every
   other crossing, a cell with a bus or logic on its input included, needs a row of the table: sink net (path/name), sink domain,
   source domains, source registers, reason. The source registers are compared exactly with the registers the sink reads from the
   other domains; a register read in part is written with its bits (`reg[3]`, `reg[9:8]`, runs comma separated). The bits follow
   a copy `a[3:2] = b`, `assign a = b[7:6]` and a port connection `.p(b[7:6])`; any other logic reads every bit of its inputs.
   A row that matches no crossing fails (stale), a row whose domains or registers differ fails with the registers named;
 - the output register of a synchronous memory read port is the register `_<N>_` that is assigned one word of the memory and
   nothing else. N is the emit order, so when the memory is its only source of another domain the crossing is named
   `read port of <memory>`; a table row with the sink `read port` stands for that crossing of every memory in its source field;
 - a pin of a primitive that PRIMS does not list is an input (clock enable, reset, ...): a net of another domain on it is a crossing.
Not judged: the unit image (its timing test bank crosses the domains on purpose), the clock pins
themselves, the async inputs of the PLL / MBOOT, pins of the board (no domain).

### cross_bound.py

Bound of the clock crossings on a routed design (fpga/hds307s/cdc.py: handover_words, pulse_to, cross_flag).
Two kinds of pair, one spec each:
  LAUNCH=CAPTURE:PERIOD  every path from a register of the launch clock to a register of the capture clock must arrive
                         within 2 periods of the capture clock (PERIOD in ns). A pair without a path = FAIL. For
                         CORE=LCD these are the held words with their index and the request toggle, for CORE=PS the
                         capture phase beside its load pulse, that pulse and the control bits of the ADC clock pads.
  LAUNCH=CAPTURE:sync    every path ends in the first stage of a synchronizer: the capture pin is the direct register
                         input mi of a slice, its data net is the output q of a register, and every load of the capture
                         register's output is the mi pin of a register on the capture clock (the second stage). A pair
                         without a path passes (the clock name has to occur in the netlist, else FAIL).
  LAUNCH=CAPTURE:sync+   as sync, but a pair without a path = FAIL: for a pair the design always has (LCD=CORE: the
                         request flags of cdc.py cross_flag), so a cut or empty analysis text is no PASS.
Not judged here: the route between the flip-flops of one synchronizer. Both have the receiving clock, so it is a path
inside that clock and must arrive within one period of it: the clock constraints made from clock_table.py, which cover
every clock, and the setup result of the static timing analysis of the same routed design (sta.tsv there).
Input = the text that prjeagle.sta.analyze prints with --cross, and the netlist it ran on (NET names of the clocks:
clock_map.tsv of the pre-flash STA, sta_domains.json of the build run):
    python3 -m prjeagle.sta.analyze --db DB hds.v dec.sdf --clock ... --cross CORE=LCD --cross LCD=CORE > cross.txt
    python3 fpga/verify/chip/cross_bound.py cross.txt hds.v CORE=LCD:154 LCD=CORE:sync
Prints one line per pair and every failing path; last line CROSS_BOUND PASS|FAIL. Exit 0 = PASS, 1 = FAIL, 2 = usage.

### gclk_from_nl.py

Global-clock driver list of our own decoded bitstream (prjeagle.netlist --out dir), for prjeagle.verilog --gclk (
called by chip/flow_build.sh). A net is global when one of its decoded arcs sits in a gclk_ctmux tile (centre mux of the
global network). The list comes from our own image, not from the vendor tool's reference decode (that list wraps
our pad net in a fake EG_PHY_GCLK and the timing run is void).
Known limits (a missed global = no list entry: the PLL / pad domain timing is void; a non-OUTS fabric clock is untimed
either way, simulation is its check):
- the decoder adds a VTK0 arc only for HSPXnL/R: a VTK0 clock used only in x=16 (VPBX) has no arc here;
- a pad GCLK whose only load is the PLL refclk arm is refused by the fork (eg4.cc pack_gclk); the TD reference
  g1g_T7_x40y71 lists its pad GCLK with fabric loads (10 fabric clocks + pll2).
The cap is 16 global nets PER CHIP HALF (ctmux x16y18/19 = rows 0-35, x16y54/55 = rows 36-71; track numbers reused per
half = separate wires), so a chip-wide count > 16 is legal when each half <= 16.
usage: gclk_from_nl.py NL_DIR OUT.json

### pad_table_check.py

Pad electrical gate (light; called by chip/pnr.sh per seed):
the run's IOL electrical terms (<run>/decoded.json = the eg4_bitgen term list, read with
prjeagle.padtable io_settings) equal the own pad table fpga/hds307s/pins.py pad_table() per ball.
Needs two of the build tools: the script that makes the decoder prjeagle importable, and the pin table pins.csv (package
pins of the chip with the net names of the board). A tree without them can run neither the check nor its --selftest.
Ball -> IOL site: pins.csv pad column P<side><n><letter> (prjeagle.padtable SIDE_XY: l x=0 y=n, r x=40 y=n,
t x=n y=71, b x=n y=0; letter A..D = IOL0..3); net -> ball: pins.csv net column (the pins.txt flow_build.sh writes).
Expected keys per ball: MODE + every PAD_KEYS value != UNSET, PULLUP included: eg4_bitgen keeps the cell's PULLMODE
term. A bit decode (<run>/tiles/decoded.json, prjeagle.unpack_fast) has no PULLUP term (it is in no
expression of the database of TD, the vendor tool) and is not this checker's input. The pull-up needs no
bit (fpga/hds307s/pins.py; the pull of the silicon is not measured, see there). Compared keys: MODE + PAD_KEYS; register / mux keys (TSMUX, *DFFMODE,
*DDRMODE, ...) are not electrical and not compared. A decoded IOL with an electrical term outside the expected balls FAILS.
--damage NET:KEY=VAL alters one table value before the compare (damage case; must FAIL on a passing run).
--selftest: synthetic decode built from the table (encoding = prjeagle.padtable io_settings regex 'PROPERTY(IOL<n>.<key>,<val>)'
on 'iol_*' tiles) -> PASS; one table value altered -> FAIL; one extra electrical term -> FAIL.
Last line PAD_TABLE_CHECK PASS|FAIL.
Usage: pad_table_check.py DECODED.json [--damage NET:KEY=VAL] | --selftest

### pins_elec.py

Pad electrical keys from our own pad table (light; called by chip/flow_build.sh).
pins.txt ("net ball" lines) gets IOTYPE / DRIVE / SLEWRATE / PULLMODE of fpga/hds307s/pins.py pad_table() per net (keys
!= UNSET, in pins.py PIN_FILE_KEYS order): nextpnr copies them onto the IOB / EG_PHY_PAD cells (fork
uarch/eg4.cc) = the cell parameters eg4_bitgen writes, and the fork's PAD timing signature hits TD's learned
pad keys. SRMODE is not written into the pin file (the fork would copy it onto the PAD cells, and the timing signature
keeps register keys -> td_pad_nodata risk); the whole row incl. SRMODE goes to PADS.json for eg4_bitgen --pads.
PADS.json: {ball: {"net", "MODE", IOTYPE, DRIVE, SLEWRATE, PULLMODE, SRMODE}} (UNSET = "-" = no term).
Own sources only: the decoded configuration of the vendor tool's reference image (not published) is read by checkers
only (the pad drive check of the packaging step, pll_post.py, the comparison with a stored run), never here.
Usage: pins_elec.py PINS.txt PADS.json [--from-csv PINS.csv]   (rewrites PINS.txt, writes PADS.json; one count line;
--from-csv: PINS.txt is first written as the "net ball" lines of the rows of PINS.csv (the pin list) that have a net)

### tdc_cells.py

Pre-placement gate of the unit-test image (docs/developer/44-unittest.md; light; called by chip/flow_build.sh when
HDS_IMAGE=unit): the TDC test structures survive synthesis as built. On the legalized synth.json of the unit image: A1 / A3 / A5 = 16 distinct LUT4
cells driving ut_tdc_lut0..7 / ut_tdc_fan0..3 / ut_tdc_dsplut0..3, 64 distinct DFF driving ut_tdc_fanI_loadJ, 6 distinct DFF driving
ut_tdc_cap_{half,lut,carry,fan,bram,dsp,ref} with 6 distinct D nets (half and ref both take the launch net by design: A0 differs
only in its falling-edge clock), ut_tdc_carry top bit from a carry chain of >= 24 legalized carry slices (2 bits each,
walked over fci; e.g. 25 EG_PHY_MSLICE) or >= 48 AL_MAP_ADDER cells (unlegalized, walked over c), 1 block RAM named
ut_tdc_mem, 1 EG_PHY_MULT18 named ut_tdc_dsp (A5), 64 distinct DFF driving ut_ocv_cap_<k> with D = the ref D net (A6:
no merge, no LUT in front of D). Prints the counts; exit 1 = a missing or merged cell -> no pnr.
Usage: tdc_cells.py synth.json

### net_terms_check.py

Cell parameters and ties between synthesis and bitstream (light; called by chip/pnr.sh per seed).
Reads the decode of the bits of fpga.bin (the decoded.json that the decode step of
chip/flow_build.sh writes into tiles/ of the run directory), never the term list the bitgen wrote
(the decoded.json directly in the run directory): a term of that list is no proof of a bit. Why: the bitgen silently drops a PROPERTY the bit database
does not know: a cell parameter the synthesis asked for can vanish between synth.json and fpga.bin
with no other gate noticing (an OUTREG block RAM without register bit reads one clock early). And
unused block RAM / multiplier / pad inputs stay open, never tied to 0 (ties to 0 on unused block RAM
address bits scrambled the LCD of every rebuilt image).

(a) PARAMETERS. Cells: EG_PHY_BRAM, EG_PHY_FIFO, EG_PHY_BRAM32K, EG_PHY_MULT18, EG_PHY_PLL (parameters from routed.json, which
    must equal synth.json per type / name / value: nextpnr changed or lost nothing) and the pad cells EG_PHY_PAD / IOB (born in
    nextpnr, so routed.json only; synth.json has no pad cell). Per cell, located by its BEL XnYm/NAME (decoded tile x/y, block
    prefix EMB<n> / EMB32K<n> / MULT18_<n> / PLL / IOL<n>), every parameter must have
      - a decoded PROPERTY(<block>.<NAME>,<VALUE>) of the same value, or
      - for the numeric PLL parameters, SELECTOR(PLL,<NAME>,<bit>) terms whose bit set is the value in the db encoding
        (PLL_SEL_OFFSET), or
      - an entry in NO_TERM (parameter without a bit, with its reason; a decoded term of another value still FAILs), or in
        VALUE_ALIAS (decoded spelling differs), or
      - a term of SHARED_BIT: two parameters set the same bit and the decode names one of them; neither term = FAIL.
    A parameter in none of them = FAIL (cell, parameter, value printed). Block RAM, 32K block RAM and multiplier are compared
    both ways: a decoded term the cell never asked for = FAIL too. Pads and PLLs one way only (the bitgen adds registers /
    tristate terms of its own: TO_DFFMODE, TSMUX INV).
(b) TIES, read from routed.json (which pins are tied is no term of a decode).
    A constant-0 tie = a cell input on a net driven by the GND_DRV cell (or a literal "0"). Counted per cell kind on
    UNUSED inputs only, defined by mode and width:
      block RAM (9K, 32K): a control pin cea/ceb/wea/web/ocea/oceb/rsta/rstb/csa/csb whose paired *MUX parameter is a
        constant (0 or 1, not SIG): the mux ignores the pin; every address bit addra/addrb (a constant address bit is depth the
        design does not use; ASSUMPTION: which end of the address is unused for a wide word is not known, so none is exempt);
        data bit dia/dib[i] with i >= DATA_WIDTH of its port.
      multiplier (MULT18X18C): the control pins cea ceb cepd rstan rstbn rstpdn signeda signedb whose *MUX parameter
        (CEAMUX ... SIGNEDBMUX) is a constant. The operand pins a/b[17:0] are all in use in this mode (18 x 18), a zero in an
        operand is data: counted as INFO only (zero-extension of a narrow operand cannot be told from used data).
      pad (EG_PHY_PAD / IOB): rst unless OUTRSTMUX or INRSTMUX is RST; do unless MODE is OUT / BI / BIDIR; ts unless MODE is
        BI / BIDIR.
    PLL control inputs are driven on purpose (the chip reads an open primitive input as 1) and not counted.
    Above 0 = FAIL.
(c) START CONTENT of the block RAMs (9K and 32K). The cell's INIT_xx / INITP_xx parameters of synth.json must equal the memory
    block the decoder dumped from fpga.bin (RUN_DIR/dump/bram/t0_id<N>.bin, written by prjeagle.bitfile from the blocks of the
    bitstream itself, not the generator's own bram/ dir). N = the decoded SELECTOR(<blk>,RID,..) of the cell's block (the
    WID selector must give the same number). Layout of a block (1152 bytes = 1024 words of 9 bits, word 0 first, MSB first;
    the layout that the bitstream generator of prjeagle writes, found from images made by TD; the same for every DATA_WIDTH mode):
      9K cell:  one block id N, word k = {INITP bit k, INIT byte k}   (INIT = INIT_00 .. INIT_1F, INITP = INITP_00 .. INITP_03,
                each parameter a 256-bit string, INIT_00 the lowest bits)
      32K cell: blocks N .. N+3 (N a multiple of 4), word k of block j = INIT byte 1024 j + k, bit 8 = 0
    All 9 bits of every word are compared (the 8 content bits of a 32K word are the ones counted in the verdict line).
    A cell with no INIT_xx / INITP_xx parameter at all is NOT "content 0": the generator writes no block for it (the
    presence of the parameters decides, not their value), while the RID / WID selectors are still written, and the decoder
    dumps only the blocks that are present in the bitstream. So such a cell is "content not defined": FAIL when a
    block of its id exists. An all-zero INIT with the parameters present = a zero block that must exist. A dumped block that
    no cell with INIT owns = FAIL. No block dir given = FAIL. 0 cells compared = FAIL, but for an image without block RAM:
    no block RAM or FIFO cell in synth.json and in routed.json, no block RAM tile and no dumped block in the decode.
    (The netlist writer of the build tools, which turns the decode back into Verilog, reads a missing
    block file as 1024 zero words and writes no INIT parameter for all-zero content: in the decoded netlist "no INIT" and "zero
    INIT" look alike. This gate is stricter on purpose: it compares the presence of the block too.)
    (the verdict line prints cells, blocks and bits compared.)
Data on neither table is a finding: never widen the tables to hide a FAIL. Usage: net_terms_check.py
RUN_DIR [--bram DIR] | --synth S.json --routed R.json --decoded D.json --bram DIR | --selftest
(RUN_DIR alone reads the files of RUN_FILES in it.)
Last line NET_TERMS_CHECK PASS|FAIL (--selftest: NET_TERMS_CHECK SELFTEST PASS|FAIL).

### pnr.sh

Whole-chip place and route + bitstream + timing (cwd = the tree root, a fresh copy of the tree):
emit chip.v, per seed chip/flow_seed.sh + chip/flow_build.sh (yosys, the legalizer eg4_legalize,
nextpnr EG4 fork with free placement and the clock constraints clocks.sdc of the emit; chip.v
keeps the pad nets of the pin list pins.csv, bitgen, decode), then per seed the gates below, the
per-clock Fmax lines of nextpnr, pll_post.py (decoded PLL checks + STA) and the decoded STA with
RTL endpoint names (sta_names.py). One emit, the seeds in parallel (run names s7pnr_s<SEED> under
fpga/build/pnr/runs/; netlists fpga/build/pnr/hdssim/hds_<NAME>.v).
  bash fpga/verify/chip/pnr.sh [SEED...]   (in a fresh copy of the tree, by the job script of the build tools; default seeds 1-6)
Per seed: fpga/build/pnr/runs/s7pnr_s<SEED>/pnr_verdict.txt = PASS or FAILED; exit code 0 = every
seed passed. Own sources only: pad table fpga/hds307s/pins.py pad_table()
(chip/pins_elec.py -> pins.txt + pads.json -> prjeagle.bitgen --pads), own bitstream header script
hds307s_header, per-seed gate chip/pad_table_check.py. Knobs (env): PNR_NO_STOCK_REF=1 (no reference STA table: no failing endpoint is allowed),
PNR_FORK (nextpnr fork, list below), PNR_STOPITER (router2/stopIter, default 300; the fork's own
default is 0), PNR_LUT, EG4_ABC9, EG4_RIPPLE_SLICE, PNR_HEAPCFG,
PNR_PREDICT, HDS_IMAGE=unit (unit-test image); diagnosis only: PNR_HEAP_TW, PNR_HEAP_BETA,
PNR_NEG_NOPAD, IOL_REF. Netlist per fork: forks.tsv column nl -> PNR_NL for flow_build.sh: synth =
nextpnr reads synth.json of eg4_legalize (every row of the table before ec25787n1s0); synth0 = it reads the
yosys output synth0.json and the fork's pack() legalizes (pack.cc legalize(), the C++ port of
eg4_legalize) with the EG4_RIPPLE_SLICE / EG4_NO_RIPPLE_FF / EG4_LUTG knobs as -o options. Image
(required): HDS_BUILD=<4 hex digits of the image commit> (register 0x06; refused when unset),
HDS_IMAGE=product|debug|unit|restore (default product; debug = page 1 of the unit test bank, unit = the
whole bank, restore = the restore chip, docs/43; an unknown value is refused); both reach the log line below and the stamp DEVIATIONS
line (image=..., build=...).
The restore image has no PLL0, no core clock and no register behind its bus reads. Its run takes the
clock list `RESTORE_PLL_CLOCKS` and prints one line "check not asked of the restore image" for each
check that needs those parts: the crossings of the core and `ps` clocks (asked instead: oscillator clock
to `lcd` ends in a synchronizer, and has a path), and the strobe and data registers of `bus_io.awk`
(asked instead: all 16 output enables, and the pad to pad read path within the same limit). The rule of
`pll_post.py` about clocked pad registers may find none, and the start value check (const_reg_check) has
an empty list of constant bits. Every
other check is the same, `nwe_hold.py` included.

### forks.tsv

nextpnr forks of chip/pnr.sh PNR_FORK: the table that chip/fork.sh reads (pnr.sh, the packaging script s7pkg
and the scripts regress_td and eg4_nlflow of the build tools; docs/GLOSSARY.md) and the comparison with a stored run. TAB separated; the first non-# line
is the header. Binary = snap/<bin> of the nextpnr fork tree, not published (lineage <bin>.src must name <tar>), chip database =
snap/<dbn>. Each fork = its predecessor + the change in the note column; only forks still in use are listed (the default, forks a
package stamp under fpga/build/pkg names, forks an open or WATCH row or a script names); the removed rows are in
the authors' archive, recorded runs on them are judged from their logs, not re-run.
pkg=1: the packaging script s7pkg may package a run of this fork; hold=1: it also needs the hold check P14M2 (docs/GLOSSARY.md);
column 7 (TOKEN): a recorded adoption review of TOKEN is needed before an image (a fork change is reviewed first).
predict = the delay estimate in the [timing3] log line of a run without PNR_PREDICT (pnr.sh checks it); default=1: the PNR_FORK default.
nl = the netlist nextpnr reads (chip/flow_build.sh, env PNR_NL from pnr.sh): synth = synth.json of eg4_legalize
(every row before ec25787n1s0); synth0 = the yosys output synth0.json, legalized by the fork's own pack() (nextpnr
fork pack.cc legalize(), the C++ port of eg4_legalize) with the flow's legalize knobs as -o options; the binary must have
the [legalize] port (rows made by fork_build). eg4_legalize still runs on synth0 (synth.json = checker input; its legalize.log
lines must equal the fork's 'legalize:' lines). fork_get_bin finds the FIRST row of a binary (ec25787n1 for fkec25787n1).
tar column: a lineage TOKEN that pnr.sh greps in snap/<bin>.src, NOT a repo file (fork-version=<git describe of the fork> = a fork built by fork_build;
fd4_router2.patch / nextpnr_eg4_core.patch = the patch names written in the .src files of the build host's fork snapshots; neither patch
file is in the repo); do not rename a token without rewriting the .src files there.

### verify.sh

Whole chip on its pins: tb_chip.v on the emitted chip of three images (regmap_v3.IMAGE_KINDS),
damages, the ADC pin order of the emitted chip against the board (adc_pins_check.py), quick
synthesis with the block RAM and multiplier budget of the EG4X20. Variants: product = the default
emit; test = HDS_IMAGE=debug (debug rows 0x91-0x9F); unit = HDS_IMAGE=unit (product + timing test
bank, with the debug rows). Damages that must be caught: damages.tsv. Checks per undamaged run:
checks.tsv. Exit 0 only when the last line is `VERDICT chip PASS ...` (format:
fpga/verify/README.md; other results: FAIL, FAIL-budget, FAIL-synth). Run from the directory that
holds fpga/ and toolchain/:
  AMARANTH_PY=<python with amaranth> bash fpga/verify/chip/verify.sh
Netlist mode, only the pin and bus rows on the netlist after place and route (chip/pnr.sh writes
hds_s7pnr_s<S>.v). A product image also gets the signal path rows and, when they pass, one damage
run on the same netlist: a dead ADC pad (testbench plusarg +adc_bit_stuck) that must be caught:
  NETLIST_V=<netlist> [HDS_IMAGE=debug for a test image] HDS_BUILD_NL=<build word of the image> bash fpga/verify/chip/verify.sh
Its last line is `VERDICT chip-netlist PASS|FAIL-sim|FAIL-mboot|FAIL-dmg ok=<n> bad=<n>
dmg=<caught/run> mboot=<line of mboot_log_check.sh>`.

### tb_chip.v

Testbench of the whole chip: the emitted top hds307s_fpga on its pins, with models of the PLLs
and the other hard blocks (toolchain/sim). Run by fpga/verify/chip/verify.sh; damages.tsv lists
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

### mk_held_vh.py

Not seen by the held-register list: the output registers of memories and of hard blocks (RAM, multiplier). They have
no reset either; what they feed is a register with a reset or data under a valid bit.

### bus_io.awk

Bus timing of the MCU pads. The data sheet (GD32F303xB Rev 1.1, table 4-40) asks for the read data 32.2 ns before NOE
rises; NOE rises 117 ns after its fall, so data at 84.5 ns would still do. The limit of the check is 75 ns (DATA_MAX).
