# Third-party components

What this tree uses from other projects: the Rust crates that are linked into the firmware (`mcu/fw`) and the bootloader
(`mcu/boot`), the crates that only run at build time, what the host-side tools of the export bring in, and the one Python
package of the FPGA flow. Licence texts are not copied here; each crate carries its own in its source package at the address
given. The sources of this tree itself are
GPL-3.0-or-later.

The lists were taken from `cargo tree -e normal --target thumbv7em-none-eabihf --offline` (one run for `hds307s-fw`, one for
`hds307s-boot`; the version lines are those of `mcu/Cargo.lock`) and for the host tools from `cargo tree -e normal,build`
in `mcu/host`. A licence column is the `license` field of the crate's own manifest; "A OR B" = the user picks one.

## Linked into the firmware or the bootloader

| crate | version | licence | source | used in |
|---|---|---|---|---|
| az | 1.2.1 | MIT OR Apache-2.0 | https://gitlab.com/tspiteri/az | firmware |
| bare-metal | 0.2.5 | MIT OR Apache-2.0 | https://github.com/japaric/bare-metal | firmware and bootloader |
| bare-metal | 1.0.0 | MIT OR Apache-2.0 | https://github.com/rust-embedded/bare-metal | firmware and bootloader |
| bitfield | 0.13.2 | MIT OR Apache-2.0 | https://github.com/dzamlo/rust-bitfield | firmware and bootloader |
| byteorder | 1.5.1 | Unlicense OR MIT | https://github.com/BurntSushi/byteorder | firmware |
| cortex-m | 0.7.10 | MIT OR Apache-2.0 | https://github.com/rust-embedded/cortex-m | firmware and bootloader |
| cortex-m-rt | 0.7.7 | MIT OR Apache-2.0 | https://github.com/rust-embedded/cortex-m | firmware |
| critical-section | 1.2.0 | MIT OR Apache-2.0 | https://github.com/rust-embedded/critical-section | firmware and bootloader |
| embedded-graphics | 0.8.2 | MIT OR Apache-2.0 | https://github.com/embedded-graphics/embedded-graphics | firmware |
| embedded-graphics-core | 0.4.1 | MIT OR Apache-2.0 | https://github.com/embedded-graphics/embedded-graphics | firmware |
| embedded-hal | 0.2.7 | MIT OR Apache-2.0 | https://github.com/rust-embedded/embedded-hal | firmware and bootloader |
| embedded-hal | 1.0.0 | MIT OR Apache-2.0 | https://github.com/rust-embedded/embedded-hal | firmware and bootloader |
| embedded-io | 0.6.1 | MIT OR Apache-2.0 | https://github.com/rust-embedded/embedded-hal | firmware |
| float-cmp | 0.9.0 | MIT | https://github.com/mikedilger/float-cmp | firmware |
| gd32f3 | 0.1.0-alpha.1 | MIT OR Apache-2.0 | https://github.com/gd32-rs/gd32-rs | firmware and bootloader |
| hash32 | 0.3.1 | MIT OR Apache-2.0 | https://github.com/japaric/hash32 | firmware |
| heapless | 0.9.4 | MIT OR Apache-2.0 | https://github.com/rust-embedded/heapless | firmware |
| libm | 0.2.16 | MIT | https://github.com/rust-lang/compiler-builtins | firmware and bootloader |
| micromath | 2.2.0 | Apache-2.0 OR MIT | https://github.com/tarcieri/micromath | firmware |
| nb | 0.1.3 | MIT OR Apache-2.0 | https://github.com/rust-embedded/nb | firmware and bootloader |
| nb | 1.1.0 | MIT OR Apache-2.0 | https://github.com/rust-embedded/nb | firmware and bootloader |
| num-traits | 0.2.19 | MIT OR Apache-2.0 | https://github.com/rust-num/num-traits | firmware |
| num_enum | 0.6.1 | BSD-3-Clause OR MIT OR Apache-2.0 | https://github.com/illicitonion/num_enum | firmware |
| portable-atomic | 1.15.0 | Apache-2.0 OR MIT | https://github.com/taiki-e/portable-atomic | firmware |
| stable_deref_trait | 1.2.1 | MIT OR Apache-2.0 | https://github.com/storyyeller/stable_deref_trait | firmware |
| usbd-serial | 0.2.2 | MIT | https://github.com/mvirkkunen/usbd-serial | firmware |
| vcell | 0.1.3 | MIT OR Apache-2.0 | https://github.com/japaric/vcell | firmware and bootloader |
| void | 1.0.2 | MIT | https://github.com/reem/rust-void.git | firmware and bootloader |
| volatile-register | 0.2.2 | MIT OR Apache-2.0 | https://github.com/rust-embedded/volatile-register | firmware and bootloader |

`usb-device` 0.3.3 is a vendored copy in `mcu/vendor/usb-device/` (its own `LICENSE` file is there; licence MIT; source
https://github.com/rust-embedded-community/usb-device); it is linked into the firmware only.

## Build time only (procedural macros and their parsers; not part of the images)

| crate | version | licence | source | used in |
|---|---|---|---|---|
| cortex-m-macros | 0.7.8 | MIT OR Apache-2.0 | https://github.com/rust-embedded/cortex-m | firmware and bootloader |
| cortex-m-rt-macros | 0.7.7 | MIT OR Apache-2.0 | https://github.com/rust-embedded/cortex-m | firmware |
| num_enum_derive | 0.6.1 | BSD-3-Clause OR MIT OR Apache-2.0 | https://github.com/illicitonion/num_enum | firmware |
| proc-macro2 | 1.0.107 | MIT OR Apache-2.0 | https://github.com/dtolnay/proc-macro2 | firmware and bootloader |
| quote | 1.0.47 | MIT OR Apache-2.0 | https://github.com/dtolnay/quote | firmware and bootloader |
| syn | 2.0.119 | MIT OR Apache-2.0 | https://github.com/dtolnay/syn | firmware and bootloader |
| syn | 3.0.10 | MIT OR Apache-2.0 | https://github.com/dtolnay/syn | firmware |
| unicode-ident | 1.0.27 | (MIT OR Apache-2.0) AND Unicode-3.0 | https://github.com/dtolnay/unicode-ident | firmware and bootloader |

## Host tools of the export (`mcu/host`, the screen renderer; not part of the images)

Crates that `mcu/host` uses besides those listed above.

| crate | version | licence | source | used in |
|---|---|---|---|---|
| adler2 | 2.0.1 | 0BSD OR MIT OR Apache-2.0 | https://github.com/oyvindln/adler2 | host tools |
| autocfg | 1.5.1 | Apache-2.0 OR MIT | https://github.com/cuviper/autocfg | host tools |
| bitflags | 2.13.2 | MIT OR Apache-2.0 | https://github.com/bitflags/bitflags | host tools |
| cfg-if | 1.0.5 | MIT OR Apache-2.0 | https://github.com/rust-lang/cfg-if | host tools |
| crc32fast | 1.5.6 | MIT OR Apache-2.0 | https://github.com/srijs/rust-crc32fast | host tools |
| fdeflate | 0.3.7 | MIT OR Apache-2.0 | https://github.com/image-rs/fdeflate | host tools |
| flate2 | 1.1.11 | MIT OR Apache-2.0 | https://github.com/rust-lang/flate2-rs | host tools |
| miniz_oxide | 0.8.9 | MIT OR Zlib OR Apache-2.0 | https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide | host tools |
| miniz_oxide | 0.9.1 | MIT OR Zlib OR Apache-2.0 | https://github.com/Frommi/miniz_oxide/tree/master/miniz_oxide | host tools |
| png | 0.18.1 | MIT OR Apache-2.0 | https://github.com/image-rs/image-png | host tools |
| simd-adler32 | 0.3.10 | MIT | https://github.com/mcountryman/simd-adler32 | host tools |

## Fonts

The three faces of the user interface (`mcu/ui/faces/`, `FACE_S`, `FACE_M`, `FACE_XL`) are drawn in this project from metric
numbers only; no font file and no font of another project is part of this tree. The text and number drawing of the
firmware is our own (`mcu/ui/src/face.rs`, the tables of `face_tables.rs` are generated from the glyph files by `fontgen.py`).

## FPGA part and the Python flow

- Amaranth HDL, BSD-2-Clause, https://github.com/amaranth-lang/amaranth: the FPGA design (`fpga/hds307s/`) is written in it.
  The tree pins a fork with two small fixes, https://github.com/Re-OWON/amaranth (`toolchain/amaranth_pin.txt`; the difference
  to upstream is `toolchain/amaranth-fork.patch`). Amaranth is a tool of the build: nothing of it is in the FPGA image except
  what the converted Verilog expresses.
- The simulation models of the FPGA primitives (`toolchain/sim/eg4_prims.v`, `eg4_logic_sim.v`) are our own work.
- `toolchain/nextpnr_eg4/eg4_cells_bb.v`, the list of the FPGA primitives and their pins, is the list of the
  Anlogic part (`eagle_bb`) of [Yosys](https://github.com/YosysHQ/yosys) 0.67 with two pins added. Its licence (ISC):

  > Copyright (C) 2012 - 2026  Claire Xenia Wolf <claire@yosyshq.com>
  >
  > Permission to use, copy, modify, and/or distribute this software for any purpose with or without fee is hereby
  > granted, provided that the above copyright notice and this permission notice appear in all copies.
  >
  > THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES WITH REGARD TO THIS SOFTWARE INCLUDING
  > ALL IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR ANY SPECIAL,
  > DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
  > WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF OR IN CONNECTION WITH THE
  > USE OR PERFORMANCE OF THIS SOFTWARE.
- `toolchain/icarus/fast_cast.patch` changes `vvp/vthread.cc` of [Icarus Verilog](https://github.com/steveicarus/iverilog)
  (Copyright (c) 2001-2026 Stephen Williams, GPL-2.0-or-later) and has the same licence. The build of the simulator fetches the
  source; nothing of it is in the firmware or the FPGA image.
- No FPGA vendor file, IP core or netlist is part of this tree.
- Other Python in the export uses the standard library only (except the menu check of the documentation pages, below), and the
  Verilog simulator and the synthesis tools of
  `fpga/README.md` are programs the reader installs; none is included.

## Documentation pages

Zensical, MIT, https://github.com/zensical/zensical, makes web pages of `docs/`; `docs/requirements-docs.txt` names it and the packages
it needs, each at one version. Nothing of it is in the firmware. Its templates, style sheets and scripts go into the pages;
their licence texts are in `site_theme/licenses.txt`, which is published with the pages.
