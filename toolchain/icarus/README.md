# Pinned fast Icarus Verilog

`vvp` of Icarus main eb2f75a2a with `dynamic_cast` replaced by a vtable-keyed cache (`fast_cast.h`) in `vvp/vthread.cc`,
built with LTO and PGO. Everything is pinned: nixpkgs (tarball hash), the iverilog rev (source hash), the profile (file + sha256).

| file | role |
|---|---|
| `default.nix` | `nix-build default.nix --argstr variant fast\|plain\|check` (`profgen` is for `make_profile.sh`) |
| `fast_cast.h` | the cache; `-DFAST_CAST_CHECK` (variant `check`) also runs `dynamic_cast` and aborts on a difference |
| `fast_cast.patch` | made by `make_patch.sh SRC_DIR` from the pristine tree: new `vvp/fast_cast.h`, 96 lines of `vthread.cc` |
| `cast_audit.txt` | every replaced cast: types, subclass / cross cast, result |
| `profile/vvp-pgo.tar`, `.sha256` | the PGO profile (the `.gcda` files); `default.nix` refuses a file whose sha256 differs |
| `make_profile.sh` | makes the profile again (instrumented build, two training benches, one vvp at a time) |
| `bench.sh` | one bench through one iverilog + vvp, user CPU seconds, pinned to one thread |

Variants: `plain` = upstream main, same flags (`-O2 -march=x86-64-v3 -flto`), no patch, no profile. `check` = patched, no profile.
`fast` = patched, profile used. `vvp -V` names the variant, e.g. `(eb2f75a2a+fast_cast+lto+pgo)`.
A profile belongs to rev + patch + compiler: change one, run `make_profile.sh` again (a stale profile fails the build).
