# Co-simulation model

`fpga/scope/verify/cosim/build.sh` turns the emitted top into a shared library: Verilator compiles
`cosim_top.v` around the top, and the C harness `cosim_c.cpp` gives it bus timing, ADC stimulus and
LCD capture. `cosim_new.py` loads the library into Python. What the model is used for: `EXPECT.md`.

The harness, the Python class that `cosim_new.py` extends and the speed benchmark named below belong
to the build tools (`fpga/common/verify/README.md`), which are not part of this tree. So the model cannot be
built from this tree; the files here show how it is made and what it assumes.

## Model forms

`libkey.sh` is the one place that defines the flags. `build.sh` prints the form it built.

- **default**: none of the variables below is set. The clocks come from the C harness, there is one
  eval per rising clock edge, and the top is activity-gated (`vl_flat.py`, `vl_gate.py`, groups in
  `vl_groups.json`). Needs yosys, clang++ and ld.lld; runs about 15 times faster than the plain form.
- **plain**: `COSIM_PLAIN=1`. The clocks are delays in `cosim_top.v` (`--timing`), compiled by g++,
  no gating; `COSIM_*`, `OPT_*` and `CXX` values are added to its flags. A probe build (`VL_EXTRA`)
  always has this form, because the gated top has no inner names of the design.
- **custom**: any variable of the table but `COSIM_DAMAGE` is set without `COSIM_PLAIN`: the plain
  flags plus the given values.

`build.sh` and the replay build one form and do not compare it with another one. That the gated
model equals the plain one rests on the argument under "Activity gating"; to test it, run the same
list on both forms, and once with `COSIM_DAMAGE`, which must differ.

| Variable | Meaning |
|---|---|
| `VL` | the Verilator binary (default `verilator`) |
| `COSIM_PLAIN` | 1 = the plain form |
| `COSIM_VL_FLAGS` | Verilator flags, appended to the base line |
| `OPT_FAST`, `OPT_SLOW`, `OPT_GLOBAL` | Verilator's make variables, given to make only when set |
| `COSIM_GXX_FLAGS` | flags for compiling and linking the harness, appended |
| `CXX` | C++ compiler of model and harness (default g++; `CXX=g++` counts as not set) |
| `COSIM_ENV` | NAME=value words, exported for the whole build; an empty value is exported empty |
| `COSIM_MAKE` | NAME=value words for the make command line of the model, where the makefile's own `=` lines (`AR`, `LINK`) beat the environment |
| `COSIM_DAMAGE` | a register name: the gated model with bit 0 of the next state of that register inverted, to prove that a comparison sees a wrong model; refused with a form that is not gated |
| `COSIM_OUT` | another directory for model and library (default: the model directory of the build tools) |
| `VL_EXTRA` | Verilator arguments of a probe build: the defines `PROBE0`, `PROBE1`, `WRLOG`, `RDLOG` of `cosim_top.v` |

The speed benchmark, which replays the same lists on several forms of the model and compares their
run times, sets these variables from its config files. clang++ and ld.lld are looked for in
`nix-shell -p clang lld` when they are not on PATH; yosys must be there (`YOSYS` names another
binary).

## Switches in `COSIM_VL_FLAGS`

- `+define+CS_EXTCLK`: the clocks are input ports that the C harness toggles at the instants of the
  delays; `--timing` becomes `--no-timing`.
- `+define+CS_ONEEVAL` (needs `CS_EXTCLK`): no eval at a falling clock edge. The ramp, the loopback
  select and the ADC registers of the falling core edge are then in `cosim_c.cpp`. This is right
  only while the top has no falling-edge logic; the build checks that and stops otherwise.
- `+define+CS_GATED` (with `CS_ONEEVAL`): the model is built from the activity-gated copy of the top.

Each switch is part of the key, so two forms never share a model.

## Activity gating

Verilator runs the whole clocked code on every edge, although most registers of this design hold for
thousands of clocks. `vl_gate.py` splits the registers and memory write ports into groups. A group is
evaluated at a core clock only when something it reads (a register, a memory, a pin; found by tracing
its next-state logic back) changed at the clock before. If nothing it reads changed, its next state
is the one it computed last time, which is the state it already holds, so skipping it changes
nothing, whatever the split; the split only decides the speed.

- `wake` has one bit per group: evaluate at this clock. A commit sets the bits of all readers of a
  register whose value changed. Group 0 is never gated.
- Phase 1: every awake group computes the next values `t_*` from the old `q_*`.
- Phase 2: every awake group commits `t_*` to `q_*`.

All this is one always block with blocking assignments, so the order is as written. The lcd clock
domain is one block without gating and with nonblocking assignments; it reads core registers through
nonblocking copies `x_*`, so a simultaneous edge sees the old values.

## Stimulus

The core clock has 125 MHz, the lcd clock 6.49 MHz (`docs/developer/31-interfaces.md`). On every falling core
edge the ADC inputs take one of three sources, selected by `cs_adc_src` (sources 0 and 1 also by the
replay op `A loop`):

- 0, the power-up value: a ramp. The counter `rca` runs while `ramp_on` is 1; channel a = its bits
  from `rampsh` on, channel b = the same plus `bofs`, or inverted when `binv` is 1.
- 1: the generator loopback. Both channels get the top 8 bits of the DAC code as a two's complement
  value. This is a stimulus path, not a model of the board: the comment beside `lv` in `cosim_top.v`
  names what it assumes.
- 2, only in the `CS_ONEEVAL` forms: a sine, a square or a DC level in volts per input, times a gain,
  plus an offset and noise in ADC codes (`cs_adc_input`, `cs_adc_input_noise`). Its frequency need
  not divide the core clock. The Rust crate `mcu/fpga-cosim` sets gain, offset and noise from the
  relay, gain and offset DAC rows that the firmware writes; both follow a write at once. The noise
  has a white part, new at every core clock, and a part that stays for 64 of them.

`cs_adc_noise` adds noise to source 0 or 1, with its standard deviation in ADC codes, a new value
every `hold` core clocks and its own values for each channel. With `hold` 1 the noise is white, and
the activity gating saves nothing in the capture path. It is off at power-up and exists only in the `CS_ONEEVAL` forms. The
firmware needs it at its start: the scan of the capture phase waits until an input at GND flips
between the codes -1 and 0, which a noiseless input never does.
