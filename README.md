# Replacement firmware for OWON handheld oscilloscopes

Sources of a replacement firmware for handheld oscilloscopes of OWON: the MCU application and the FPGA design.
Both are built for three boards: the one of the HDS307S, HDS272(S) and HDS242(S), the one of the HDS2102(S) and HDS310S, and the
one of the HDS2202(S) and HDS3202S. Tried on an HDS307S only.
This tree contains no original firmware and no vendor files; which facts come from studying the original device is listed in
[docs/reverse-engineering/PROVENANCE.md](docs/reverse-engineering/PROVENANCE.md). The FPGA image also needs chip data of the EG4X20, which comes from the vendor's tool and is not published. All paths in the documents are
relative to this directory. Paths that start with `installer/` are in
[Re-OWON/installer](https://github.com/Re-OWON/installer), where `installer/` is the top directory.

| directory | contents | result |
|---|---|---|
| `fpga/` | the FPGA design in Amaranth (`fpga/scope/`, one module per block; `fpga/restore/`, the restore image; `fpga/common/`, what both use) with its testbenches (`fpga/*/verify/`) | Verilog of the chip; start with `fpga/README.md` |
| `mcu/` | the MCU application, a Rust workspace (`no_std`, GD32F303) and the host-side screen renderer `mcu/host` | `cd mcu/fw && cargo build --release`; see `mcu/README.md` |
| `docs/` | user guide, developer information, what is known of the scope, glossary, licences | |
| `toolchain/` | the few tools that the builds above call | |
| `scripts/` | `check-no-vendor.sh`, a guard for commits; `check-docs-menu.py`, and `github_blocks.py`, used when the documentation pages are built | |
| `docs/mkdocs.yml`, `site_theme/` | settings and look of the documentation pages | `docs/` as web pages: https://re-owon.github.io/firmware/ |

To put the firmware on a scope, and to go back to the original one: [INSTALL.md](https://github.com/Re-OWON/installer/blob/HEAD/INSTALL.md).

Licence: GPL-3.0-or-later, the text is in [LICENSE](LICENSE).
The crates, fonts and tools of other projects that this tree uses: [docs/THIRD-PARTY.md](docs/THIRD-PARTY.md).

## Quick start

The steps for the FPGA; the commands and the table of fork addresses are in
`fpga/README.md` ("Quick start").

| step | what | from this tree today |
|---|---|---|
| 1 | tools: Python 3.13 or newer, iverilog and vvp (same directory; `nix-build toolchain/icarus/default.nix` builds those of the container), GNU `timeout` and `stdbuf`, the Amaranth fork of `toolchain/amaranth_pin.txt` (first: `emit.py` refuses any other), and for steps 3 (quick synthesis) to 5 forks of yosys, nextpnr and prjeagle | yes: `bash toolchain/ci/image_tools.sh TOOLS_DIR` fetches and builds all four forks at their pins; it needs nix |
| 2 | make the Verilog: `cd fpga && "$AMARANTH_PY" -m scope.emit chip build/emit` | yes |
| 3 | run the checks: `bash fpga/common/verify/emit_check.sh chip`, `bash fpga/*/verify/<block>/verify.sh` | yes; the quick-synthesis step of a block run needs a script of the build tools that is not in this tree and is skipped (the result line says `synth=not-run`) |
| 4 | chip data of the EG4X20 from your own copy of the vendor tool (Anlogic TD 5.0.3) | no: the script is not published |
| 5 | place and route: `PRJEAGLE_DB=DATA_DIR/eagle_20 sh toolchain/nextpnr_eg4/fork_chipdb.sh`, then `bash toolchain/ci/fpga_image.sh DATA_DIR` for the HDS307S board, `HDS_BOARD=hds2102_ls` before it for the HDS2102 board, `HDS_BOARD=hds2202_ls` for the HDS2202 board | yes, with the chip data of step 4 |

## Requirements

- MCU: the Rust nightly of `mcu/rust-toolchain.toml` with target `thumbv7em-none-eabihf` and component `rust-src`,
  Python 3 and git.
  `cargo` must be the one of rustup, which reads that file; the cargo of a Linux distribution has no such target.
  `toolchain/flash/stack_frames.sh` also needs the binutils for `arm-none-eabi` (`objdump`, `nm`, `readelf`) and gawk.
  `cd mcu && cargo check -p hds307s-fw` checks the firmware. The bootloader `mcu/boot` builds from this tree too
  (`cargo build --profile boot -p hds307s-boot`; its reset stub is `mcu/boot/src/reset_stub.S`; checked on a copy
  with only the published files).
- FPGA: the tools of step 1 above, and the Python packages of `fpga/requirements.txt`.

## Pull requests and releases

A pull request and a push to `main` are checked and publish nothing: no release and no documentation pages. To make a release:

1. Raise `version` in `mcu/Cargo.toml` (with `mcu/Cargo.lock`) in a pull request, and merge it.
2. On GitHub open Actions, choose the workflow Check and click Run workflow.
3. Keep the branch `main`, tick "Make a release of this version", leave the seeds empty, and click Run workflow.

If all checks pass, the run makes the release and starts the workflow Pages, which publishes the documentation with the files of the release.
A version that has a tag already is not released again. The installer page is published from its own repository.
To publish only the documentation again: Actions, Pages, Run workflow, branch `main`.

`.github/workflows/check.yml` runs the same jobs on a pull request, on the merge and for a release, in this order:

    tools -> scripts                                source checks
          -> firmware -> firmware-checks ---------+
          -> verilog -> sim, faults --------------+-> pack -> all-checks -> publish (release only)
                     -> image --------------------+

- `tools` names the container that holds every tool of the other jobs (`toolchain/ci/Containerfile`). It is built only if a
  pin or a build script of the tools changed; it holds no chip data.
  Its tag names these pins, not every byte: the Rust nightly, the packages of Ubuntu (apt) and the Python packages that the pinned
  ones bring along (pip) are those of the day it was built, and they stay until a pin changes. A container built on a PC can differ there.
- `firmware` builds the firmware and the bootloader, once for each board; `firmware-checks` has its size, its stack and the tests.
- `verilog` makes the Verilog from Amaranth, once; `sim` and `image` (synthesis, place and route, bitstream, timing checks) take it.
  `image` has a job for each board; those of the HDS2102 and the HDS2202 board make their Verilog themselves.
  It also makes the lists of the `sim` and `faults` jobs from the folders of `fpga/*/verify/`, so a new block needs no change of the workflow.
- `sim` simulates the design, every time. The long blocks have a job each; the short ones share the job `rest`.
- `faults` tests the testbenches: it plants faults in the design, and each has to be found. A testbench gets such a job only if its
  checks changed since the run that `fpga/common/verify/damages_passed.txt` names. If none changed, `faults` is skipped, and that counts as passed.
- `pack` builds the update file of each board, `reowon-<board>-update-<version>-<build id>.upp`, and fails if the firmware or the
  bootloader in one of them is not the one of `firmware`, which was checked. In a run for a release, `publish` then releases
  the update file and the ELF of the firmware for each board (`docs/developer/firmware-state.md`), `manifest.json`, and for each model with the board of the
  HDS307S `reowon-hds307s-starter_<model>-<version>-<build id>.upp`, the loader as an update file for the original firmware.

A pull request from a fork gets no `image` and no `pack`, since the chip data is private: its FPGA image is first built after
the merge. It cannot store a new container either: if it changes a pin of the tools, `tools` fails and says so, and a maintainer
pushes the change to a branch of this repository. GitHub does not try the files on an instrument and does not compare them with the original firmware.
On a PC: the `run:` lines of that file, one after the other, from this directory; the simulations alone are `bash fpga/common/verify/quick.sh`.

## What is missing

- The chip data of the EG4X20 and the script that makes it from your copy of the vendor tool.
- Data of the instrument: images, dumps and recordings. Host tests that read them (`mcu/testdata/TABLE.BIN`,
  the master record of the calibration, the recordings of the arbitrary-waveform generator, recorded vectors) build here and are ignored (`ignored, needs FILE, not published`).
  `reported.bin` is read by no test.

## Guard

`scripts/check-no-vendor.sh --staged` checks the index, `scripts/check-no-vendor.sh <revisions>` a range (`HEAD` = the
whole history), `--selftest` the guard itself. As a pre-push hook:

    printf '#!/bin/bash\nexec "$(git rev-parse --show-toplevel)/scripts/check-no-vendor.sh" --pre-push "$1"\n' > .git/hooks/pre-push && chmod +x .git/hooks/pre-push
