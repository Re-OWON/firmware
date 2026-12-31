# Place and route flow and its checks

The flow of both images, the scope and the restore chip: `pnr.sh` with the scripts it calls, and what each check proves, one
section per file. The testbench of the scope chip is in `fpga/scope/verify/chip/`. The file header is the short form of
its section. Names in capitals that a script reads or prints (PNR_*, HDS_*, NET_TERMS_CHECK, ...) are
code and are written as the script has them.

The build tools named below are the scripts in `toolchain/` that connect the yosys, nextpnr and prjeagle
forks. What a run needs that this tree does not contain (the chip data first of all):
`fpga/common/verify/README.md`, "Flow scripts that need files this tree does not contain".

### cross_bound.py

Bound of the clock crossings on a routed design (fpga/common/cdc.py: handover_words, pulse_to, cross_flag).
The pairs are the rows of `fpga/boards/<board>/crossings.py`; cross_specs.py writes them as specs, one each:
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
  LAUNCH=CAPTURE:reset   no path but those that end in the reset pins named after @.
  LAUNCH=CAPTURE:betweenT~D   both clocks are outputs of one PLL, the capture period a whole number of launch periods
                         T (ns), and the edges that belong together are D ns apart, in a direction that is not known (row
                         EDGE_BETWEEN; T and D from the PLL numbers, edge_window in fpga/common/clock_table.py). No
                         synchronizer: the data change at an edge of the launch clock between two edges of the capture
                         clock, T - D from each. They come straight from a register whose clock enable is made on the
                         launch clock: without one it changes at the common edges too = FAIL. That the enable is 1 at the
                         right edge is shown by the bench of the block (fpga/scope/verify/lvds_capture), not here.
  LAUNCH=CAPTURE:fallT~D the same clocks the other way (row FALLING_EDGE): from the slow clock to the falling edge of the
                         fast one, whose period is T; T / 2 - D on each side. An end point at the rising edge = FAIL.
                         For both, with side = T - D or T / 2 - D and the delay file (third argument): `delta` + the
                         difference between the latest and the earliest arrival of the capture clock + the setup time
                         <= side, and `min delta` - that difference - the hold time >= -side. A pair without a path, an
                         end point without a setup or hold time in the delay file and a line without `min delta` = FAIL.
                         Not in it: the jitter of the PLL, its duty cycle (the falling edge) and a difference between its
                         outputs beside the phase numbers.
  .../COUNT              behind a rule: exactly COUNT end points are listed, those at named reset pins not counted.
  ...@NAME,NAME          behind a rule or COUNT: paths may also end in the reset pin of these cells: the pad register of
                         a port, or `pll` = the PLL that makes the capture clock. Each named reset pin must be driven from
                         a register of the launch clock. This is read from the netlist, because the analysis lists no
                         path to the reset of a PLL. The delay to a reset pin has no bound. A pad must also have the
                         capture clock on one of its clock pins and its reset switch (INRSTMUX, OUTRSTMUX) at RST:
                         with the switch at 0 the reset net ends at the pad and does nothing.
Paths out of a LUT RAM: the analysis starts a path at the output of a register, a block RAM, a multiplier or a pad
register. The read output of a LUT RAM is logic from the read address for it, so a path from the WRITE clock is not
listed. On the LVDS board these are the 64 bits from the word store (`lane_word`) to `word_core` (`core`): the design has 85
end points in that pair, the analysis lists 21 (4 Gray bits, 16 found bits, 1 answer). The 64 have 16 ns: a word is
read two core clocks after it was written, or later (`fpga/scope/lvds_capture.py`). Their last part, from the store to
`word_core`, is also the last part of the path from the read address, which the setup result of the core clock holds
within one period of 8 ns. ram_paths.py times the whole path from the write clock.
Not judged here: the route between the flip-flops of one synchronizer. Both have the receiving clock, so it is a path
inside that clock and must arrive within one period of it: the clock constraints made from clock_table.py, which cover
every clock, and the setup result of the static timing analysis of the same routed design (sta.tsv there).
Input = the text that prjeagle.sta.analyze prints with --cross, and the netlist it ran on (NET names of the clocks:
clock_map.tsv of the pre-flash STA, sta_domains.json of the build run):
    python3 -m prjeagle.sta.analyze --db DB hds.v dec.sdf --clock ... --cross CORE=LCD --cross LCD=CORE > cross.txt
    python3 fpga/common/flow/cross_bound.py cross.txt hds.v dec.sdf CORE=LCD:154 LCD=CORE:sync
Prints one line per pair and every failing path; last line CROSS_BOUND PASS|FAIL. Exit 0 = PASS, 1 = FAIL, 2 = usage.

### cross_specs.py

The rows CROSSINGS of the board package as arguments: the clock and the `--cross` pairs for prjeagle.sta.analyze, the
specs for cross_bound.py. The clock names are those of sta_domains.json that occur in the netlist. A clock whose only
loads are pads has no name there; for a pair of rule `reset` whose capture clock has none the clock net is read at the named pads (CLOCK_PINS in
pad_only_clocks.py). A named port without a pad, a pad with no or two clocks, two pads on different clocks and a clock
that is not found end it with exit 1, and the seed fails. So does a pad of PAD_CLOCKS (same file of the board: `dac_clk`
and the 14 DAC data pads, on `core`) on another clock. The restore image has one pair on every board: the oscillator clock to `lcd`.

### pad_clock_hold.py

A clock whose only registers are in pads has no line in sta.txt, so the hold analysis of a finished run (`p14m2_hold.sh`) does
not have it in its clock list and would end with HOLD VOID. pll_post.py writes these clocks to pad_clocks.json (rule:
pad_only_clocks.py). For each one with output registers this script judges every input of the pads: a constant has nothing
to hold; the reset must come from a register of the clock that a `reset` pair of cross_specs.txt names for this pad. Released
near a clock edge, the output starts at this edge or the next one, and its first pulse may be short; with constant data the
pulses after it are the same. Any other input or load is a FAIL. A clock that pll_post.py did not find stays outside the list, and
the analysis fails on it. A clock of input registers only gets no line: its windows are in the pad report.

### ram_paths.py

The paths write clock -> read output -> capture register of every LUT RAM. The write slice (MODE RAMW) and the slices it
writes (MODE DPRAM) are found by the net `dpram_wclk` between them. The delay is the difference of the clock trees (a later
capture tree gives no credit), the arc from the write clock out of the timing library of the chip database (0.748 ns), the
slowest read arc of the bit, and the routes, logic and setup time of dec.sdf. HYPOTHESIS: the output `q` of the library
arc is the read output `f`, or lies in front of the read multiplexer; the read arc on top covers both.

| Write and capture clock | Limit |
|---|---|
| the same clock | one period, the core clock at its sign-off period (clock_table.py) |
| two clocks with a row in the crossings of the board that has `ram_ns` | that value; the row also asks that such a RAM exists |
| any other pair | none, and the pair fails |

A path ends at the carry in of a slice that starts a new carry chain above the end of another one. The wire between the two
is fixed in the chip, but the first LUT of the new chain does not pass a carry in on (its bits 12 to 15 are 0) and its sum is
not read, so prjeagle.sta.sdf writes no arc. Any other carry in without a delay fails.

A read bit without a capture register, a write side without a read side, a register on the falling edge, a missing delay and
a chip without a LUT RAM fail too. The restore image takes no rows from the board and may have no LUT RAM: the report is
then the one line RAM_PATHS PASS. The colour table goes from the core clock to the pixel clock and has one pixel clock
(`COLOUR_TABLE_NS`, 154 ns), so that a write can mix one pixel only. pnr.sh runs the script on every seed; a FAIL fails
the seed, the report is `ram_paths.txt` of the run. By hand:
    python3 fpga/common/flow/ram_paths.py DB sta_domains.json hds.v dec.sdf [restore]

### lane_windows.py

Rule of pll_post.py for a board whose converter sends serial lanes (LANE_SEARCH in its clock_params.py): the worst setup
and the worst hold over all lanes and both data edges, from the lines `IOREG EDGES` of the pad report, less the band of
the clock pieces that all lanes share, against the time of one lane bit. What is left must hold two neighbouring values
of the delay search of the ADC. Less, a lane without its line or with `IOREG EDGES VOID` (dec.sdf without the clock
route), or a lane that takes data at one edge only is a line LANES FAIL and the seed fails. The size of one value is not measured: it is one eighth of a lane bit if
the 8 values cover one bit. The difference of two clock outputs is printed as PLL INFO and not judged.

### gclk_from_nl.py

Global-clock driver list of our own decoded bitstream (prjeagle.netlist --out dir), for prjeagle.verilog --gclk (
called by flow_build.sh). A net is global when one of its decoded arcs sits in a gclk_ctmux tile (centre mux of the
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

Pad electrical gate (light; called by pnr.sh per seed):
the run's IOL electrical terms (<run>/decoded.json = the eg4_bitgen term list, read with
prjeagle.padtable io_settings) equal the pad table of the board (pad_table() in its pins.py) per ball.
Needs the clone of the prjeagle fork (toolchain/prjeagle_env.py finds it); without it neither the check nor its --selftest
runs. The pin table is fpga/boards/hds307s/pins.csv (package pins of the chip with the net names of the board).
Ball -> IOL site: pins.csv pad column P<side><n><letter> (prjeagle.padtable SIDE_XY: l x=0 y=n, r x=40 y=n,
t x=n y=71, b x=n y=0; letter A..D = IOL0..3); net -> ball: pins.csv net column (the pins.txt flow_build.sh writes).
Expected keys per ball: MODE + every PAD_KEYS value != UNSET, PULLUP included: eg4_bitgen keeps the cell's PULLMODE
term. A bit decode (<run>/tiles/decoded.json, prjeagle.unpack_fast) has no PULLUP term (it is in no
expression of the database of TD, the vendor tool) and is not this checker's input. The pull-up needs no
bit (fpga/boards/hds307s/pins.py; the pull of the silicon is not measured, see there). Compared keys: MODE + PAD_KEYS; register / mux keys (TSMUX, *DFFMODE,
*DDRMODE, ...) are not electrical and not compared. A decoded IOL with an electrical term outside the expected balls FAILS.
An LVDS net names the first leg of its pair; the site after it is expected to carry the second leg: MODE IN, IOTYPE
DIFF_SSTL18 and the termination on an input, TSMUX 0 and INV (driver on) on an output.
--damage NET:KEY=VAL alters one table value before the compare (damage case; must FAIL on a passing run).
--selftest: synthetic decode built from the table (encoding = prjeagle.padtable io_settings regex 'PROPERTY(IOL<n>.<key>,<val>)'
on 'iol_*' tiles) -> PASS; one table value altered -> FAIL; one extra electrical term -> FAIL; an LVDS
input and output pair -> PASS, a term of a second leg missing -> FAIL.
Last line PAD_TABLE_CHECK PASS|FAIL.
Usage: pad_table_check.py DECODED.json [--damage NET:KEY=VAL] | --selftest

### pins_elec.py

Pad electrical keys from our own pad table (light; called by flow_build.sh).
pins.txt ("net ball" lines) gets IOTYPE / DRIVE / SLEWRATE / PULLMODE / DIFFRESISTOR of fpga/boards/hds307s/pins.py pad_table() per net (keys
set, in PIN_FILE_KEYS order of fpga/boards/pad_classes.py): nextpnr copies them onto the IOB / EG_PHY_PAD cells (fork
uarch/eg4.cc) = the cell parameters eg4_bitgen writes, and the fork's PAD timing signature hits TD's learned
pad keys. SRMODE is not written into the pin file (the fork would copy it onto the PAD cells, and the timing signature
keeps register keys -> td_pad_nodata risk); the whole row incl. SRMODE goes to PADS.json for eg4_bitgen --pads.
PADS.json: {ball: {"net", "MODE", IOTYPE, DRIVE, SLEWRATE, PULLMODE, SRMODE}}, DIFFRESISTOR of an LVDS input ("-" or no key = no term).
Own sources only: the decoded configuration of the vendor tool's reference image (not published) is read by checkers
only (the pad drive check of the packaging step, pll_post.py, the comparison with a stored run), never here.
Usage: pins_elec.py PINS.txt PADS.json [--from-csv PINS.csv]   (rewrites PINS.txt, writes PADS.json; one count line;
--from-csv: PINS.txt is first written as the "net ball" lines of the rows of PINS.csv (the pin list) that have a net)

### tdc_cells.py

Pre-placement gate of the unit-test image (docs/developer/44-unittest.md; light; called by flow_build.sh when
HDS_IMAGE=unit): the TDC test structures survive synthesis as built. On the legalized synth.json of the unit image: A1 / A3 / A5 = 16 distinct LUT4
cells driving ut_tdc_lut0..7 / ut_tdc_fan0..3 / ut_tdc_dsplut0..3, 64 distinct DFF driving ut_tdc_fanI_loadJ, 6 distinct DFF driving
ut_tdc_cap_{half,lut,carry,fan,bram,dsp,ref} with 6 distinct D nets (half and ref both take the launch net by design: A0 differs
only in its falling-edge clock), ut_tdc_carry top bit from a carry chain of >= 24 legalized carry slices (2 bits each,
walked over fci; e.g. 25 EG_PHY_MSLICE) or >= 48 AL_MAP_ADDER cells (unlegalized, walked over c), 1 block RAM named
ut_tdc_mem, 1 EG_PHY_MULT18 named ut_tdc_dsp (A5), 64 distinct DFF driving ut_ocv_cap_<k> with D = the ref D net (A6:
no merge, no LUT in front of D). Prints the counts; exit 1 = a missing or merged cell -> no pnr.
Usage: tdc_cells.py synth.json

### net_terms_check.py

Cell parameters and ties between synthesis and bitstream (light; called by pnr.sh per seed).
Reads the decode of the bits of fpga.bin (the decoded.json that the decode step of
flow_build.sh writes into tiles/ of the run directory), never the term list the bitgen wrote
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
        (PLL_FIELD), or
      - an entry in NO_TERM (parameter without a bit, with its reason; a decoded term of another value still FAILs), or in
        VALUE_ALIAS (decoded spelling differs), or
      - a term of SHARED_BIT: two parameters set the same bit and the decode names one of them; neither term = FAIL.
      - PAD_TWO_NAMES: a pad of LVCMOS33, 4 mA, SLOW has the bits that the decode prints as LVCMOS25, 4 mA; any other term = FAIL.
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
emit chip.v, per seed flow_seed.sh + flow_build.sh (yosys, the legalizer eg4_legalize,
nextpnr EG4 fork with free placement and the clock constraints clocks.sdc of the emit; chip.v
keeps the pad nets of the pin list pins.csv, bitgen, decode), then per seed the gates below, the
per-clock Fmax lines of nextpnr, pll_post.py (decoded PLL checks + STA) and the decoded STA with
RTL endpoint names (sta_names.py). One emit, the seeds in parallel (run names s7pnr_s<SEED> under
fpga/build/pnr/runs/; netlists fpga/build/pnr/hdssim/hds_<NAME>.v).
  bash fpga/common/flow/pnr.sh [SEED...]   (in a fresh copy of the tree, by the job script of the build tools; default seeds 1-6)
Per seed: fpga/build/pnr/runs/s7pnr_s<SEED>/pnr_verdict.txt = PASS or FAILED; exit code 0 = every
seed passed. Own sources only: pad table pad_table() of the board's pins.py
(pins_elec.py -> pins.txt + pads.json -> prjeagle.bitgen --pads), own bitstream header script
hds307s_header, per-seed gate pad_table_check.py. On a board with an ADC link also image_pads.sh
(fpga/scope/verify/chip_lvds), which needs the frames of the original image, or without them the record of the image in
toolchain/flash/fpga-images.pads. Knobs (env): PNR_NO_STOCK_REF=1 (no reference STA table: no failing endpoint is allowed),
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
line (image=..., build=...). HDS_BOARD=<package of fpga/boards/> (default hds307s; an unknown name is refused)
chooses the pins, the pad table, the pin list and the clocks; it reaches the log line `PNR image:`, not the stamp.
The restore image has no PLL0, no core clock and no register behind its bus reads. Its run takes the
clock list `RESTORE` and prints one line "check not asked of the restore image" for each
check that needs those parts: the crossings of the core and `ps` clocks (asked instead: oscillator clock
to `lcd` ends in a synchronizer, and has a path), and the strobe and data registers of `bus_io.awk`
(asked instead: all 16 output enables, and the pad to pad read path within the same limit). The rule of
`pll_post.py` about clocked pad registers may find none, and the start value check (const_reg_check) has
an empty list of constant bits. Every
other check is the same, `nwe_hold.py` included.

### forks.tsv

nextpnr forks of pnr.sh PNR_FORK: the table that fork.sh reads (pnr.sh, the packaging script s7pkg
and the scripts regress_td and eg4_nlflow of the build tools; docs/GLOSSARY.md) and the comparison with a stored run. TAB separated; the first non-# line
is the header. Binary = snap/<bin> of the nextpnr fork tree, not published (lineage <bin>.src must name <tar>), chip database =
snap/<dbn>. The published tree has the row of the default fork only.
Each fork = its predecessor + the change in the note column; only forks still in use are listed (the default, forks a
package stamp under fpga/build/pkg names, forks an open or WATCH row or a script names); the removed rows are in
the authors' archive, recorded runs on them are judged from their logs, not re-run.
pkg=1: the packaging script s7pkg may package a run of this fork; hold=1: it also needs the hold check P14M2 (docs/GLOSSARY.md);
column 7 (TOKEN): a recorded adoption review of TOKEN is needed before an image (a fork change is reviewed first).
predict = the delay estimate in the [timing3] log line of a run without PNR_PREDICT (pnr.sh checks it); default=1: the PNR_FORK default.
nl = the netlist nextpnr reads (flow_build.sh, env PNR_NL from pnr.sh): synth = synth.json of eg4_legalize
(every row before ec25787n1s0); synth0 = the yosys output synth0.json, legalized by the fork's own pack() (nextpnr
fork pack.cc legalize(), the C++ port of eg4_legalize) with the flow's legalize knobs as -o options; the binary must have
the [legalize] port (rows made by fork_build). eg4_legalize still runs on synth0 (synth.json = checker input; its legalize.log
lines must equal the fork's 'legalize:' lines). fork_get_bin finds the FIRST row of a binary (ec25787n1 for fkec25787n1).
tar column: a lineage TOKEN that pnr.sh greps in snap/<bin>.src, NOT a repo file (fork-version=<git describe of the fork> = a fork built by fork_build;
fd4_router2.patch / nextpnr_eg4_core.patch = the patch names written in the .src files of the build host's fork snapshots; neither patch
file is in the repo); do not rename a token without rewriting the .src files there.

### bus_io.awk

Bus timing of the MCU pads. The data sheet (GD32F303xB Rev 1.1, table 4-40) asks for the read data 32.2 ns before NOE
rises; NOE rises 117 ns after its fall, so data at 84.5 ns would still do. The limit of the check is 75 ns (DATA_MAX).
Write data: the core takes it 32 ns or more after NWE fell. The MCU puts it out at about that fall and its documents name
no largest delay. The limit for the way from the pad to the register is 16 ns, half of the 32, the rest is for the MCU.
Reload trigger (two registers clocked by NWE): the pins stand 41.7 ns before NWE rises, the limit of path and setup time is
20 ns. The delay of NWE to these registers would help and is not counted. HYPOTHESIS: the MCU needs no more than the
other half in both cases; the delay from NWE to the data at the pins of the scope, measured, would prove it.
