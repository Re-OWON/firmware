# fw-export: firmware sources (MCU, FPGA, specifications)

Own sources of the HDS307S replacement firmware, exported without stock or vendor-derived files.

| dir | what | builds what |
|---|---|---|
| `mcu/` | Rust workspace (`no_std`, thumbv7em-none-eabihf, GD32F303): crates `fw` (binary), `app`, `ui`, `fpgamap`, `scope-core`, `scpi`, `usbtmc`, `console`, `dmm`, `fat`, `settings`, ... plus `mcu/host` (separate workspace: UI renderer to PNG) | the MCU application image (`cargo build --release -p hds307s-fw` in `mcu/`) |
| `fpga/` | Amaranth design (`fpga/hds307s/`), one module per block, with block testbenches and checks (`fpga/verify/`) | Verilog of the chip top (`python -m hds307s.emit top <dir>` from `fpga/`) |
| `docs/` | specifications of the FPGA blocks, the register map (interface v3), the MCU take plan, flash layout | - |
| `toolchain/flash/` | only what the firmware build needs or checks: `link_cold.py` (the linker wrapper named in `mcu/.cargo/config.toml`), `stack_frames.sh`, `hot_calls.py`, `size_diff.py`, `flashmap.py` | - |
| `scripts/` | `check-no-vendor.sh` guard | - |

## Toolchain needs
- Rust nightly with target `thumbv7em-none-eabihf` (`mcu/rust-toolchain.toml`), Python 3 (`mcu/regs/build.rs` runs `gen_regs.py`, which reads `fpga/hds307s/regmap_v3.py`), git (build id stamp).
- FPGA emit: Amaranth in a Python venv. The chip flow (yosys, nextpnr, bitstream writer) is NOT part of this repo; the scripts under `fpga/verify/chip/` call the forks `yosys-eg4`, `nextpnr-eg4` and the tool `prjeagle` by name only.
- Host checks: `cd mcu && cargo check --workspace --exclude fpga-model` (the default target is the MCU; `fpga-model` is host-std).

## What is not here (and why)
Stock firmware or bootloader bytes, device dumps and recordings, vendor tool files, images (`.bin` `.bba` `.upp` `.hex`), session / planning files. Consequence: host tests that read such test data (`mcu/testdata/TABLE.BIN`, `reported.bin`, `calib_master.bin`, `awgu/`, recorded vectors) do not build here; `cargo check` of the library and firmware code does. Links in `docs/README.md` to `planning/` and `history/` are dead for the same reason.

## Guard
`scripts/check-no-vendor.sh --staged` (index), `scripts/check-no-vendor.sh <rev-range>` (a bare `HEAD` checks the whole history), `--selftest`. Install the pre-push hook:

    printf '#!/bin/bash\nexec "$(git rev-parse --show-toplevel)/scripts/check-no-vendor.sh" HEAD\n' > .git/hooks/pre-push && chmod +x .git/hooks/pre-push
