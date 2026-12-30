#!/bin/bash
# Code gate: the machine part of the coding guidelines. Text checks, host only, no build.
# Usage: code_gate [--full | --only CHECK | --write-sizes | --write-edges |
#        --selftest | -h]
# Exit 0 = pass, 1 = a check failed, 2 = unknown argument, 97 = --full or --selftest on a machine
# that is not the build host named in the local settings. In the published tree a check whose
# tool or data is not published (manual, style without a base) prints `CHECK name: NOT RUN (why)`:
# not passed, not failed.
# A finding on form only (style, fmt, a script line over 160 columns, the clippy lints on the
# layout of a doc comment) is no failure: it is printed and counted in `STYLE n findings`.
# The checks of the default run:
#   sizes      function over 100 lines or 7 parameters, file over 800 lines, script line over
#              160 columns: not above its row in sizes.tsv plus the slack; Rust and Python
#   edges      every path dependency between mcu/ crates is a row of crate_edges.tsv
#   paths      a #[path] that leaves its crate outside test code is the one listed
#   inputs     the bootloader image reads project source only: no included binary, no #[path
#              (mcu/boot/src, mcu/drivers/src), no build script in drivers
#   allow      an `allow(` attribute only in the exempt test files, not above its listed count
#   names      no `#[test]` function of mcu/ and installer/ramloader/ (where the tree has it, as
#              below) has a name that starts with a step id (d1, f1, m1, t1, uib1, s1_); other
#              functions are not judged (t0, f2_limit_hz)
#   coding     every path named in CODING.md exists (an INFO line while the file is missing)
#   style      comment classes (N1, N2, N3, N5 of the page) of mcu/, installer/ramloader/, fpga/
#              and the exported tool scripts. Rust and assembly: no hit; Python, docstrings too: no
#              original device, past, item id, commit hash; both: no module header over 8 lines. The
#              other classes and files, and all in the published tree: no file above its count at
#              the branch point (GATE_BASE, default master)
#   structure  fpga/common/verify/structure_check: no `*` between signals, no long `elaborate`,
#              a README row per module, ClockDomain / Instance / synchroniser /
#              register address only where allowed, imports and text reads between the
#              packages only in the allowed direction
#   arch       mcu_arch with --no-elf (check 6 reads the release ELF and runs after the fw build)
#   manual     manual_cover: every label of mcu/ui/src is in work/manual/v3-additions.md
#              (or an INTERNAL entry of the tool)
# Options:
#   --full          the default run, then regdoc (the tables of docs/developer/46-register-map.md are the
#                   ones the register map generator writes), fmt (`cargo fmt --check`), clippy (any
#                   warning fails but the ones on doc-comment layout): workspace host target with
#                   tests, thumb target of fw and boot, mcu/host and ramloader; and rescue-set
#                   (`cargo check` of the fw with --no-default-features and the host tests of
#                   console so); needs the Rust toolchain and built targets
#   --only CHECK    run one check
#   --write-sizes   take the numbers of the tree again into sizes.tsv (after a refactor)
#   --write-edges   take the crate edges again into crate_edges.tsv (with the README table)
#   --selftest      one damaged copy per check must exit 1 (form: 0 and STYLE); prints n/n
set -u
case "$*" in --full | --selftest)
  python3 -I "$(dirname "$0")/../bitstream/heavy_guard.py" "code_gate.sh $1" "wt -- sh toolchain/check/code_gate.sh $1" || exit 97 ;;
esac
exec python3 -I "$(dirname "$0")/code_gate.py" "$@"
