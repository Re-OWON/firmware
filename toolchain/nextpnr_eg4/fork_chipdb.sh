#!/bin/sh
# Make the chip database of a nextpnr binary of fork_build.sh from the chip data.
#   PRJEAGLE_DB=<eagle_20> sh toolchain/nextpnr_eg4/fork_chipdb.sh [TAG]    (cwd: the directory that holds toolchain/)
# TAG    = as for fork_build.sh; default: that of the default row of fpga/common/flow/forks.tsv
# Reads  toolchain/ext/nextpnr-eg4/snap/gen-fkTAG (generator and bbasm), snap/fkTAG.src, the chip data (toolchain/prjeagle_env.sh)
# Writes snap/db-fkTAG/ (new): chipdb-eg4x20.bin, eg4x20_meta.json and chipdb.src, the line that chk_chipdb.py reads; the same
#        facts as a second line of snap/fkTAG.src. The .bba between them has the sha1 that the fork's CMakeLists.txt pins, else FAIL.
# The log of the generator is only named, never printed: it may hold chip data, and the log of a workflow is public.
# Last line: FORK_CHIPDB DONE <dir> | FORK_CHIPDB FAIL (<reason>). Exit: 0 = DONE, 1 = FAIL, 2 = usage.
[ $# -le 1 ] || { sed -n '3p' "$0" >&2; exit 2; }
case ${1:-} in *[!a-z0-9]*) sed -n '3p' "$0" >&2; exit 2;; esac
fail() { echo "FORK_CHIPDB FAIL ($1)"; exit 1; }
if [ $# = 1 ]; then BIN=fk$1; else . fpga/common/flow/fork.sh; BIN=$(fork_get "$(fork_default)" bin) || fail "forks.tsv"; fi
SNAP=toolchain/ext/nextpnr-eg4/snap; GEN=$SNAP/gen-$BIN; DB=$SNAP/db-$BIN
[ -x "$GEN/bbasm" ] && [ -f "$SNAP/$BIN.src" ] || fail "no $GEN or $BIN.src: fork_build.sh makes them"
. toolchain/prjeagle_env.sh || fail "prjeagle"
PIN=$(sed -n 's/^set(HIMBAECHEL_EG4_CHIPDB_SHA1 "\([0-9a-f]*\)".*/\1/p' "$GEN/CMakeLists.txt" | head -1)
[ "${#PIN}" = 40 ] || fail "no sha1 of the .bba in $GEN/CMakeLists.txt"
src() { sed -n "1s/.* $1=\([^ ]*\).*/\1/p" "$SNAP/$BIN.src"; }
S1() { sha1sum < "$1" | cut -c1-40; }
mkdir "$DB" || fail "$DB exists: fresh paths only"
W=$(mktemp -d) || fail "mktemp"
# the arguments of the fork's CMakeLists.txt; the generator looks for himbaechel_dbgen in the source tree
PYTHONPATH=$GEN python3 "$GEN/gen/arch_gen.py" --db "$PRJEAGLE_DB" --prjeagle "$PRJEAGLE" --lutperm --expect-sha1 "$PIN" \
  --bba "$W/chipdb.bba" --meta "$DB/eg4x20_meta.json" > "$W/gen.log" 2>&1 || fail "generator, its log: $W/gen.log"
"$GEN/bbasm" --le "$W/chipdb.bba" "$DB/chipdb-eg4x20.bin" || fail "bbasm"
FACTS="bin-sha1=$(S1 "$DB/chipdb-eg4x20.bin") meta-sha1=$(S1 "$DB/eg4x20_meta.json") bba-sha1=$(S1 "$W/chipdb.bba") pin-sha1=$PIN"
FACTS="$FACTS prjeagle=$(git -C "$PRJEAGLE" rev-parse HEAD) eagle-db=$PRJEAGLE_DB built=$(date -u +%Y-%m-%dT%H:%MZ)"
rm -f "$W/chipdb.bba"
LINE="fork-chipdb fork-sha=$(src fork-sha) fork-version=$(src fork-version) $FACTS"
echo "$LINE" | tee "$DB/chipdb.src"
echo "$BIN chipdb: $DB/chipdb-eg4x20.bin $FACTS" >> "$SNAP/$BIN.src" || fail "$BIN.src"
python3 -I toolchain/nextpnr_eg4/chk_chipdb.py "$DB/eg4x20_meta.json" || fail "chk_chipdb"
echo "FORK_CHIPDB DONE $DB"
