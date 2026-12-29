# Fast Icarus Verilog

`iverilog` and `vvp` of [Icarus Verilog](https://github.com/steveicarus/iverilog) at commit eb2f75a2a, with a patch for the speed of `vvp`, link-time
optimization and a compiler profile. The tools container (`toolchain/ci/Containerfile`) has this build. A simulation gives the same result as with the plain one.

| file | contents |
|---|---|
| `default.nix` | the build; it names nixpkgs, the source and the profile by their checksums |
| `fast_cast.patch` | in `vvp/vthread.cc` every `dynamic_cast` becomes `fast_cast` of the new file `vvp/fast_cast.h`, which keeps the answers of `dynamic_cast` in a small table |
| `profile/vvp-pgo.tar`, `.sha256` | the profile (`.gcda` files of gcc) and its checksum |

## Build

    nix-build toolchain/icarus/default.nix -o icarus      # icarus/bin/iverilog, icarus/bin/vvp

It needs nix, and a processor with x86-64-v3 to build and to run. It works with the nix sandbox and without it, as in a container; the
Containerfile has the settings of nix for that case. `iverilog`, `ivl` and `vvp` have the same bytes both ways.
`vvp -V` names the build: `(eb2f75a2a+fast_cast+lto+pgo)`.

`--argstr variant plain` builds without the patch and the profile, `--argstr variant check` runs `dynamic_cast` beside every `fast_cast` and stops on a difference.

## Profile

It was recorded by the variant `profgen`, a `vvp` that counts its own branches, in two simulations of this tree: `fpga/verify/compose` and `fpga/verify/trigger`.
It fits only this source, patch and compiler: with another one the build stops.

## Licence

`vvp/vthread.cc` is Copyright (c) 2001-2026 Stephen Williams, GNU General Public License, version 2 or (at your option) any later version. The patch has the same licence.
