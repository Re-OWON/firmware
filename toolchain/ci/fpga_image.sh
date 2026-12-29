#!/bin/bash
# Builds the FPGA image from the sources of this tree by the recipe toolchain/package/image.pin.
#   [SEED=<n>] bash toolchain/ci/fpga_image.sh DATA_DIR    (cwd hds307s/ of a fresh clone: no fpga/build yet)
# Reads  image.pin (SEED replaces its seed) and DATA_DIR, the extracted chip data: eagle_20/ (the database of prjeagle_env.sh),
#        chipdata/ (the delay tables of eg4_timing.py), SHA256SUMS of both (its own sha256 has to be
#        chipdata of image.pin), PRJEAGLE_TAG (the prjeagle that made them, must be the pinned one).
#        Tools: toolchain/ext/yosys-<tag>, toolchain/ext/nextpnr-eg4, $PRJEAGLE, $AMARANTH_PY.
# HDS_VERILOG (environment): the Verilog that fpga/hds307s/emit_store.py made of these sources; pnr.sh then makes none.
# Checks what pnr.sh checks, then image_gates of toolchain/package/image_gates.sh.
# Writes fpga/build/image_gates (their records), fpga/build/pnr, the image and its stamp.txt in runs/s7pnr_s<seed>/ there (log: fpga/build/fpga_image.log).
# Last line: VERDICT fpga_image BUILT <sha256 of fpga.bin> | FAIL <step: pin, data, tables, verilog, build, checks>.
# Exit: 0 = BUILT, 1 = FAIL, 2 = usage.
set -u
PIN=toolchain/package/image.pin
pin() { sed -n "s/^$1=//p" $PIN | head -1; }
verdict() {
  [ "$1" = BUILT ] && { echo "VERDICT fpga_image $*"; exit 0; }
  # on GitHub the log of a job needs a login, an error note on the run does not: the lines of the log that name the failed check,
  # and its last lines (a program that was killed names no check)
  [ -z "${GITHUB_ACTIONS:-}" ] || echo "::error title=FPGA image::$*, rc ${rc:-none} $({ grep -hE '^(PNR .*(FAILED|refused)|PKG (FAIL|VOID)|FAIL|ERROR)' \
    fpga/build/fpga_image.log fpga/build/image_gates.log | head -n 12; echo 'last lines:'; tail -q -n 6 fpga/build/fpga_image.log fpga/build/image_gates.log; } 2>/dev/null \
    | cut -c1-200 | sed 's/%/%25/g; s/$/%0A/' | tr -d '\n\r')"
  echo "VERDICT fpga_image $*"; exit 1
}
usage() { sed -n '3s/^# *//p' "$0" >&2; exit 2; }

data_ok() {   # $1 = DATA_DIR: the data that image.pin names, made by the pinned prjeagle, every file there with its listed sum
  local f want have
  want=$(head -n 1 toolchain/prjeagle_pin.txt); have=$(head -n 1 "$1/PRJEAGLE_TAG")
  [ -n "$have" ] && [ "$have" = "$want" ] || { echo "chip data of prjeagle '$have', pinned $want"; return 1; }
  want=$(pin chipdata); have=$(sha256sum < "$1/SHA256SUMS" | cut -d' ' -f1)
  [ "$have" = "$want" ] || { echo "SHA256SUMS of the chip data has sha256 $have, $PIN names '$want'"; return 1; }
  (cd "$1" && sha256sum --quiet -c SHA256SUMS) || return 1
  for f in eagle_20/arch.txt eagle_20/meta.json eagle_20/tilegrid.json \
      chipdata/eg4_timinglib.json chipdata/eg4_delays.json chipdata/eg4_preload.json; do
    grep -Eq " [ *]?(\./)?$f\$" "$1/SHA256SUMS" || { echo "$f is not in $1/SHA256SUMS"; return 1; }
  done
}

case ${1:-} in ''|-*) usage ;; esac
[ $# = 1 ] || usage
[ -f $PIN ] || { echo "no $PIN (cwd hds307s/)"; verdict FAIL pin; }
SEED=${SEED:-$(pin seed)}
case $SEED in ''|*[!0-9]*) echo "seed '$SEED' is not a number"; verdict FAIL pin ;; esac

DATA=$(cd "$1" && pwd) || verdict FAIL data
export CHIPDATA_DIR=$DATA/chipdata PRJEAGLE_DB=$DATA/eagle_20
data_ok "$DATA" || verdict FAIL data
(. toolchain/prjeagle_env.sh && . toolchain/timing_tables.sh) || verdict FAIL tables

[ -z "${HDS_VERILOG:-}" ] || python3 -I fpga/hds307s/emit_store.py check "$HDS_VERILOG" || verdict FAIL verilog
mkdir -p fpga/build || verdict FAIL build
rc=0
PNR_NO_STOCK_REF=1 HDS_BUILD=$(pin build) HDS_IMAGE=$(pin image_kind) \
  bash fpga/verify/chip/pnr.sh "$SEED" > fpga/build/fpga_image.log 2>&1 || rc=$?
echo "seed $SEED: pnr.sh rc $rc"; grep 'PNR .*\(FAILED\|refused\)' fpga/build/fpga_image.log
RUN=fpga/build/pnr/runs/s7pnr_s$SEED
[ -s "$RUN/fpga.bin" ] || verdict FAIL build
[ $rc = 0 ] && [ "$(cat "$RUN/pnr_verdict.txt")" = PASS ] || verdict FAIL checks
. toolchain/prjeagle_env.sh || verdict FAIL tables
. fpga/verify/chip/fork.sh; . toolchain/package/image_gates.sh
G=fpga/build/image_gates; mkdir "$G" || verdict FAIL checks
rc=0; image_gates "$RUN" "$G" "toolchain/ext/nextpnr-eg4/snap/$(fork_get "$(fork_default)" dbn)/eg4x20_meta.json" "$(pin image_kind)" \
  > fpga/build/image_gates.log 2>&1 || rc=$?
cat fpga/build/image_gates.log; [ $rc = 0 ] || verdict FAIL checks
verdict BUILT "$(sha256sum < "$RUN/fpga.bin" | cut -d' ' -f1)"
