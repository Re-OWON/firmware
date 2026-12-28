#!/bin/bash
# Register-stimulus replay (cwd = the tree root): builds the cosim model of the current top (cosim/build.sh) and
# replays MCU register write lists on it (replay.py), all lists in parallel. Last line:
# VERDICT v3stim PASS|FAIL lists=<ok>/<n> top=<sha> truth=<p>/<n>|none selftest=PASS|FAIL|none (truth.py rows on the replayed
# pickles + truth_selftest.py, both run here; PASS = every list conserved, truth PASS, selftest PASS, and the one top of the
# pickles = the top.v of this build). Exit 0 only for PASS.
#   bash fpga/verify/v3stim/run.sh
# fpga/verify/v3stim/v3/*.lst = the lists the MCU host test writes (mcu/fpgamap/src/tests.rs v3stim_lists; it fails
#   when a checked-in list is stale) -> fpga/build/v3stim/v3/<name>.pkl.
set -e -o pipefail
D=fpga/verify/v3stim/v3
# GF_PREFLIGHT=1 (the compile-only preflight of the build tools): emit the top + the Verilator tie copy, byte-compile the Python,
# check the lists exist; no Verilator build (it would write the shared model directory), no replay
if [ -n "${GF_PREFLIGHT:-}" ]; then
  mkdir -p fpga/build/top; (cd fpga && "${AMARANTH_PY:?set AMARANTH_PY to the Python that has Amaranth}" -m hds307s.emit top $PWD/../fpga/build/top)
  python3 fpga/verify/cosim/vl_tie.py fpga/build/top/top.v fpga/build/top/top_vl.v
  python3 -m py_compile fpga/verify/v3stim/replay.py fpga/verify/v3stim/truth.py fpga/verify/v3stim/truth_fit.py fpga/verify/v3stim/truth_ramp.py \
    fpga/verify/v3stim/truth_selftest.py fpga/verify/v3stim/truth_deep_cases.py fpga/verify/v3stim/truth_guard_cases.py \
    fpga/verify/v3stim/truth_text.py \
    fpga/verify/cosim/vl_tie.py
  ls $D/*.lst > /dev/null
  echo "VERDICT v3stim PREFLIGHT lists=$(ls $D/*.lst | wc -l)"; exit 0
fi
# the model form line (default | plain | custom, libkey.sh) and the last two lines of the build
bash fpga/verify/cosim/build.sh 2>&1 | awk '/^model form:/ { print } { a = b; b = $0 } END { print a; print b }'
export LD_LIBRARY_PATH=$(dirname $(g++ -print-file-name=libstdc++.so.6))
SHA=$(sha256sum fpga/build/top/top.v | cut -c1-16); export S7TOP_LIB=$PWD/toolchain/ext/cosim/libcosim_s7top_$(bash fpga/verify/cosim/libkey.sh).so
O=fpga/build/v3stim/v3; mkdir -p $O
PY="python3.withPackages(ps: [ps.unicorn ps.numpy])"
OK=0; N=0
# lists in parallel (each may simulate up to the 1.5 s READY bound), from one nix-shell; judged after all finished
export D O
nix-shell -p "$PY" --run '
for L in $D/*.lst; do
  B=$(basename $L .lst); python3 fpga/verify/v3stim/replay.py $L $O/$B.pkl > $O/$B.log 2>&1 &
done
wait'
for L in $D/*.lst; do
  B=$(basename $L .lst); N=$((N + 1))
  C=$(tail -1 $O/$B.log); echo "$B: $C"
  # conservation: every write replayed, every sample popped, every DAC sample read (S ops), no BAD take
  echo "$C" | grep -qE '^replayed ([0-9]+)/\1 writes, popped ([0-9]+)/\2 samples, sampled ([0-9]+)/\3 dac' && ! grep -q '^BAD' $O/$B.log && OK=$((OK + 1))
done
# truth rows (truth.py: the stimulus ramp itself, not a stock stream) on the pickles and the judge's own selftest, in
# the replay's Python env (the pickles hold its objects); logs $O/truth.log, $O/truth_selftest.log
TR=$(nix-shell -p "$PY" --run "python3 -I fpga/verify/v3stim/truth.py $O" 2>&1 | tee $O/truth.log | grep '^VERDICT v3stim-truth ' | tail -1) || true
TS=$(nix-shell -p "$PY" --run "python3 -I fpga/verify/v3stim/truth_selftest.py" 2>&1 | tee $O/truth_selftest.log | grep -o '^SELFTEST [A-Z]*' | tail -1) || true
echo "truth: ${TR:-no 'VERDICT v3stim-truth' line ($O/truth.log)}; selftest: ${TS:-no SELFTEST line ($O/truth_selftest.log)}"
TRUTH=$(echo "$TR" | sed -n 's/^VERDICT v3stim-truth [A-Z]* rows=\([0-9]*\/[0-9]*\).*/\1/p'); SELF=${TS#SELFTEST }
# the pickles name the top.v on disk when they were written: that is the top of this build ($SHA, taken before the replay)
TOPS=$(echo "$TR" | sed -n 's/^VERDICT v3stim-truth .* top=\(.*\)$/\1/p')
R=PASS
[ "$TOPS" = "$SHA" ] || R=FAIL
[ $OK = $N ] || R=FAIL
case "$TR" in *" PASS "*) ;; *) R=FAIL ;; esac
[ "$SELF" = PASS ] || R=FAIL
echo "VERDICT v3stim $R lists=$OK/$N top=$SHA truth=${TRUTH:-none} selftest=${SELF:-none}"
[ $R = PASS ]
