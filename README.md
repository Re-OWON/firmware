# Replacement firmware for the OWON HDS307S

Sources of a replacement firmware for the OWON HDS307S handheld oscilloscope, multimeter and generator: the MCU
application and the FPGA design. It contains no stock firmware and no vendor files. All paths in the documents are
relative to this directory.

| directory | contents | result |
|---|---|---|
| `fpga/` | the FPGA design in Amaranth (`fpga/hds307s/`, one module per block) with its testbenches (`fpga/verify/`) | Verilog of the chip; start with `fpga/README.md` |
| `mcu/` | the MCU application, a Rust workspace (`no_std`, GD32F303) and the host-side screen renderer `mcu/host` | `cd mcu && cargo build --release -p hds307s-fw`; see `mcu/README.md` |
| `docs/` | specifications of the blocks, register map, flash layout, glossary | |
| `toolchain/` | the few tools that the builds above call | |
| `scripts/` | `check-no-vendor.sh`, a guard for commits | |

## Requirements

- MCU: the Rust nightly of `mcu/rust-toolchain.toml` with target `thumbv7em-none-eabihf`, Python 3 and git.
  `cd mcu && cargo check --workspace --exclude fpga-model` checks the code (`fpga-model` runs on the host only).
- FPGA: Python 3 with the packages of `fpga/requirements.txt`; iverilog for the testbenches.

## What is missing

- The tools that turn the Verilog into a bitstream (forks of yosys and nextpnr, the bitstream writer, the chip data) and
  the packaging and flashing tools. A bitstream cannot be built from this tree yet.
- Data of the instrument: images, dumps and recordings. Host tests that read them (`mcu/testdata/TABLE.BIN`,
  `reported.bin`, `calib_master.bin`, `awgu/`, recorded vectors) do not build here.

## Guard

`scripts/check-no-vendor.sh --staged` checks the index, `scripts/check-no-vendor.sh <revisions>` a range (`HEAD` = the
whole history), `--selftest` the guard itself. As a pre-push hook:

    printf '#!/bin/bash\nexec "$(git rev-parse --show-toplevel)/scripts/check-no-vendor.sh" HEAD\n' > .git/hooks/pre-push && chmod +x .git/hooks/pre-push
