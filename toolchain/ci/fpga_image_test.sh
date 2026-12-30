#!/bin/bash
# Test of the recipe and of the chip data check of toolchain/ci/fpga_image.sh, with made-up data in a made-up tree and a made-up pnr.sh.
# The faults it catches: a release image made with delay tables that no commit names, whose timing check then proves nothing on the
# instrument; an image of one board built with the build word, the seed or the nextpnr of another board, or with a chip
# database that nobody made for that nextpnr.
# usage: bash toolchain/ci/fpga_image_test.sh      (no argument, any current directory; writes to a fresh temporary directory only)
# Last line: VERDICT fpga_image_test PASS|FAIL. Exit: 0 = PASS, 1 = FAIL, 2 = usage.
[ $# = 0 ] || { sed -n 6p "$0" >&2; exit 2; }
SCRIPT=$(dirname "$(readlink -f "$0")")/fpga_image.sh
D=$(mktemp -d) || exit 1; bad=0
mkdir -p "$D/tree/toolchain/package" "$D/data/eagle_20" "$D/data/chipdata"
cd "$D/data" || exit 1
echo v0 | tee PRJEAGLE_TAG > "$D/tree/toolchain/prjeagle_pin.txt"
FILES="eagle_20/arch.txt eagle_20/meta.json eagle_20/tilegrid.json chipdata/eg4_timinglib.json chipdata/eg4_delays.json chipdata/eg4_preload.json"
for f in $FILES; do echo "made up: $f" > "$f"; done
sums() { sha256sum $FILES > SHA256SUMS; }
sums
printf '%s\n' "chipdata=$(sha256sum < SHA256SUMS | cut -d' ' -f1)" image_kind=product build=0000 seed=1 \
  hds2102_ls.image_kind=product hds2102_ls.build=1111 hds2102_ls.seed=2 hds2102_ls.nextpnr=other half.build=2222 half.image_kind=product > "$D/tree/toolchain/package/image.pin"
check() {   # <what> <last line> <output has> [NAME=VALUE of the environment ..]
  local out; out=$(cd "$D/tree" && env -u HDS_BOARD -u SEED -u HDS_VERILOG "${@:4}" bash "$SCRIPT" "$D/data" 2>&1)
  if [ "${out##*$'\n'}" = "$2" ] && [[ $out == *"$3"* ]]; then echo "ok   $1"; else echo "BAD  $1: $out"; bad=1; fi
}
# the tree has no prjeagle_env.sh, so data that is taken ends at the step after it
check "the pinned data is taken" "VERDICT fpga_image FAIL tables" ""
echo "another delay" >> chipdata/eg4_delays.json
check "a file that is not the listed one" "VERDICT fpga_image FAIL data" "chipdata/eg4_delays.json"
sums
check "other data with fitting sums" "VERDICT fpga_image FAIL data" "toolchain/package/image.pin names"
PIN_FAIL="VERDICT fpga_image FAIL pin"
check "a board without a recipe" "$PIN_FAIL" "no whole recipe for the board hds9999" HDS_BOARD=hds9999
check "a given seed is no recipe" "$PIN_FAIL" "no whole recipe for the board half" HDS_BOARD=half SEED=3
# from here the tree has what comes before the build, and a pnr.sh that names what it was called with and makes no image
T=$D/tree; mkdir -p "$T/fpga/common/flow"
: > "$T/toolchain/prjeagle_env.sh"; : > "$T/toolchain/timing_tables.sh"
cp "$(dirname "$SCRIPT")/../../fpga/common/flow/fork.sh" "$T/fpga/common/flow/"
printf 'fork\tdbn\tbin\tdefault\nusual\tdb-fkusual\tfkusual\t1\nother\tdb-fkother\tfkother\t0\n' > "$T/fpga/common/flow/forks.tsv"
SNAP=$T/toolchain/ext/nextpnr-eg4/snap; mkdir -p "$SNAP/db-fkusual" "$T/toolchain/nextpnr_eg4"
# as the real one: it takes the TAG of the binary, writes snap/db-fkTAG and refuses one that is there
cat > "$T/toolchain/nextpnr_eg4/fork_chipdb.sh" <<'S'
[ "$1" != broken ] && mkdir "toolchain/ext/nextpnr-eg4/snap/db-fk$1" && echo "FORK_CHIPDB DONE $1" || { echo "FORK_CHIPDB FAIL ($1)"; exit 1; }
S
echo 'echo "PNR FAILED $HDS_BOARD $HDS_IMAGE $HDS_BUILD $PNR_FORK $*"; exit 1' > "$T/fpga/common/flow/pnr.sh"
cd "$D/data" || exit 1; printf 'made up: chipdata/eg4_delays.json\n' > chipdata/eg4_delays.json; sums
check "the board without HDS_BOARD" "VERDICT fpga_image FAIL build" "PNR FAILED hds307s product 0000 usual 1"
check "the same board by its name" "VERDICT fpga_image FAIL build" "PNR FAILED hds307s product 0000 usual 1" HDS_BOARD=hds307s
check "the other board" "VERDICT fpga_image FAIL build" "PNR FAILED hds2102_ls product 1111 other 2" HDS_BOARD=hds2102_ls
check "the other board with a given seed" "VERDICT fpga_image FAIL build" "PNR FAILED hds2102_ls product 1111 other 5" HDS_BOARD=hds2102_ls SEED=5
# the chip database of the nextpnr that the recipe names: made from the chip data where it is not there
[ -d "$SNAP/db-fkother" ] && echo "ok   the chip database is made" || { echo "BAD  no chip database for the nextpnr of the other board"; bad=1; }
sed -i 's/fkother/fkbroken/g' "$T/fpga/common/flow/forks.tsv"
check "no chip database" "VERDICT fpga_image FAIL chipdb" "FORK_CHIPDB FAIL (broken)" HDS_BOARD=hds2102_ls
[ $bad = 0 ] && echo "VERDICT fpga_image_test PASS" || echo "VERDICT fpga_image_test FAIL"
exit $bad
