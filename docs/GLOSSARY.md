# Glossary

Project terms and abbreviations used in this tree, alphabetical. Format: **term** - definition (where it is
specified). Paths are relative to the root of the tree (the directory that holds `fpga/`, `mcu/` and `docs/`).

**.upp** - a release file for the PC. `reowon-<board>-update-<version>-<build id>.upp`, one for each board = own format (loader, bootloader, app, FPGA image and restore image), read by the PC tool of the
RAM loader, which writes its parts; nothing on the scope reads it. `Scope.upp` = the original update file, installed by the
original bootloader only; one of ours holds the RAM loader. A release has it for each model of the boards of `SCOPE_UPP_BOARDS` in
`toolchain/package/upp.py`, as `reowon-<board>-starter_<model>-<version>-<build id>.upp`.

**1:4 register** - the input register of an FPGA pad that takes 4 bits in a row from one line and hands them on
together (docs/reverse-engineering/devices/boards.md).

**0x53C2 image / interface v2** - the previous block-native register map (image ID 0x53C2); the unit runs it until
the first interface-v3 flash; frozen as the v2 reference.

**8.5** - the roadmap stage of the MCU-only functions (DMM, SCPI, generator) and the user interface pass.

**APPLY rows / apply event** - acquisition settings (docs/46 0x13, 0x16-0x1A, 0x20-0x23) that wait in a facade pending
copy and reach the blocks only at a record-start bus write (arm, run 0 -> 1, stop release) (docs/46 §0).

**arena** - one MCU RAM area lent to one owner at a time (mass storage block, status copy, FFT and measure scratch,
...) instead of a static buffer per user.

**arm** - the record-start command (v3 0x10 cmd_arm); also the recorder -> trigger level that enables one trigger event
(docs/31 §2, docs/47 section 4).

**AWG** - arbitrary waveform generator: the scope's signal generator output (FPGA docs/42, docs/developer/29-generator-design;
MCU `fpgamap/src/gen.rs`).

**band renderer / dirty band** - the MCU draws the overlay in horizontal bands (16, later 8 rows) instead of a full
frame buffer; a band whose content changed is dirty and only dirty bands are uploaded (`mcu/ui`, docs/46 overlay_ptr).

**BASELINE** - the table of unit check rows B1.. (function, check script, expected value) re-run at stage exits.

**BL-PATCH** - the patched original bootloader the unit had before the own bootloader (`mcu/boot`): power hold (PA1) first,
no watchdog while a debugger is attached. Its reset stub is reused by the own bootloader (docs/17).
Its build tool is deleted (cfc700181b); dumps from before 12-23 hold it, and `boot_own_install.py --restore` takes them.

**block** - one functional unit of the FPGA design: one Amaranth module in `fpga/scope/`, one document in `docs/`,
one verification directory `fpga/*/verify/<blk>/` (docs/developer/30-amaranth-fpga §2).

**BRAM9K / MULT18** - EG4 primitives: a 9 Kbit block RAM and an 18 x 18 multiplier; with the FIFOs the block RAMs
fill the 64 EMB (embedded memory block) sites.

**BW-2** - bandwidth test registers of the debug window (DAC clock phase, out38 toggler; docs/46 §4 0xA6-0xA8, docs/43).

**CHANGE row** - a docs/46 row that records an intended behaviour difference against the previous map or stock, with
its reason.

**cmp2lut** - a synthesis step that maps a compare against a constant to LUT logic instead of a carry chain; our
yosys flow switches it off (`-nocmp2lut`).

**colour key** - overlay code 0: where the MCU overlay pixel is 0, the FPGA layers (traces, REF, XY, graticule) show
(docs/39).

**COMMIT group** - registers that together hold one value wider than 16 bits; written low word first, the high word
commits all words at once (docs/46 §0, `regmap_v3.COMMIT`).

**cosim** - co-simulation: the Verilator model of the whole FPGA design driven by register stimulus (`fpga/scope/verify/cosim/`, `fpga/scope/verify/v3stim/`). The default model is the activity-gated one built with clang++ (about 15 times as fast as the plain model, `toolchain/verilator/results/round3.md`); `COSIM_PLAIN=1` builds the plain model (`fpga/scope/verify/cosim/libkey.sh`).

**CRPR** - clock reconvergence pessimism removal: the clock path shared by launch and capture is not counted as skew
in a timing check.

**damage** - a deliberate fault injected into the emitted Verilog or the source (by `sed`) that a block testbench must
detect; every block verification runs at least one and fails if a damage is not caught (`fpga/common/verify/damage.sh`,
`fpga/scope/verify/facade/damages.tsv`).

**debug window** - rows 0x90-0x9F and 0xD8-0xE9 (unit test bank); present only in the images of the kinds the rows name
(docs/46 §2).

**deep memory** - one record over the whole 64K x 8 sample store (32K per channel dual, 64K single channel) instead of
two rings in turn (docs/47 section 2).

**DMM** - the scope's multimeter function; a separate DMM chip on a UART, switched by FPGA lines
(`mcu/dmm`).

**DRC** - design rule check of a placed and routed image.

**DUAL / SINGLE / PEAK** - the three element formats of the sample stream: two channels; one channel at 250 MSa/s (two
samples per element); min/max per channel per decimation interval (docs/31 §1).

**DUT** - device under test: here one measured path of the time-to-digital converter in the unit-test image (docs/44).

**EG4 / EG4X20** - the Anlogic EG4X20BG256 FPGA on the board (docs/09).

**element / idx** - one entry of the recorder's sample stream (2 or 4 bytes) and its 17-bit running number; positions
are element indices, not clock cycles (docs/31 §1).

**emit** - writing an Amaranth block or the top as Verilog (`fpga/scope/emit.py`); runs on any machine with the Amaranth fork (`fpga/README.md`).

**EXMC** - the GD32 external memory controller; the MCU <-> FPGA register bus (8-bit address, 16-bit data) (docs/46 §0,
docs/41).

**EXMC mode A** - the GD32 EXMC access mode of our firmware for the FPGA bus: the address leads NOE, NOE is high between two
reads (docs/41 §2).

**ext/** - `toolchain/ext/`, the directory of the authors' toolchain that git does not track: chip data made from the
vendor tool, snapshots of the nextpnr fork (`nextpnr-eg4/snap/`: binary and chip database), results of TD oracles
(`simtest/`), the stock FPGA image (`stock307/`) and Verilator builds (`cosim/`). Paths below it appear in scripts and
documents of the flow; none of it is in this tree.

**facade** - the FPGA block that decodes the register bus into block settings, commands and write streams and serves
register reads (docs/41, `fpga/scope/facade.py`).

**fast flash** - the first 256 KB of the GD32F303 flash (below 0x08040000), which runs without wait states; the hot code
must end there (an ASSERT of `mcu/fw/memory.x`).

**FD34x (fd34f, fd34h, fd34m, fd34n, fd34o)** - names of nextpnr forks in `fpga/common/flow/forks.tsv`: each is its
predecessor plus the change in the note column. `chip/fork.sh` and the flow scripts select a fork by these names and by the
upper-case token in column 7, so they stay as written. The published table has the row of the default fork only.

**FIXUP** - the list of findings, review items and proof items of the FPGA blocks, worked after all blocks existed;
now rows of the open-work list.

**fork** - our nextpnr with EG4 (Anlogic) support and the matching yosys scripts.

**FWDGT** - the GD32 free watchdog timer; the app must kick it, a debugger can hold it (FWDGT_HOLD).

**G6** - the stock simulation compare: a design's post-synthesis netlist simulated against the stock design on named
scenarios, equal wherever stock is defined; at interface v3 it is the replay of firmware scenario lists
(`fpga/scope/verify/cosim/`, `fpga/scope/verify/v3stim/`).

**gate candidate** - the FPGA image meant for a gate; it needs full timing closure.

**GCLK** - a global clock net of the EG4; PLL0..PLL3 are its four PLLs (docs/09).

**gf** - the authors' build machine for the heavy jobs (simulation with all damages, synthesis, place and route), and
its runner script of the toolchain (not published).

**GF_PREFLIGHT / GF_IVL** - environment variables read by `fpga/common/verify/lib.sh` and the verify scripts. GF_PREFLIGHT set:
the compile-only preflight of the build tools (vvp and yosys are stubs, only emits and compiles count). GF_IVL: the directory
of the iverilog installation in use, echoed in the INFO line. The names come from the script of the build tools that sets them.

**held store** - the stopped (held) record in the FPGA sample store, read by the MCU in takes; read-only for the
MCU.

**hold canary** - unit-test image paths with stepped data delay on sibling clock spines that measure the real hold
margin on silicon.

**HYPOTHESIS** - marker for a meaning or behaviour that is not proven (by the original firmware, a simulation of the original
FPGA design or a unit measurement); it stays marked until a test proves or refutes it.

**identity record** - internal flash from 0x0807D800: version, serial number, tag, model and calibration of one scope
(docs/reverse-engineering/flash.md).

**image ID** - the value register 0xBE reads (interface v3: 0x53C4); the firmware enables scope features only on the ID
it was built for (docs/46 §1).

**image kind** - register 0x05: product, debug or unit image (one value each, `fpga/scope/regmap_v3.py` `IMAGE_KINDS`);
it tells which unit test rows an image has and nothing else (docs/46 §3).

**interface v3** - the current MCU <-> FPGA register interface (image ID 0x53C4), defined by
`fpga/scope/regmap_v3.py` and explained in docs/46. Two earlier map generations existed during development; they are
history and not part of this tree; no code uses them any more.

**map_rev** - register 0x04: the revision of the register table within interface v3 (docs/46 §1).

**lane** - one LVDS pair that carries one bit of each converter sample (docs/reverse-engineering/devices/boards.md).

**legalize** - the step between synthesis and place and route that rewrites cells of the netlist into forms the EG4 has;
its script (the legalizer) belongs to the build tools.

**MBOOT / multiboot** - the EG4 reconfiguration from another SPI1 address; triggered by writing 0xD007 to 0xBE (docs/18,
docs/43).

**MSC** - USB mass storage: the user drive `1:` on SPI0 while the app runs, for the user's files (`mcu/fat`).

**native record / settings record** - the settings port of a block: the list of its register fields (name, width,
sign, apply boundary) as the facade hands them over (`regmap_v3.NATIVE`, the block's `<Block>Settings` struct; docs/31 §6).

**OPEN-1** - this chip reads an unconnected primitive input as 1, so every used input is driven explicitly
(headers of `fpga/common/clocks.py` and `pads.py`, docs/developer/30-amaranth-fpga §4).

**overlay** - the MCU-drawn 320 x 240 x 4 bit picture (text, menus, grid, traces computed by the MCU) uploaded to the FPGA
and shown through the palette (docs/39, `mcu/ui`).

**OWN** - marks a behaviour or feature of this design that the stock design does not have (no stock counterpart).

**P14M2** - the hold check of the packaging script `s7pkg`: no failing hold arc on any clock of the routed run
(conservative timing); the `hold=1` column of `fpga/common/flow/forks.tsv` marks forks whose runs need it.

**PA1 / power hold** - the MCU pin that keeps the scope powered; low = unit off (docs/17).

**pad domain** - the raw ADC code at the FPGA pad, before offset and gain; the front-end clamp thresholds are given in it
(docs/32 §2, docs/46 §4).

**PEAK** - see DUAL / SINGLE / PEAK.

**persist bit** - cfg1 bit 12 of an FPGA image: keeps the configuration-SPI pins as configuration pins in user mode; set in every image that reloads by multiboot (docs/18).

**quick synthesis** - synthesis of one emitted block with the flow's yosys script for cell counts and logic depth, the
last step of each block verification.

**reader / take / release** - a block that reads records from the sample store claims a record slot with a take and
frees it with a release (`iface.READERS`: xy, host; docs/31 §3).

**record slot** - one of the store's record areas (2 normally, 1 in deep memory) with an owner state (docs/31 §3). Not
the same as slot A / slot B.

**reduced image** - the unit-test FPGA image built with `HDS_IMAGE=unit`: the data path blocks are left out, the test
TDC rows 0x90 and 0xD8-0xDF are added (docs/44).

**REF** - a stored reference trace shown by the compositor (up to 4; docs/39).

**regress_td** - the fork regression: every TD oracle case rebuilt by the fork and compared with TD
(the TD regression script).

**rescue** - the minimal firmware mode / console that stays reachable over USB (CDC console of the app, "HDS307S")
to recover a unit (`mcu/console`).

**rider** - a small open item that travels with a roadmap stage and must close before that stage's exit.

**ROLL / scan** - acquisition mode for slow time bases: the record fills continuously and is shown while it fills
(docs/47 section 4).

**s7pkg** - the packaging script of the build tools (`toolchain/package/s7pkg.sh`, not in this tree): routed run to the one
FPGA image, after the gates stamp, DRC, PLL placement, hold check (P14M2) and pad drive.

**s7pnr_s<SEED>** - the name of the run directory `fpga/build/pnr/runs/s7pnr_s<SEED>/` that `fpga/common/flow/pnr.sh` makes for
placement seed SEED, and of its netlist `hds_s7pnr_s<SEED>.v`; the checks and testbenches find the run by this name.

**s7top** - part of the file names of the co-simulation model (`libcosim_s7top_<sha>.so`, `vl_s7top_<sha>`): the Verilated
top, built by `fpga/scope/verify/cosim/build.sh` from the emitted chip top.

**S4 reserve** - the MCU RAM (up to 8 KB) kept free for the S4 features.

**SCPI** - the text command language of the instrument over USB (`mcu/scpi`, `mcu/app/src/scpi_tree/`).

**SDC** - timing-constraint file of the FPGA flow (`clocks.sdc`, written beside the chip netlist from the clock table `fpga/common/clock_table.py`).

**seed / seed spread** - the placement seed of one place-and-route run; spread = max - min of a metric over the seeds
of one A/B arm.

**shadow** - MCU code that computes what an FPGA block computes, compared result by result before the block is removed
(docs/developer/34-take-plan).

**simplify items** - the interface simplifications of the architecture review, tagged K/A/D/G/X (e.g. K8, A5) in
`fpga/scope/regmap_v3.py`; window items I1 (h_fine register out) and I2a (XY reads the store with its own reader).

**slot A / slot B** - the two SPI1 image areas: A at offset 0 = the one bundle image, loaded by power-on (default); B at
0x100000 = the restore image (RESTORE MODE), loaded through the jump record when slot A is broken, or by console `RELOAD B`
(docs/18, `mcu/fpgamap/src/image.rs`).

**snapshot pair / torn pair** - two 16-bit registers that together hold one 32-bit value, latched by a strobe; a
torn pair = the two halves read from different moments (docs/46).

**span** - one (top, bottom) pair per trace column, the unit the compositor draws traces in (docs/39, docs/46 §4
0x68-0x6A).

**SPI0 / SPI1 flash** - the two external SPI flashes: SPI0 = the user drive `1:` (FAT: screenshots, recordings,
settings), SPI1 = the FPGA configuration flash (the product image at offset 0, the restore image in slot B) (docs/18).

**STA** - static timing analysis; here on the delays decoded from the final bitstream, at a nominal and a conservative
corner.

**status page** - internal flash 0x0807D000-0x0807D7FF: update flag and the log of its changes, below four words in
the layout of the original firmware. The own bootloader's app
record is not here but in the last 16 B of the app region (docs/17).

**stock** - the original OWON firmware and its FPGA bitstream, which are not part of this tree. The facts taken from them
are listed in [PROVENANCE.md](reverse-engineering/PROVENANCE.md).

**stock simulation** - black-box simulation of the decoded stock bitstream, used as evidence of stock behaviour (Src
column of the block docs).

**stock word address** - the register number of the stock design. The block docs do not quote it: they name a row by
its name (docs/31 intro). The MCU's registers are the docs/46 rows (`regmap_v3.py`); the facade keeps one register per
settings row there.

**STOCK-COMPAT** - marks code that exists only to reproduce a stock behaviour (docs/31 §12).

**SWD** - Serial Wire Debug: the ARM debug port used with an ST-Link and openocd to flash and inspect the MCU
(`toolchain/flash/`).

**TD** - Anlogic Tang Dynasty, the vendor FPGA tool (version 5.0.3); used only as an oracle and for its chip database,
the design is built with the open flow.

**TD oracle** - a small design built with TD whose bitstream or timing settles one toolchain question; fork changes copy
only what an oracle shows.

**TDC** - time-to-digital converter in the unit-test image that measures path delays on silicon (docs/44 §3.2).

**tb** - testbench.

**tag** - the model text of a scope and of its update file, `HDS272SE_1` on the HDS307S; the original bootloader
compares the two (docs/reverse-engineering/devices/index.md).

**test flag / product image** - the build flag that adds page 1 of the unit test bank to an FPGA image (debug image); the
product image is the same commit without it (image kind; docs/46).

**unit** - the physical HDS307S scope; "on the unit" = measured on the device.

**unit test bank / test image** - read-only test registers: page 1 0x91-0x9F (debug and unit images)
and the TDC rows 0x90, 0xD8-0xDF (unit image) (docs/44, docs/46 §3).

**USBTMC** - USB Test & Measurement Class, the USB transport for SCPI (`mcu/usbtmc`).

**v3stim** - replay of register-stimulus lists on the whole FPGA design in cosim, compared against expected results
(`fpga/scope/verify/v3stim/`).

**VERDICT** - the last line of every verification script, `VERDICT <name> PASS|FAIL ...`; tools parse it

**XY** - display mode that plots CH2 against CH1 (docs/38).

**zip** - the reduction factor of a read-out window (docs/47 section 7).
