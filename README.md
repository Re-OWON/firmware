# Replacement firmware for the OWON HDS307S

Sources of a replacement firmware for the OWON HDS307S handheld oscilloscope, multimeter and generator: the MCU
application and the FPGA design. It contains no original firmware and no vendor files; which facts come from studying the original device is listed in
[docs/reverse-engineering/PROVENANCE.md](docs/reverse-engineering/PROVENANCE.md). The design is published; a bitstream cannot be built from it, because the yosys, nextpnr and prjeagle forks that the build needs are not published. All paths in the documents are
relative to this directory.

| directory | contents | result |
|---|---|---|
| `fpga/` | the FPGA design in Amaranth (`fpga/hds307s/`, one module per block) with its testbenches (`fpga/verify/`) | Verilog of the chip; start with `fpga/README.md` |
| `mcu/` | the MCU application, a Rust workspace (`no_std`, GD32F303) and the host-side screen renderer `mcu/host` | `cd mcu && cargo build --release -p hds307s-fw`; see `mcu/README.md` |
| `docs/` | developer information, what is known of the scope, glossary, licences | |
| `toolchain/` | the few tools that the builds above call | |
| `scripts/` | `check-no-vendor.sh`, a guard for commits; `check-docs-menu.py`, and `github_blocks.py`, used when the documentation pages are built | |
| `docs/mkdocs.yml`, `site_theme/` | settings and look of the documentation pages | `docs/` as web pages: https://re-owon.github.io/firmware/ |

To put the firmware on a scope, and to go back to the original one: [INSTALL.md](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md).

Licence: GPL-3.0-or-later, the text is in [LICENSE](LICENSE).
The crates, fonts and tools of other projects that this tree uses: [docs/THIRD-PARTY.md](docs/THIRD-PARTY.md).

## Quick start

Five steps for the FPGA, in the order of the flow; the commands and the table of fork addresses are in
`fpga/README.md` ("Quick start").

| step | what | from this tree today |
|---|---|---|
| 1 | tools: Python 3.13 or newer, iverilog and vvp (same directory), GNU `timeout` and `stdbuf`, the Amaranth fork of `toolchain/amaranth_pin.txt` (first: `emit.py` refuses any other), and for steps 3 (quick synthesis) to 5 forks of yosys, nextpnr and prjeagle | the Amaranth fork can be installed with the address of `toolchain/amaranth_pin.txt`; the yosys, nextpnr and prjeagle forks are not published |
| 2 | make the Verilog: `cd fpga && "$AMARANTH_PY" -m hds307s.emit chip build/emit` | yes |
| 3 | run the checks: `bash fpga/verify/emit_check.sh chip`, `bash fpga/verify/<block>/verify.sh` | yes; the quick-synthesis step of a block run needs a script of the build tools that is not in this tree and is skipped (the result line says `synth=not-run`) |
| 4 | place and route: `fpga/verify/chip/pnr.sh` | no: needs the yosys, nextpnr and prjeagle forks (not published), the chip data of step 5 and the scripts that connect them |
| 5 | chip data of the EG4X20 from your own copy of the vendor tool (Anlogic TD 5.0.3) | no: the script is not published |

The MCU: `cd mcu && cargo build --release -p hds307s-fw`, see `mcu/README.md`.

## Requirements

- MCU: the Rust nightly of `mcu/rust-toolchain.toml` with target `thumbv7em-none-eabihf`, Python 3 and git.
  `cargo` must be the one of rustup, which reads that file; the cargo of a Linux distribution has no such target.
  `toolchain/flash/stack_frames.sh` also needs the binutils for `arm-none-eabi` (`objdump`, `nm`, `readelf`) and gawk.
  `cd mcu && cargo check -p hds307s-fw` checks the firmware. The bootloader `mcu/boot` builds from this tree too
  (`cargo build --profile boot -p hds307s-boot`; its reset stub is `mcu/boot/src/reset_stub.S`; checked on a copy
  with only the published files).
- FPGA: Python 3 with the packages of `fpga/requirements.txt`; the Amaranth fork of `toolchain/amaranth_pin.txt`; iverilog for
  the testbenches.

## Pull requests

A pull request builds and tests the MCU firmware and the bootloader, makes the FPGA's Verilog and simulates its blocks
(`.github/workflows/check.yml`; the FPGA image is not built). On a PC: the `run:` lines of that file, one after the other,
from this directory; the simulations alone are `bash fpga/verify/quick.sh`.

## What is missing

- The scripts that connect the yosys, nextpnr and prjeagle forks into one flow, the script that makes the chip data from your
  vendor tool, and the tools that pack a release. A bitstream cannot be built from this tree: the design is published, the yosys, nextpnr and prjeagle forks are not.
- Data of the instrument: images, dumps and recordings. Host tests that read them (`mcu/testdata/TABLE.BIN`,
  the master record of the calibration, the recordings of the arbitrary-waveform generator, recorded vectors) build here and are ignored (`ignored, needs FILE, not published`).
  `reported.bin` is read by no test.

## Guard

`scripts/check-no-vendor.sh --staged` checks the index, `scripts/check-no-vendor.sh <revisions>` a range (`HEAD` = the
whole history), `--selftest` the guard itself. As a pre-push hook:

    printf '#!/bin/bash\nexec "$(git rev-parse --show-toplevel)/scripts/check-no-vendor.sh" --pre-push "$1"\n' > .git/hooks/pre-push && chmod +x .git/hooks/pre-push
