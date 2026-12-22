# Glossary

Project terms and abbreviations used in `hds307s/`, alphabetical. Format: **term** - definition (where it is
specified). Paths are relative to `hds307s/`.

**.upp** - the scope's update package (stock format: header + app section + optional FPGA section); the bootloader
installs a file named `Scope.upp` from the user drive. Built by `toolchain/package/package.py` (app-only), codec
`toolchain/package/upp.py` (docs/17, mcu/README.md).

**0x53C2 image / interface v2** - the previous block-native register map (image ID 0x53C2); the unit runs it until
the first interface-v3 flash; frozen as the v2 reference (docs/history/46-register-map-v1-v2.md).

**8.5** - the roadmap stage of MCU-only functions (DMM, SCPI, generator) and the user UX pass (8.5-UX); its open-work
rows start with `8.5-` (docs/planning/PLAN.md).

**APPLY rows / apply event** - acquisition settings (docs/46 0x13, 0x16-0x1A, 0x20-0x23) that wait in a facade pending
copy and reach the blocks only at a record-start bus write (arm, run 0 -> 1, stop release) (docs/46 §0).

**arena** - one MCU RAM area lent to one owner at a time (mass storage block, status copy, FFT and measure scratch,
...) instead of a static buffer per user (docs/planning/PLAN.md S1-RAM).

**arm** - the record-start command (v3 0x10 cmd_arm); also the recorder -> trigger level that enables one trigger event
(docs/31 §2, docs/34).

**AWG** - arbitrary waveform generator: the scope's signal generator output (FPGA docs/42, docs/29-generator-design;
MCU `fpgamap/src/gen.rs`).

**band renderer / dirty band** - the MCU draws the overlay in horizontal bands (16, later 8 rows) instead of a full
frame buffer; a band whose content changed is dirty and only dirty bands are uploaded (`mcu/ui`, docs/46 overlay_ptr).

**BASELINE** - the table of unit check rows B1.. (function, check script, expected value) re-run at stage exits
(docs/planning/BASELINE.md).

**BL-PATCH** - the patched stock bootloader on the unit: power hold (PA1) first, no watchdog while a debugger is
attached (`toolchain/flash/blpatch/`, docs/17).

**block** - one functional unit of the FPGA design: one Amaranth module in `fpga/hds307s/`, one document in `docs/`,
one verification directory `fpga/verify/<blk>/` (docs/30-amaranth-fpga §2).

**BRAM9K / MULT18** - EG4 primitives: a 9 Kbit block RAM and an 18 x 18 multiplier; with the FIFOs the block RAMs
fill the 64 EMB (embedded memory block) sites.

**BW-2** - bandwidth test registers of the debug window (DAC clock phase, out38 toggler; docs/46 §4 0xA6-0xA8, docs/43).

**caps word** - register 0x05: one bit per optional block plus the test flag; tells the firmware what an image contains
(docs/46 §3, `fpga/hds307s/regmap_v3.py` `image_caps`).

**CHANGE row** - a docs/46 row that records an intended behaviour difference against the previous map or stock, with
its reason.

**cmp2lut** - a synthesis step that maps a compare against a constant to LUT logic instead of a carry chain; our
yosys flow switches it off (`-nocmp2lut`, `toolchain/README.md` "Synthesis").

**colour key** - overlay code 0: where the MCU overlay pixel is 0, the FPGA layers (traces, REF, XY, graticule) show
(docs/39).

**COMMIT group** - registers that together hold one value wider than 16 bits; written low word first, the high word
commits all words at once (docs/46 §0, `regmap_v3.COMMIT`).

**cosim** - co-simulation: the Verilator model of the whole FPGA design driven by register stimulus (`toolchain/cosim/`,
`fpga/verify/cosim/`, `fpga/verify/v3stim/`).

**CRPR** - clock reconvergence pessimism removal: the clock path shared by launch and capture is not counted as skew
in a timing check.

**damage** - a deliberate fault injected into the emitted Verilog or the source (by `sed`) that a block testbench must
detect; every block verification runs at least one and fails if a damage is not caught (`fpga/verify/damage.sh`,
`fpga/verify/facade/v3_damage.py`).

**debug window** - rows 0x90-0x9F, 0xD8-0xE9 (unit test bank) and 0x60-0x65 (screenshot read-back, BW-2); present only as the caps bits say
(docs/46 §2).

**deep memory** - one record over the whole 64K x 8 sample store (32K per channel dual, 64K single channel) instead of
two record slots (docs/34).

**DMM** - the scope's multimeter function; a separate DMM chip on a UART, switched by FPGA lines (docs/29-dmm,
`mcu/dmm`).

**DRC** - design rule check of a placed and routed image (`toolchain/nextpnr_eg4/eg4_drc.py`).

**DUAL / SINGLE / PEAK** - the three element formats of the sample stream: two channels; one channel at 250 MSa/s (two
samples per element); min/max per channel per decimation interval (docs/31 §1).

**DUT** - device under test: here one measured path of the time-to-digital converter in the unit-test image (docs/44).

**EG4 / EG4X20** - the Anlogic EG4X20BG256 FPGA on the board (docs/05, docs/09).

**element / idx** - one entry of the recorder's sample stream (2 or 4 bytes) and its 17-bit running number; positions
are element indices, not clock cycles (docs/31 §1).

**emit** - writing an Amaranth block or the top as Verilog (`fpga/hds307s/emit.py`); runs on the build host.

**EXMC** - the GD32 external memory controller; the MCU <-> FPGA register bus (8-bit address, 16-bit data) (docs/46 §0,
docs/41).

**EXMC mode A** - the GD32 EXMC access mode of our firmware for the FPGA bus: the address leads NOE, NOE is high between two
reads; the stock firmware uses mode 1, where NOE falls with the address (docs/41 §2).

**facade** - the FPGA block that decodes the register bus into block settings, commands and write streams and serves
register reads (docs/41, `fpga/hds307s/facade.py`).

**fast flash** - the first 256 KB of the GD32F303 flash (below 0x08040000), which runs without wait states; the hot code
must end there (`mcu/fw/memory.x`, `toolchain/flash/stack_frames.sh`).

**FIXUP** - the list of findings, review items and proof items of the FPGA blocks, worked after all blocks existed;
now rows of the open-work list.

**fork** - our nextpnr with EG4 (Anlogic) support and the matching yosys scripts (`toolchain/nextpnr_eg4/`).

**FWDGT** - the GD32 free watchdog timer; the app must kick it, a debugger can hold it (FWDGT_HOLD).

**G6** - the stock simulation compare: a design's post-synthesis netlist simulated against the stock design on named
scenarios, equal wherever stock is defined; at interface v3 it is the replay of firmware scenario lists
(`fpga/verify/cosim/`, `fpga/verify/v3stim/`).

**gate candidate** - the FPGA image meant for a gate; it needs full timing closure (docs/planning/PLAN.md DOD-IMAGE).

**GCLK** - a global clock net of the EG4; PLL0..PLL3 are its four PLLs (docs/09).

**gf** - the build host that runs every heavy job (emit, simulation, synthesis, place and route), and
its runner script `toolchain/gf.sh` (toolchain/README.md).

**held store** - the stopped (held) record in the FPGA sample store, read by the MCU in takes; read-only for the
MCU (docs/planning/PLAN.md S3-RAM).

**hold canary** - unit-test image paths with stepped data delay on sibling clock spines that measure the real hold
margin on silicon (docs/planning/RULES.md F-HOLD).

**HYPOTHESIS** - marker for a meaning or behaviour that is not proven (by the stock firmware, a stock simulation or a
unit measurement); it stays marked until a test proves or refutes it.

**image ID** - the value register 0xBE reads (interface v3: 0x53C3); the firmware enables scope features only on the ID
it was built for (docs/46 §1).

**interface v3** - the current MCU <-> FPGA register interface (image ID 0x53C3, map_rev 3), defined by
`fpga/hds307s/regmap_v3.py` and explained in docs/46. Two earlier map generations existed during development; they are
described in docs/history/46-register-map-v1-v2.md; no code uses them any more.

**map_rev** - register 0x04: the revision of the register table within interface v3 (docs/46 §1).

**MBOOT / multiboot** - the EG4 reconfiguration from another SPI1 address; triggered by writing 0xD007 to 0xBE (docs/18,
docs/43).

**MSC** - USB mass storage: the user drive `1:` on SPI0 that receives `Scope.upp` (`mcu/fat`).

**native record / settings record** - the settings port of a block: the list of its register fields (name, width,
sign, apply boundary) as the facade hands them over (`regmap_v3.NATIVE`, the block's `<Block>Settings` struct; docs/31 §6).

**OPEN-1** - this chip reads an unconnected primitive input as 1, so every used input is driven explicitly
(headers of `fpga/hds307s/clocks.py` and `pads.py`, docs/30-amaranth-fpga §7).

**overlay** - the MCU-drawn 320 x 240 x 4 bit picture (text, menus, grid, traces computed by the MCU) uploaded to the FPGA
and shown through the palette (docs/39, `mcu/ui`).

**OWN** - marks a behaviour or feature of this design that the stock design does not have (no stock counterpart).

**PA1 / power hold** - the MCU pin that keeps the scope powered; low = unit off (docs/17).

**pad domain** - the raw ADC code at the FPGA pad, before offset and gain; the front-end clamp thresholds are given in it
(docs/32 §2, docs/46 §4).

**PEAK** - see DUAL / SINGLE / PEAK.

**persist bit** - cfg1 bit 12 of an FPGA image: keeps the configuration-SPI pins as configuration pins in user mode; set in every image that reloads by multiboot (docs/18).

**pull probe** - a reduced-image test circuit that reads the pull state of free balls through the test bank
(docs/44 §3.1).

**quick synthesis** - synthesis of one emitted block with the flow's yosys script for cell counts and logic depth, the
last step of each block verification (`toolchain/nextpnr_eg4/probe.sh`).

**reader / take / release** - a block that reads records from the sample store claims a record slot with a take and
frees it with a release (`iface.READERS`: xy, host; docs/31 §3).

**record slot** - one of the store's record areas (2 normally, 1 in deep memory) with an owner state (docs/31 §3). Not
the same as slot A / slot B.

**reduced image** - the unit-test FPGA image built with `HDS_REDUCED=1`: the data path blocks are left out, the test
TDC rows 0x90, 0xD8-0xDF (caps unit_bank) and the pull probe are added (docs/44).

**REF** - a stored reference trace shown by the compositor (up to 4; docs/39).

**regress_td** - the fork regression: every TD oracle case rebuilt by the fork and compared with TD
(`toolchain/nextpnr_eg4/regress_td.sh`).

**rescue** - the minimal firmware mode / console that stays reachable over USB (CDC console "HDS307S newmcu rescue")
to recover a unit (`mcu/console`; the shared host helpers of the flash tools are in `toolchain/flash/rescue_unit_test.py`).

**rider** - a small open item that travels with a roadmap stage and must close before that stage's exit.

**ROLL / scan** - acquisition mode for slow time bases: the record fills continuously and is shown while it fills
(docs/34 'scan / roll').

**RTL-IF** - provenance class: taken from the interface of the recovered stock RTL (`../fpga/rtl/human/`); such rows are
HYPOTHESIS (docs/30-amaranth-fpga §4).

**S4 reserve** - the MCU RAM (up to 8 KB) kept free for the S4 features (docs/planning/RULES.md D-SPLIT).

**SCPI** - the text command language of the instrument over USB (docs/16, `mcu/scpi`, `mcu/ui/src/scpi_tree.rs`).

**SDC** - timing-constraint file of the FPGA flow (`clocks.sdc`, written beside the chip netlist from the clock table `fpga/hds307s/clock_table.py`).

**seed / seed spread** - the placement seed of one place-and-route run; spread = max - min of a metric over the seeds
of one A/B arm (docs/planning/RULES.md T-AB).

**shadow** - MCU code that computes what an FPGA block computes, compared result by result before the block is removed
(docs/30-take-plan).

**simplify items** - the interface simplifications of the architecture review, tagged K/A/D/G/X (e.g. K8, A5) in
`fpga/hds307s/regmap_v3.py`; window items I1 (h_fine register out) and I2a (XY reads the store with its own reader).

**slot A / slot B** - the two SPI1 image areas: A at offset 0 = the one bundle image, loaded by power-on (default); B at
0x100000 = an on-request A/B test target only (console `RELOAD B`, `bundle_flash.py --slot B`), never a fallback
(docs/18, `mcu/fpgamap/src/image.rs`, docs/planning/RULES.md H-BUNDLE).

**snapshot pair / torn pair** - two 16-bit registers that together hold one 32-bit value, latched by a strobe; a
torn pair = the two halves read from different moments (docs/46).

**span** - one (top, bottom) pair per trace column, the unit the compositor draws traces in (docs/39, docs/46 §4
0x68-0x6A).

**SPI0 / SPI1 flash** - the two external SPI flashes: SPI0 = the user drive `1:` (FAT: Scope.upp, screenshots,
settings), SPI1 = the FPGA configuration flash (the one image at offset 0; slot B an A/B target) (docs/05, docs/18).

**STA** - static timing analysis; here on the delays decoded from the final bitstream, at a nominal and a conservative
corner (`toolchain/nextpnr_eg4/timing/sta_dec.py`).

**status page** - internal flash 0x0807D000-0x0807D7FF: app record (CRC, reset request, update armed) + bootloader
parameter block (docs/17).

**stock** - the original OWON firmware V8.8.2 and its FPGA bitstream; the reverse-engineered reference outside
`hds307s/` (`../docs`, `../fpga`, `../firmware`).

**stock simulation** - black-box simulation of the decoded stock bitstream, used as evidence of stock behaviour (Src
column of the block docs).

**stock word address** - the register number of the stock design; the block docs still quote it as a behaviour
reference (docs/31 intro). The MCU's registers are the docs/46 rows (`regmap_v3.py`); the facade keeps one register per
settings row there.

**STOCK-COMPAT** - marks code that exists only to reproduce a stock behaviour (docs/31 §12).

**SWD** - Serial Wire Debug: the ARM debug port used with an ST-Link and openocd to flash and inspect the MCU
(`toolchain/flash/`).

**TD** - Anlogic Tang Dynasty, the vendor FPGA tool (version 5.0.3); used only as an oracle and for its chip database,
the design is built with the open flow (`toolchain/README.md`).

**TD oracle** - a small design built with TD whose bitstream or timing settles one toolchain question; fork changes copy
only what an oracle shows.

**TDC** - time-to-digital converter in the unit-test image that measures path delays on silicon (docs/44 §3.2).

**tb** - testbench.

**test flag / product image** - the build flag that adds the debug window to an FPGA image (test-flag image); the
product image is the same commit without it (caps bit; docs/46).

**unit** - the physical HDS307S scope; "on the unit" = measured on the device.

**unit test bank / test image** - read-only test registers: page 1 0x91-0x9F (test-flag and reduced images, caps page1)
and the TDC rows 0x90, 0xD8-0xDF (reduced image, caps unit_bank) (docs/44, docs/46 §3).

**USBTMC** - USB Test & Measurement Class, the USB transport for SCPI (`mcu/usbtmc`).

**v3stim** - replay of register-stimulus lists on the whole FPGA design in cosim, compared against expected results
(`fpga/verify/v3stim/`).

**VERDICT** - the last line of every verification script, `VERDICT <name> PASS|FAIL ...`; tools parse it
(toolchain/README.md).

**XY** - display mode that plots CH2 against CH1 (docs/38 §5).

**zip** - the resampler factor of a read-out window (docs/35).
