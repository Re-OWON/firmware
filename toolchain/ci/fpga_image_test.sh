#!/bin/bash
# Test of the chip data check of toolchain/ci/fpga_image.sh, with made-up data in a made-up tree; nothing is built.
# The fault it catches: a release image made with delay tables that no commit names, whose timing check then proves nothing on the instrument.
# usage: bash toolchain/ci/fpga_image_test.sh      (no argument, any current directory; writes to a fresh temporary directory only)
# Last line: VERDICT fpga_image_test PASS|FAIL. Exit: 0 = PASS, 1 = FAIL, 2 = usage.
[ $# = 0 ] || { sed -n 4p "$0" >&2; exit 2; }
SCRIPT=$(dirname "$(readlink -f "$0")")/fpga_image.sh
D=$(mktemp -d) || exit 1; bad=0
mkdir -p "$D/tree/toolchain/package" "$D/data/eagle_20" "$D/data/chipdata"
cd "$D/data" || exit 1
echo v0 | tee PRJEAGLE_TAG > "$D/tree/toolchain/prjeagle_pin.txt"
FILES="eagle_20/arch.txt eagle_20/meta.json eagle_20/tilegrid.json chipdata/eg4_timinglib.json chipdata/eg4_delays.json chipdata/eg4_preload.json"
for f in $FILES; do echo "made up: $f" > "$f"; done
sums() { sha256sum $FILES > SHA256SUMS; }
sums
printf 'image_kind=product\nbuild=0000\nseed=1\nchipdata=%s\n' "$(sha256sum < SHA256SUMS | cut -d' ' -f1)" > "$D/tree/toolchain/package/image.pin"
check() {   # <what> <last line> <output has>
  local out; out=$(cd "$D/tree" && bash "$SCRIPT" "$D/data" 2>&1)
  if [ "${out##*$'\n'}" = "$2" ] && [[ $out == *"$3"* ]]; then echo "ok   $1"; else echo "BAD  $1: $out"; bad=1; fi
}
# the tree has no prjeagle_env.sh, so data that is taken ends at the step after it
check "the pinned data is taken" "VERDICT fpga_image FAIL tables" ""
echo "another delay" >> chipdata/eg4_delays.json
check "a file that is not the listed one" "VERDICT fpga_image FAIL data" "chipdata/eg4_delays.json"
sums
check "other data with fitting sums" "VERDICT fpga_image FAIL data" "toolchain/package/image.pin names"
[ $bad = 0 ] && echo "VERDICT fpga_image_test PASS" || echo "VERDICT fpga_image_test FAIL"
exit $bad
