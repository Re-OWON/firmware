# fpga/common/verify - verification of the FPGA design

The benches check the Amaranth design (overview: `fpga/README.md`). Each package has its own in `fpga/<package>/verify/`; here are
the scripts they share. A bench folder named without a path (`v3stim/`, `chip/`) lies in `fpga/scope/verify/`. All commands run from the
directory that holds `fpga/` and `toolchain/`; paths below are relative to it. The benches run anywhere with Python +
Amaranth (named by `AMARANTH_PY`, default `python3`), iverilog (yosys only for the quick synthesis). The long runs (column "run" of the directory table) need a machine
you can leave busy and, for synthesis and the chip flow, tools that are not in this tree. Specs: `docs/README.md`; terms (damage, VERDICT, facade,
HYPOTHESIS, STOCK-COMPAT, OWN, ...): `docs/GLOSSARY.md`.

## What "verified" means for a block

`fpga/*/verify/<blk>/verify.sh` does:

1. **Emit** the block (`python -m scope.emit <blk>`) to `fpga/build/verify_<blk>/`.
2. **Testbench**: `tb_<blk>.v` (iverilog) on the emitted Verilog with the EG4 simulation primitives
   (`toolchain/sim/eg4_prims.v`). The tb prints one `BAD ...` line per failed check and ends with
   `RESULT ok=<n> bad=<n>` (the facade tb is `tb_v3.py` under amaranth.sim). The tb drives the block's settings record through
   `fields.vh`, generated per run by `native/mk_fields_vh.py` (field offsets are never hard-coded).
   A run that hits its time limit prints `TIMEOUT` and no `RESULT` line: it is void, never a result. The number of
   checks must equal the one in the block's `checks.tsv`, so a skipped row fails the run.
3. **Damages**: deliberate faults, listed in the block's `damages.tsv`, each with the testbench row that must fail. A
   damage counts as caught only by that row, and only when the undamaged run of the same variant passes. One damage not
   caught fails the block.
4. **Quick synth**: the quick-synthesis script of the build tools = yosys with the chip flow's synthesis pass, for cell counts and logic
   depth. A failed quick synth makes the run void (`FAIL-synth`), never a PASS. A tree without that script
   (this one carries no synthesis tools) skips the step: the line ends with `synth=not-run`, the counts are 0 and the
   result rests on the testbench and the damages. That PASS is a bench result only, not a complete verification: a run
   without synthesis does not count as a full pass.

Exit status 0 only for PASS, here and in `all.sh` and `v3stim/run.sh`. Under `GF_PREFLIGHT=1` (see "Environment of verify.sh")
0 says only that the sources compile: nothing is judged. Last line of every block verify.sh:

    VERDICT <blk> PASS|FAIL|FAIL-synth sim=<ok>/<bad> [extra runs] dmg=<caught>/<total> LUT=<n> FF=<n> BRAM=<n> B32K=<n> MULT=<n> depth=<levels>[ synth=FAILED| synth=not-run]

| field | meaning |
|---|---|
| `PASS` | `ok > 0`, `bad = 0`, number of checks as in `checks.tsv`, every damage caught, quick synth ran (or `synth=not-run`: no synthesis tools in the tree) |
| `sim=ok/bad` | checks passed / failed in the good run |
| extra runs | chip `test=` and `ut=` (debug and unit image) and the cell counts of the test image `test:LUT=..,BRAM=..,B32K=..,MULT=..`; facade has `v3=ok/bad f1=ok/bad v3dmg=<id><+ caught, - not caught, ? anchor missing>...` in place of `sim=` / `dmg=` (`f1` = a FIFO element that becomes valid inside a read) |
| `dmg=caught/total` | damages caught / damages run |
| `LUT FF BRAM B32K MULT` | quick-synth cell counts (BRAM = 9K block RAMs, B32K = 32K block RAMs, MULT = MULT18) |
| `depth` | longest LUT chain(s) between registers, per module |

## Run one block or all

    AMARANTH_PY=<python with Amaranth> bash fpga/scope/verify/stats/verify.sh      # one block
    AMARANTH_PY=<python with Amaranth> bash fpga/common/verify/all.sh [BLOCK...]    # all, or the named ones; last line ALL PASS <n>/<n>, plus synth=not-run without the synthesis tools

`TB_TIMEOUT=<seconds>` limits each simulation (default 3600). `DMG_JOBS=<n>` runs n damages at the same time (default 1). Logs and generated files: `fpga/build/verify_<blk>/`
(`good_<variant>.log`, `dmg<n>.log`, `synth.txt`). For a long run, work on a copy of the tree
on a machine that can stay busy: start one block per run, read the VERDICT line at the end of the log, and keep
`fpga/build/verify_<blk>` (`good_main.log`, `dmg<n>.log`, `synth.txt`) of each run apart. The authors' job script of the
build tools (not in this tree) does this with a fresh job name per run and a compile preflight that refuses a run whose emit
or iverilog compile fails. Before a run, check that the damages still find their text: `python3 -I fpga/common/verify/dmg_check.py <blk>`.

## Directory

Column "run": `local` = a short run on any PC with the tools named at the top; `long run` = the simulations with all damages take long; the other
entries name the tool that is missing here.

| dir / file | verifies | entry | run |
|---|---|---|---|
| **`fpga/scope/verify/`** | | | |
| `frontend/` | sample front end (gain, offset, saturation, decimation reload) | `verify.sh` | long run |
| `trigger/` | trigger (all types against `ref_model.py`, levels, hysteresis, auto timeout, 0x3C) on a small-counter build (`emit_tb.py`) | `verify.sh` | long run |
| `port_rules/` | the port rules of the record writer (`port_rules.v`, used by `record_writer/`, `record_capture/`, `slot_manager/`) and their proof: no error on the model's port values, one broken line per rule is found | `verify.sh` | long run |
| `prefetch/` | window position to FIFO words of the host read-out (fetch, zip, FIFO), against the record model (`model/readers.py`) | `verify.sh` | long run |
| `readout/` | host read-out: take port, window placement, `ready`, every FIFO word, against the record model (`model/readers.py`) | `verify.sh` | long run |
| `stats/` | streaming stats (frequency counters and signal extremes of both channels) | `verify.sh` | long run |
| `slot_manager/` | slot manager and segment table of the recorder contract (docs/47) against the port vectors of `model/` | `verify.sh` | long run |
| `lvds_capture/` | capture part of the LVDS boards: lanes to `AdcIn` at eight phases and 100 ppm apart, lane clock stopped, lane check, snapshot; one case with the words from 16 models of the lane pads | `verify.sh` | long run |
| `xy/` | XY plane writer: take port, settings copy, every plane bit, against the record model (`model/readers.py`) | `verify.sh` | long run |
| `record_writer/` | record writer: every output in every clock against the record model (stimulus and bench: `model/replay.py`, `model/tb_replay.v`) | `verify.sh` | long run |
| `record_capture/` | slot manager, record writer and segment table connected: the same bench at the outer ports, with the port rules (`port_rules/port_rules.v`) between manager and writer | `verify.sh` | long run |
| `compose/` | compositor (LCD pixels, overlay, REF, screenshot) | `verify.sh` | long run |
| `gen/` | signal generator (table upload, gain, band PWMs) | `verify.sh` | long run |
| `fectl/` | front-end control + board outputs (relays, gain, PWMs, tone) | `verify.sh` | long run |
| `setup_bus/` | set-up buses of the LVDS board; its recorded edges (`s24_edges.txt`) are read by the ADC model (`mcu/lvds-adc/tests/setup_bus.rs`) | `verify.sh` | long run |
| `trig_align/` | front end + trigger together: distance of `trig.idx` to the newest rec element at every event | `verify.sh` | long run |
| `model/` | the record model (`record_model.py`, docs/47) and its self-test, which also holds the replay and reader benches that `record_writer/`, `record_capture/`, `slot_manager/`, `prefetch/`, `readout/` and `xy/` use; pure Python, no Verilog | `verify.sh` | local |
| `facade/` | host register interface v3 (`tb_v3.py` runs the Python source under amaranth.sim) | `verify.sh` | long run |
| `native/` | `mk_fields_vh.py BLOCK` (settings record -> `fields.vh` of the block's tb); `--prefix P --vec NAME` adds a second block to the same tb (readout: `recorder --prefix R --vec rset` -> `fields_rec.vh`: `RF_*` / `RS_*` / `RSETTINGS_W` / `RSTATUS_W`, no `CMD_W` / `C_*` / `WS_*`) | - | - |
| `chip/` | whole chip: tb + budget synth | `verify.sh` | long run; the quick synthesis needs more than this tree (below) |
| `chip_lvds/` | whole chip of the LVDS board behind an ADC model: rows that answer without the capture clock, set-up buses, front end lines, lock of the link, lane rows, records of a ramp, clock crossing | `verify.sh` | long run |
| `cosim/` | Verilator model of the top for co-simulation (`build.sh`, `cosim_top.v`, `cosim_new.py`, `vl_tie.py`) | `build.sh` | long run; needs Verilator |
| `v3stim/` | MCU register write lists replayed on the cosim model (`run.sh`, `replay.py`, `truth.py` with one `truth_<family>.py` per row family, see "Rows of truth.py", `truth_selftest.py`, `model_compare.py`) | `run.sh` | not runnable here (see below) |
| `probes/` | RAM-shape mapping probes (`run_probes.sh`, `mem_probes.py`; expected cells in `expect.tsv`) | `run_probes.sh` | needs the quick-synthesis script |
| **`fpga/restore/verify/`** | | | |
| `restore/` | restore chip (`fpga/restore/emit.py`): bus rows, reload trigger, LCD scan, the text on it, fixed pin levels; writes one frame of the LCD pins | `verify.sh` | local |
| **`fpga/common/verify/`** | | | |
| `selftests.sh` | the self-tests of the checkers in this directory (`all.sh` calls it first) | `selftests.sh` | |
| `all.sh` | every block's `verify.sh`, one after the other | `bash fpga/common/verify/all.sh [BLOCK...]` | long run |
| `quick.sh` | the simulations of a pull request, side by side: `undamaged`, or `damages` of one job; `jobs` prints the job lists of the workflow from the folders here. Its table REST names the short blocks that share one job, PARTS the blocks whose damages are shared by several | `bash fpga/common/verify/quick.sh [undamaged \| damages] [BLOCK \| rest]` | local |
| `checks.sh`, `damages_passed.txt` | which blocks changed their checks since all their damages were caught (see "Damages") | `bash fpga/common/verify/checks.sh [BLOCK...]` | local |
| `block_synth.sh` | cell counts and logic levels of every block, without simulation | `bash fpga/common/verify/block_synth.sh [BLOCK...]` | needs yosys and the quick-synthesis script |
| `ivl.sh`, `ivl_selftest.sh` | `ivl`: iverilog with the port-width guard that every `verify.sh` sources; the self-test of the compile guards that depend on the text of the iverilog messages | `bash fpga/common/verify/ivl_selftest.sh` | local |
| `eg4_prims_selftest.sh` | the primitive models of `toolchain/sim/eg4_prims.v`: write enable of the distributed RAM driven and open (open = always write); bit order and word clock pin of the 1:4 input register | `bash fpga/common/verify/eg4_prims_selftest.sh` | local |
| `emit_pair_sums.sh`, `emit_sums_tree.sh`, `image_emit_sums.sh` | sha256 of the emitted Verilog: of two git commits (`emit_pair_sums.sh`), of this tree (`emit_sums_tree.sh`), of the three images product, debug and unit (`image_emit_sums.sh`); compare lists from one host and venv only | see the script headers | local |
| `lib.sh` | shared parts of the verify.sh files: `good` (undamaged run of a variant), `goods` (those of several variants side by side), `run_tb` (compile + simulate -> `ok bad`), `expect_checks`, `synth` (quick synth + cell counts), `verdict` (the VERDICT line and the exit status) | - | - |
| `signs.py` | `s8` / `s16` two's-complement helpers of the host models (`v3stim/truth.py`, `trigger/ref_model.py`) | - | - |
| `check_names.py`, `no_damage.tsv` | every check name of a Verilog bench has a damage that proves it, or a line with the reason; every `verify.sh` with a Verilog bench calls it. Not called: `facade/` (its Python bench makes the names per register row), `port_rules/` (breaks one line per rule itself), `model/` (no Verilog) | - | - |
| `damage.sh` | `damages`: runs every line of the block's `damages.tsv` | - | - |
| `damage.py` | format of the damage tables (read its header); applies one damage, judges one log, looks whether every damage of a table finds its text (`fit`) | - | - |
| `module_path.py` | the path of the module that a damage table names: the package of the bench first, else the one package that has it | - | - |
| `dmg_check.py` | every damage of a `.py` file finds its text exactly once; prints `<n> anchors, 0 bad` per table | `python3 -I fpga/common/verify/dmg_check.py [BLOCK...]` | local |
| `emit_check.sh` | emit a block + the top, compile both, run the register table self-check (`regmap_v3.py`), eight negative tests (`emit_damages.tsv`: unwired input, unread setting, unnamed Signal, unnamed memory port, and four of the chip level: a clock domain the chip does not define, a board input without connection, a misspelt clock net, an output pin without a driver); last line `EMIT_CHECK <blk> PASS` | `bash fpga/common/verify/emit_check.sh <blk>` | long run |
| `fpga/common/flow/` | place and route + bitstream + timing of both images (its README.md) | `pnr.sh` | needs more than this tree (below) |

## Environment of verify.sh

Read by `lib.sh` and the scripts it sources:

- `AMARANTH_PY`: the Python with Amaranth (default `python3`). `TB_TIMEOUT`: seconds per simulation.
- `GF_PREFLIGHT`: set by the compile-only preflight of the build tools: vvp and yosys are stubs
  there, only the emits and the compiles count. `GF_IVL` names the iverilog directory there (both
  in `docs/GLOSSARY.md`).
- `VVP_SLOTS`: a directory; at most `VVP_SLOT_N` (default 12) simulations hold a slot at the same
  time, over all scripts that use the same directory; `VVP_SLOT_POLL` is the seconds between looks
  for a free slot. The wait for a slot is not part of `TB_TIMEOUT`; unset = no limit.
- `VVP_TIME`: when set, the CPU time and the peak memory of every simulation go to `<log>.time`,
  one `INFO cpu` line per block; needs GNU time in `TIME`.
- `HDS_VERILOG`: absolute path of a store that `fpga/scope/emit_store.py make` wrote. The
  undamaged design is then copied from it; a damaged copy of the package is still emitted. Unset:
  everything is emitted. The result is the same. The restore chip is always emitted.
- `DMG_JOBS`, `DMG_PART`: see the comment above `damages` in `damage.sh`.

## Damages (`<blk>/damages.tsv`)

One line per damage, five TAB-separated fields; the comment line above it says what the damage does:

    file  old  new  variant  expected row

- `file` ending in `.py`: a source file of the package of the bench, else of the one package that has it. `old` must occur in it exactly once; a changed copy of the
  package is emitted. Any other name is a generated file of the run (`<blk>.v`, an include file), changed after the
  emit: every occurrence of `old` is replaced (at least one), and `old` may be a regular expression there, written
  `re:<pattern>` (Python syntax, `^` and `$` match at line ends, `new` may use `\g<1>`; `@NAME@` in the pattern is the
  value of `` `define NAME `` in the variant's `fields.vh`). Prefer the source: names in the generated Verilog can
  change with the design.
- `old`, `new`: exact text; `\n`, `\t` and `\\` stand for newline, TAB and backslash.
- `variant`: the build and testbench configuration to run, listed in the header of the block's `verify.sh`.
- `expected row`: the start of the text after `BAD ` in the testbench line that must appear, ending at a word end.

Lines starting with `#` are comments; the comment line directly above a damage is its label. Empty lines are ignored.

The run prints `damage <n> (<label>): caught by 'BAD <row>'` or `not caught: <reason>`; the reasons are: the undamaged run
of the variant fails, `anchor missing` (text not found, or nothing changed), emit failed, void run (compile error,
`TIMEOUT`, no `RESULT` line), and `no line 'BAD <row>'; seen: ...` with the rows that did fail.

`verify.sh undamaged` runs no damage: it looks whether each finds its text in the design (`damage.py fit`, line `DAMAGE_TEXT`), and
the last line says `dmg=not-run`. `verify.sh damages` runs only the damages and the undamaged runs that judge them; the last
line says `sim=not-run`. Without an argument it does both. `checks.sh [BLOCK...]` says without a simulation whether a block
needs its damages: `same <run>` if `damages_passed.txt` has the hash of its checks (testbench, tables, scripts, not the
design), else `changed`. After a PASS with every damage, write `<block> <hash> <run>` into that file by hand.

The simulation of a damage ends as soon as its log shows the expected row (last log line `STOPPED at BAD <row>`), so
such a log has no `RESULT` line. Without that row it runs to its end, as do the undamaged runs
and the facade tb, which runs in Python.

To add a damage: pick the behaviour the testbench must protect, write the smallest change that breaks it, name the row
that must see it, run `dmg_check.py` and `check_names.py`, then the block. If it is not caught, add the missing check to the testbench first;
never weaken a damage to get a PASS. A change of the number of checks needs the new number in `checks.tsv` (a line
`<variant> TAB <number>` per variant); the run prints the number it counted.

## Chip bench (`chip/`) and flow (`fpga/common/flow/`)

`chip/verify.sh` - testbench `tb_chip.v` on the emitted chip as three images (product, test image `HDS_IMAGE=debug`
with `-DTEST`, unit-test image `HDS_IMAGE=unit` with `-DUT`), the damages of `chip/damages.tsv`, the ADC pin order of
the emitted chip against the board wiring (`chip/adc_pins_check.py`), the clock crossings of the emitted chip (`chip/cdc_cross_check.py`: a synchroniser cell of cdc.py or a row in `chip/cdc_cross.tsv` with sink domain, source domains, the exact source registers (bits where not all) and the reason; self-test on a damaged compose.py / pads.py, a stale row and crafted texts), `fpga/common/flow/flow_build_test.sh` (ff_init of flow_build.sh under `set -e`) and the quick synth of the product and the test
image against the chip budget (EG4X20: LUT4 19600, flip-flops 19600, BRAM9K 64, BRAM32K 16, MULT18 32; docs/developer/31-interfaces.md, "Resource budget"). The
product run includes the signal path: pseudo-random codes at the 16 ADC pins, one record, 64 words per channel read over
the bus and compared with the codes that were at the pins, and the trigger rows (a step on a quiet CH1 stops the record
without a force, at the element the post-trigger length puts it (487 of 1024); a quiet input does not stop it; one force ends it). Every
output pad is connected: the LCD pads (one scan line of the graticule frame colour in the pad order typed in the
testbench, hsync, vsync, data enable), the 14 DAC pads (four codes with one bit pattern per code bit), the board pads
(relays and gain, input switch, PWMs, buzzer, aux switch, serial pins), the converter and DAC clocks; the bus pads are
checked for release outside a read. Last line
`VERDICT chip PASS|FAIL|FAIL-budget|FAIL-synth sim= test= ut= dmg= ...`.

`fpga/common/flow/pnr.sh [SEED...]` (default seeds 1-6, all in parallel, fresh `-j` job tree) - per seed, in this order:

| step | script | output (under `fpga/build/pnr/runs/s7pnr_s<SEED>/`) | inputs from `toolchain/` |
|---|---|---|---|
| emit `chip.v` + clock SDC | `pnr.sh` | `fpga/build/pnr/chip.v`, `clocks.sdc`, `td_timing.txt` | clock table `fpga/common/clock_table.py`, the generator of the micro-architecture timing table |
| synthesis | `flow_seed.sh` -> `flow_build.sh`: yosys `synth_anlogic -eg4` (cached across seeds) | `synth.json` | the yosys fork, its synthesis options script and the synthesis cache |
| legalize | the legalizer script of the build tools | legal cells | the same legalizer |
| pads | `pins_elec.py` (+ `tdc_cells.py` for the unit-test image) | `pins.txt` | the pin table of the chip build, own pad table `fpga/boards/hds307s/pins.py` `pad_table()` (also `pads.json` for the bitstream generator option `--pads`) |
| place and route | nextpnr EG4 fork (`PNR_FORK`, default 8520994fb4) | `routed.json`, `pnr.log` | `ext/nextpnr-eg4/snap/` (binary + chip database) |
| bitstream | the bitstream generator of the build tools | `fpga.bin` | the same generator, the vendor tool data, own header writer, pre-load frames generated by `prjeagle.bitgen` |
| decode | `prjeagle.bitfile`, `prjeagle.unpack_fast`, `prjeagle.netlist`, `gclk_from_nl.py`, `prjeagle.verilog` (via the decoder script of the build tools) | `tiles/`, `nl/`, `fpga/build/pnr/hdssim/hds_s7pnr_s<SEED>.v` | the decoder scripts, the vendor tool data and its netlist database |
| static timing | SDF decoder + static timing script of the build tools | `sta.txt`, `sta.tsv` | the timing tables of the build tools |
| gates | `pnr.sh` (fork checks, DRC, own-pad-table gate `pad_table_check.py`, `iol_same.py`), `pll_post.py` (PLL rules on the decoded bitstream + STA per PLL output; comparison with the references that are there), `sta_names.py` | `pnr_verdict.txt` = PASS or FAILED | none needed by a seed; `ext/simtest/` (TD references) and `ext/stock307/` are compared with by `pll_post.py` when there |

The job exits 0 only if every seed passed. Knobs and their defaults are listed in the `pnr.sh` header.
The check that no pad drive is above stock belongs to the image packaging step, whose scripts are not published.

## Flow scripts that need files this tree does not contain

The scripts are published because their logic is the documentation of the flow. A script that is not in this tree at all
(it compares against stored runs of the authors' flow or against old revisions of the repository) is not listed.

| script | what it does | missing | without it |
|---|---|---|---|
| `fpga/common/flow/pnr.sh` and the scripts it calls per seed: `fpga/common/flow/flow_seed.sh`, `fpga/common/flow/flow_build.sh`, `fpga/common/flow/pad_table_check.py`, `fpga/common/flow/pll_post.py` | whole chip: emit, synthesis, legalize, pads, place and route, bitstream, decode, timing, gates | the chip data (`fpga/README.md`, quick start step 5). With it, first build the forks of yosys, nextpnr and prjeagle: `toolchain/ci/image_tools.sh` | stops |
| `fpga/common/flow/pll_ref_cmp.py`, called by `fpga/common/flow/pll_post.py` | compares the PLLs of a run with reference designs | designs built with the vendor tool, and the original FPGA image of the board (`pll_reference.py` of the board package names it) | skipped, with the line `comparison not run: <files>`; the seed can still pass |
| `cosim/build.sh`, `cosim/libkey.sh`, and `v3stim/run.sh`, which calls them | Verilator model of the top and its key (`cosim/README.md`) | the C++ harness `cosim_c.cpp` | no model: `build.sh` ends with `BUILD FAIL` |
| `probes/run_probes.sh`, `block_synth.sh`, the `synth` step of `lib.sh` | quick synthesis (cell counts, logic levels) | the quick-synthesis script | the first two fail; a block run ends with `synth=not-run` |

## Co-simulation (`cosim/`)

`cosim/build.sh` emits the top, wraps it in `cosim_top.v` (clocks, the ADC stimulus and the pins of the MCU bus and the
LCD) and builds with Verilator and the C harness of the build tools (bus timing, ADC stimulus, LCD capture) one shared
library per key, `libcosim_s7top_<key>.so`; the key covers the sources, the tool versions and the flags.
`cosim_new.py` loads it into Python (`RawFpga`: register writes / reads with bus timing, an ADC ramp or the loopback of
the generator's DAC, LCD capture). The replay below drives it with register lists; the firmware compiled for the PC runs on
it in the tests with the feature `cosim` (`mcu/fpga-cosim`).
`cosim/README.md` describes the model forms and the variables of the build, `cosim/EXPECT.md` names the check that covers
each function of the instrument.

## Register-stimulus replay (`v3stim/`)

`bash fpga/scope/verify/v3stim/run.sh` (needs Verilator) builds the cosim model and replays every `v3stim/v3/*.lst` - the
register write lists the MCU host test writes (`mcu/fpgamap/src/tests.rs`, which fails when a checked-in list is
stale; do not edit the lists), then runs `truth.py` (judges those replays against the ramp stimulus, `VERDICT
v3stim-truth`; also run by hand: `python3 -I fpga/scope/verify/v3stim/truth.py [V3_DIR]`) and its selftest
(`truth_selftest.py` = `truth.py --selftest`), ending in `VERDICT v3stim PASS|FAIL lists=<ok>/<n> top=<sha>
truth=<p>/<n> selftest=PASS|FAIL models=<equal>/<n>` (PASS = all four). `models` = three short lists replayed on the plain
model too: `model_compare.py` wants every observed value and time equal to the gated model's. With
`COSIM_DAMAGE=facade_record_fifo_data_q` the gated model gets one wrong next state and the row must fail.

What `v3stim` judges: that the whole chip, driven with the register writes the MCU code really makes (the lists of the host
test), gives back what the MCU expects. `truth.py` checks the sample data against the ramp that feeds the ADC pins (every lane
rises, words per take, the order inside peak pairs, time-base scale, sample rate, the deep rings, the merge of the single-channel
mode, trigger placement, roll mode) and the user-interface frames against the frames of the MCU's display code, pixel by pixel.
The block benches judge each block alone; this is the check of the blocks together under the MCU's own write sequences. **A reader of this tree cannot run it**: `run.sh` needs Verilator
and the C bridge of the co-simulation harness of the build tools (not in this tree), and `truth.py` judges only the replay
files that `run.sh` writes. Only `python3 -I fpga/scope/verify/v3stim/truth.py --selftest` (the judge against made-up replays) runs here.
Its result is therefore not part of what `all.sh` shows.
UI lists (`ui_full`, `ui_trace`, `ui_shot`, written by `tests.rs` `v3stim_ui_lists` from the fw's glass display code, each
with one expected `<list>_<n>.rgb565` frame per `L` capture): `truth.py` UIFRAME decodes each capture (`lcd_frame`, own pin
order) and compares it to the expected frame (`UIFRAME <list> <n> PASS|FAIL diff=<k>/76800 first=(x,y,rtl,exp)`, PNG
`<list>_<n>.png` beside the pickle); UISHOT compares the popped shot_fifo (0x63) words of `ui_shot` with its LCD-pin frame.

### List ops (`replay.py`)

Registers are written and read raw, by address; a take follows `docs/developer/47-record-contract.md`.

| op | meaning |
|---|---|
| `W rr vvvv` | write register rr |
| `T n` | one take: write cmd_take (0x58), poll STATUS take_ready, read take_len (0x5A), take_start (0x5C) and take_ref (0x5D), pop n words of record_fifo (0x5E), write cmd_release (0x59). The list writes the window rows 0x50 to 0x52 before it: they are copied at the take. n may differ from win_words, the fetch goes on round the ring |
| `P n` | the second half of a take whose cmd_take the list wrote itself (`W 58`), so that a take can stay pending across later writes: from the poll of take_ready on as `T` |
| `R rr` | one register read: the value, and the ns from the end of the last write to the end of the read |
| `D us` | let the simulation run for us microseconds |
| `Q rr mask max_us` | poll rr (1 us gap) until (value & mask) != 0; after max_us it prints `BAD Q` |
| `N rr n` | pop n words of register rr in order (the screenshot FIFO 0x63) |
| `L n` | capture the 20 LCD pins at n rising pixel clocks, n <= 200000 (the capture buffer): {de, vsync, hsync, rgb[15:0]}, sync active high, pixel clock period 2 x 77.042 ns |
| `S n gap_ns` | n DAC samples: n times run gap_ns, then read the DAC register of the top in pin order (`truth_gen.py` puts the bits back in order) |
| `A loop`, `A ramp` | the ADC source from here on: loop = both ADC inputs play the DAC ((code >> 6) - 128, two's complement), so that a serial frame from the generator table reaches the trigger; ramp = the ramp of the co-simulation, which is also the source at power-up |
| `M name` | print the simulated time, the clock, the user CPU time and the peak memory of the replay (for speed measurements) |

The pickle holds the list text and its sha, the sha of the replayed top (`top_sha`), the library stamp (`lib`), the streams
and registers of every take, the `R` reads, the `N` words (`pops`), the LCD captures and the `S` blocks (`samples`: gap_ns, raw
DAC words, ns from the last write to the first sample, number of writes before it).

### Rows of truth.py

Each row's rule is in the docstring of the function named here (`none_rows`: in the comment above it). `UIFRAME` and `UISHOT` lines have their own form; the sha in the
VERDICT line is `unknown` for a pickle without one.

| module | rows and functions |
|---|---|
| `truth.py` | REGMAP `regmap_check`, TAKES `judge`, WORDS `words_judge`, EXTENT `extent_judge`, MONO `mono_row`, ORDER `order_row`, TRIG `trig_row`, FRESH `fresh_row`, MERGE `merge_judge`, RATE `rates`, APPLY `apply_row` |
| `truth_text.py` | SCALE `scale_verdict` |
| `truth_centre.py` | TRIGPOS CENTRE `centre_rows`, SEGCOUNT SEGPOS SEGTIME SEGREWIN `seg_rows`, LANE `lane_row`, LANESEQ `lane_seq_row` |
| `truth_deep.py` | ROLL `roll_row`, DEEP `deep_rows` |
| `truth_trig.py` | TQPOS TQHOLD `tq_rows`, HIRES LOWPASS `acq_rows` |
| `truth_status.py` | DONEANY TRIGWAIT EVRECDONE EVUNDER TRIGMEAN CMDFORCE REFPTR STATS TAKESHORT, ROWLIST (a `row_` list without a rule: FAIL) `none_rows` |
| `truth_ui.py` | UIFRAME UISHOT `ui_rows`, XYDOTS `xy_rows`, SPAN3EVENT `span_rows` |
| `truth_gen.py` | GENTABLE GENBURST GENMANUAL `gen_rows`, GENNOISE `noise_rows` |
| `truth_ser.py` | SERHIT SERMISS `ser_rows`, SERBUS `bus_rows` |

The self-test cases of a family `truth_<family>.py` are in `truth_<family>_cases.py` (`centre`, `deep`, `trig`, `status`, `ui`,
`gen`, `ser`). The generic rows of `truth.py`, SCALE and MERGE have theirs in `truth_selftest.py`; FRESH, REGMAP, the guards of
the judge and more inputs of MONO, SCALE and TRIG in `truth_guard_cases.py`. `truth_bench.py` makes the takes and holds the case
table, `truth_ramp.py` makes the ramp takes.
