# fpga/verify - verification of the FPGA design

Everything here checks the Amaranth design in `fpga/hds307s/` (overview: `fpga/README.md`). All commands run from the
`hds307s/` directory; paths below are relative to it. Heavy steps (Amaranth emit, iverilog/vvp, yosys, nextpnr,
Verilator) run only on the build host through `toolchain/gf.sh` (see `toolchain/README.md`); the light Python checks
run anywhere. Specs: `docs/README.md`; terms (gf, damage, VERDICT, facade, HYPOTHESIS, STOCK-COMPAT, OWN, ...):
`docs/GLOSSARY.md`.

## What "verified" means for a block

`fpga/verify/<blk>/verify.sh` does, in one build-host job:

1. **Emit** the block (`python -m hds307s.emit <blk>`) to `fpga/build/verify_<blk>/`.
2. **Testbench**: `tb_<blk>.v` (iverilog) on the emitted Verilog with the EG4 simulation primitives
   (`toolchain/sim/eg4_prims.v`). The tb prints one `BAD ...` line per failed check and ends with
   `RESULT ok=<n> bad=<n>` (the facade tb is `tb_v3.py` under amaranth.sim). The tb drives the block's settings record through
   `fields.vh`, generated per run by `native/mk_fields_vh.py` (field offsets are never hard-coded).
3. **Damages**: deliberate faults, each of which the tb must catch (`bad > 0`). A damage that is not caught means the
   tb has a coverage hole; the run FAILs.
4. **Quick synth**: `toolchain/nextpnr_eg4/probe.sh` = yosys with the chip flow's script, for cell counts and logic
   depth. A failed quick synth makes the run void (`FAIL-synth`), never a PASS.

Last line of every block verify.sh:

    VERDICT <blk> PASS|FAIL|FAIL-synth sim=<ok>/<bad> [extra runs] dmg=<caught>/<total> LUT=<n> FF=<n> BRAM=<n> B32K=<n> MULT=<n> depth=<levels>[ synth=FAILED]

| field | meaning |
|---|---|
| `PASS` | `ok > 0`, `bad = 0`, every damage caught, quick synth ran |
| `sim=ok/bad` | checks passed / failed in the good run |
| extra runs | recorder `deep=` (deep-memory emit) and `deeprt=` (runtime deep switch); facade has `v3=ok/bad f1=ok/bad v3dmg=<id><+ caught, - not caught, ? anchor missing>...` in place of `sim=` / `dmg=` (`f1` = the timed tb's F1 checks: F1 case + D6 window sweep, EXMC-FACADE D6) |
| `dmg=caught/total` | damages caught / damages run |
| `LUT FF BRAM B32K MULT` | quick-synth cell counts (BRAM = 9K block RAMs, B32K = 32K block RAMs, MULT = MULT18) |
| `depth` | longest LUT chain(s) between registers, per module |

## Run one block

    toolchain/gf.sh run -j -n s7_stats1 -i fpga -- bash fpga/verify/stats/verify.sh
    toolchain/gf.sh wait s7_stats1          # blocks until the job ends; prints the log tail (VERDICT line) and rc
    GF_R=git/hds307s_jobs/s7_stats1 toolchain/gf.sh pull fpga/build/verify_stats   # tb.log, tb_good.log, synth.txt
    toolchain/gf.sh rmjob s7_stats1         # after the results are read

`-j` gives the job its own copy of the tree on gf (`gf:~/git/hds307s_jobs/<name>`); job names are never reused (gf.sh
refuses a used name). The full log
is `gf:~/git/hds307s/toolchain/logs/gf/<name>.log`. Before the launch, check the source-damage anchors locally:
`python3 -I fpga/verify/dmg_check.py fpga/verify/<blk>/verify.sh`; gf.sh itself runs a compile preflight
(`toolchain/gf_preflight.sh`) and refuses to start a job whose emit or iverilog compile fails.

## Directory

| dir / file | verifies | entry | heavy? |
|---|---|---|---|
| `frontend/` | sample front end (gain, offset, saturation, decimation reload) | `verify.sh` | build host |
| `trigger/` | trigger (levels, hysteresis, auto timeout, 0x3C) on a small-counter build (`emit_tb.py`) | `verify.sh` | build host |
| `recorder/` | recorder + sample store (records, slots, deep mode, hold / stop rules) | `verify.sh` | build host |
| `readout/` | host read-out + resampler (window, zip, FIFO) | `verify.sh` | build host |
| `stats/` | streaming stats (extremes, frequency counters) | `verify.sh` | build host |
| `xy/` | XY plane writer | `verify.sh` | build host |
| `compose/` | compositor (LCD pixels, overlay, REF, screenshot) | `verify.sh` | build host |
| `gen/` | signal generator (table upload, gain, band PWMs) | `verify.sh` | build host |
| `fectl/` | front-end control + board outputs (relays, PWMs, serial frames) | `verify.sh` | build host |
| `facade/` | host register interface v3 (`tb_v3.py` runs the source; `srcdmg` with `EMIT=none`) | `verify.sh` | build host |
| `native/` | `mk_fields_vh.py BLOCK` (settings record -> `fields.vh` of the block's tb); `--prefix P --vec NAME` adds a second block to the same tb (readout: `recorder --prefix R --vec rset` -> `fields_rec.vh`: `RF_*` / `RS_*` / `RSETTINGS_W` / `RSTATUS_W`, no `CMD_W` / `C_*` / `WS_*`) | - | - |
| `chip/` | whole chip: tb + budget synth (`verify.sh`), place and route + bitstream + timing (`pnr.sh`) | see below | build host |
| `cosim/` | Verilator model of the top for co-simulation (`build.sh`, `cosim_top.v`, `cosim_new.py`, `vl_tie.py`) | `build.sh` | build host |
| `v3stim/` | MCU register write lists replayed on the cosim model (`run.sh`, `replay.py`, `truth.py`, `truth_selftest.py`) | `run.sh` | build host |
| `probes/` | RAM-shape mapping probes (`run_probes.sh`, `mem_probes.py`) | `run_probes.sh` | build host |
| `lib.sh` | shared block verify.sh parts: `PY`, `run_tb` (compile + run a tb -> `ok bad`), `synth` (quick synth + cell counts), `verdict` (the VERDICT line, strict synth-failed rule) | - | - |
| `signs.py` | `s8` / `s16` two's-complement helpers of the host models (`v3stim/truth.py`, `trigger/ref_model.py`) | - | - |
| `damage.sh` | the damage functions `dmg` / `srcdmg` (sourced by the block verify.sh) | - | - |
| `srcdmg.py` | one source edit (OLD exactly once -> NEW) in a copied tree; used by `srcdmg` and the emit_check ledger damage | - | - |
| `dmg_check.py` | source-damage anchors (every `srcdmg` line, the `srcdmg.py` calls) exist exactly once; prints `<n> anchors, 0 bad` | `python3 -I fpga/verify/dmg_check.py fpga/verify/<blk>/verify.sh [fpga/verify/emit_check.sh]` | local |
| `emit_check.sh` | emit a block + the top, compile both, run the register table self-check (`regmap_v3.py`); last line `EMIT_CHECK <blk> PASS` | `bash fpga/verify/emit_check.sh <blk>` | build host |

## Damages (`damage.sh`)

Each damage is one call in the block's verify.sh, after the good run:

- `dmg CLASS LABEL SED SRC [RUNARGS]` - `SED` is applied to the emitted Verilog `SRC`; the damaged copy must differ
  (else "sed did not apply") and the tb run on it must report `bad > 0`. `RUNARGS` = extra iverilog arguments
  (e.g. `-Ptb_recorder.DEEPRT=1`). Netlist names can change with the design, so prefer anchors that name ports or
  registers.
- `[SRC=<file>.py] [EMIT=..] [RUNNER=..] srcdmg CLASS LABEL OLD NEW [RUNARGS]` - the exact text `OLD` in
  `fpga/hds307s/<SRC>` (default `<blk>.py`; exactly one occurrence, else "anchor missing" = not caught) is replaced by
  `NEW` in a temporary copy of the package, which is emitted (`EMIT`: module name, default the block; a `.py` emit
  script, trigger `emit_tb.py`; `none` = the runner takes the copied tree, facade) and simulated by `RUNNER` (default
  `run`; e.g. trigger `runref`, readout `run_rec`). An emit failure or no RESULT = not caught. Use it when the emitted
  Verilog has no stable text to anchor on. `dmg_check.py` checks the anchors before a launch.
- `RUNNER=<fn>` also selects the runner of a `dmg` call (trigger: the reference tb).
- `CLASS` = the contract row class the damage breaks (docs/31 §9: `W` setting, `R` read window, `S` strobe; `stream`;
  `inv` / `A` = an invariant of docs/31 §10 or the block spec). `LABEL` = what the damage does, printed in the log.
- `dmg_done` sets `DMG=caught/total` for the VERDICT line (`DMARKS` = `<CLASS><+|-|?>` per damage, facade `v3dmg=`).

To add a damage: pick the behaviour the tb must protect, write the smallest change that breaks it (`dmg` with a sed
on a stable netlist line, or `srcdmg` on the Python source), run `dmg_check.py` for a `srcdmg`, then run the block once:
the new damage must show `bad=<n>` with n > 0 and `dmg=` must count it. If it is not caught, add the missing tb check
first; never weaken a damage to get a PASS.

## Chip flow (`chip/`)

`chip/verify.sh` - chip tb `tb_chip.v` on the emitted chip (full image, unit-test image `HDS_REDUCED=1` with `-DUT`,
two damages: board bit-13/14 swap removed, PLL phase select tied) + quick synth of the core top against the chip
budget (EG4X20: BRAM9K 64, BRAM32K 16, MULT18 32; docs/31 §8). Last line
`VERDICT chip PASS|FAIL|FAIL-budget|FAIL-synth|FAIL-rule4 sim= ut= dmg= ...`.

`chip/pnr.sh [SEED...]` (default seeds 1-6, all in parallel, fresh `-j` job tree) - per seed, in this order:

| step | script | output (under `fpga/build/pnr/runs/s7pnr_s<SEED>/`) | inputs from `toolchain/` |
|---|---|---|---|
| emit `chip.v` + clock SDC | `pnr.sh` | `fpga/build/pnr/chip_nl.v`, `clocks.sdc`, `td_timing.txt` | `nextpnr_eg4/hds_clocks.sdc`, `nextpnr_eg4/timing/mk_uarch_timing.py` |
| synthesis | `flow_seed.sh` -> `flow_build.sh`: yosys `synth_eg4.ys` (cached across seeds) | `synth.json` | `nextpnr_eg4/` (yosys fork, techmaps, `eg4_synthopt.sh`, `synth_cache.py`) |
| legalize | `eg4_legalize.py` | legal cells | `nextpnr_eg4/eg4_legalize.py` |
| pads | `pins_elec.py` (+ `tdc_cells.py` for the unit-test image) | `pins.txt` | `data/pins.csv`, own pad table `fpga/hds307s/pins.py` `pad_table()` (also `pads.json` for `eg4_bitgen.py --pads`) |
| place and route | nextpnr EG4 fork (`PNR_FORK`, default fd34o) | `routed.json`, `pnr.log` | `ext/nextpnr-eg4/snap/` (binary + chip database) |
| bitstream | `eg4_bitgen.py` | `fpga.bin` | `nextpnr_eg4/eg4_bitgen.py`, `ext/td503/`, own header `bitstream/hds307s_header.py`, `data/eg4_preload.json` |
| decode | `anlogic_bitstream.py`, `eg4_unpack.py`, `eg4_netlist.py`, `gclk_from_nl.py`, `eg4_verilog.py` | `tiles/`, `nl/`, `fpga/build/pnr/hdssim/hds_s7pnr_s<SEED>.v` | `bitstream/`, vendor tool snapshots (not exported) |
| static timing | `dec_sdf.py` + `sta_dec.py` | `sta.txt`, `sta.tsv` | `nextpnr_eg4/timing/` |
| gates | `pnr.sh` (fork checks, DRC, own-pad-table gate `pad_table_check.py`, `iol_same.py`), `pll_post.py` (PLL placement rules vs TD references + STA per PLL output), `sta_names.py` | `pnr_verdict.txt` = PASS or FAILED | `ext/simtest/` (TD references), `ext/stock307/` (checker-only: `pll_post.py`, s7pkg `drive_check.py`; no flow input) |

The job exits 0 only if every seed passed. Knobs and their defaults are listed in the `pnr.sh` header.
`chip/drive_check.py` (pad drive <= stock) belongs to the image packaging step, which is not in this tree yet.

## Co-simulation (`cosim/`)

`cosim/build.sh` emits the top, wraps it in `cosim_top.v` (the stock cosim port list) and builds a Verilator model
`toolchain/ext/cosim/libcosim_s7top_<sha>.so` with the C bridge `toolchain/cosim/cosim_c.cpp`. `cosim_new.py` loads it
from Python (`RawFpga`: register writes / reads with bus timing, ADC ramp stimulus, LCD capture). `cosim/EXPECT.md` says
why the earlier stock-firmware gate no longer runs (the top speaks interface v3 only) and where each of its scenarios
is covered now.

## Register-stimulus replay (`v3stim/`)

`bash fpga/verify/v3stim/run.sh` (build host) builds the cosim model and replays every `v3stim/v3/*.lst` - the
register write lists the MCU host test writes (`mcu/fpgamap/src/tests.rs`, which fails when a checked-in list is
stale; do not edit the lists), then runs `truth.py` (judges those replays against the ramp stimulus, `VERDICT
v3stim-truth`; also run by hand: `python3 -I fpga/verify/v3stim/truth.py [V3_DIR]`) and its selftest
(`truth_selftest.py` = `truth.py --selftest`), ending in `VERDICT v3stim PASS|FAIL lists=<ok>/<n> top=<sha>
truth=<p>/<n> selftest=PASS|FAIL` (PASS = all three).
UI lists (`ui_full`, `ui_trace`, `ui_shot`, written by `tests.rs` `v3stim_ui_lists` from the fw's glass display code, each
with one expected `<list>_<n>.rgb565` frame per `L` capture): `truth.py` UIFRAME decodes each capture (`lcd_frame`, own pin
order) and compares it to the expected frame (`UIFRAME <list> <n> PASS|FAIL diff=<k>/76800 first=(x,y,rtl,exp)`, PNG
`<list>_<n>.png` beside the pickle); UISHOT compares the popped 0xA3 words of `ui_shot` with its LCD-pin frame. Replay ops
beyond W/T/R/D/L/S: `Q rr mask max_us` (poll until (value & mask) != 0) and `N rr n` (pop n words of rr).
