#!/usr/bin/env bash
# Did the checks of a block change since all its damages were caught? No simulation, writes nothing.
# Run from the directory that holds fpga/ and toolchain/:
#   bash fpga/verify/checks.sh [BLOCK...]      default: every block with a damages.tsv
# One line per block: `CHECKS <block> <hash> same <run>` if damages_passed.txt has this block with
# this hash, else `CHECKS <block> <hash> changed`. Exit 2 = a BLOCK without a damages.tsv.
# The hash covers the names and the contents of: the shared scripts, the files of the block's folder
# without its README, and those of the folders of fpga/verify that its verify.sh takes files from.
# Not in it: the design. A change there runs the undamaged simulations, which run always.
set -euo pipefail
export LC_ALL=C
SHARED="lib.sh ivl.sh damage.sh damage.py signs.py"
cd fpga/verify

# files BLOCK: the files that the hash covers
files() {
  local dir
  printf '%s\n' $SHARED
  # most scripts of chip/ belong to place and route: they are no checks of the damages
  if [ "$1" = chip ]; then ls chip/tb_chip.v chip/*.vh chip/checks.tsv chip/damages.tsv chip/verify.sh chip/mk_*.py; fi
  for dir in $({ [ "$1" = chip ] || echo "$1"; grep -v '^ *#' "$1/verify.sh" | grep -o 'verify/[a-z_0-9]*/' | cut -d/ -f2; } | sort -u); do
    [ "$dir" = chip ] || find "$dir" -maxdepth 1 -type f ! -name '*.md'
  done
}

[ $# -gt 0 ] || { set -- */damages.tsv; set -- "${@%/damages.tsv}"; }
for block in "$@"; do
  [ -f "$block/damages.tsv" ] || { echo "checks.sh: '$block' has no fpga/verify/<block>/damages.tsv" >&2; exit 2; }
  hash=$(files "$block" | sort -u | xargs sha256sum | sha256sum | cut -c1-12)
  run=$(awk -v b="$block" -v h="$hash" '$1 == b && $2 == h && NF > 2 { $1 = $2 = ""; print substr($0, 3); exit }' damages_passed.txt)
  echo "CHECKS $block $hash ${run:+same }${run:-changed}"
done
