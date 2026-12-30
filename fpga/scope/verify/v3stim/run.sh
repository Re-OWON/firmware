#!/bin/bash
# Register-stimulus replay (cwd = the tree root): builds the co-simulation model of the current top,
# replays every register write list of the MCU host test on it (replay.py), judges the replays with
# truth.py and compares three lists with the plain model (model_compare.py).
#   [COSIM_DAMAGE=<register>] bash fpga/scope/verify/v3stim/run.sh
# Writes fpga/build/v3stim. Last line 'VERDICT v3stim PASS|FAIL ..' (fields and COSIM_DAMAGE:
# fpga/common/verify/README.md "Register-stimulus replay"). Exit 0 only for PASS; under GF_PREFLIGHT=1, 0 =
# the sources compile.
set -e -o pipefail
D=fpga/scope/verify/v3stim/v3
# GF_PREFLIGHT=1 (the compile-only preflight of the build tools): emit the top + the Verilator tie
# copy, byte-compile the Python, check the lists exist; no Verilator build (it would write the
# shared model directory), no replay
if [ -n "${GF_PREFLIGHT:-}" ]; then
  mkdir -p fpga/build/top; (cd fpga && "${AMARANTH_PY:?set AMARANTH_PY to the Python that has Amaranth}" -m scope.emit top $PWD/../fpga/build/top)
  python3 fpga/scope/verify/cosim/vl_tie.py fpga/build/top/top.v fpga/build/top/top_vl.v
  python3 -m py_compile fpga/scope/verify/v3stim/replay.py fpga/scope/verify/v3stim/truth*.py fpga/scope/verify/v3stim/model_compare.py \
    fpga/scope/verify/cosim/vl_tie.py
  ls $D/*.lst > /dev/null
  echo "VERDICT v3stim PREFLIGHT lists=$(ls $D/*.lst | wc -l)"; exit 0
fi
# the model form line (default | plain | custom, libkey.sh) and the last two lines of the build
build() { bash fpga/scope/verify/cosim/build.sh 2>&1 | awk '/^model form:/ { print } { a = b; b = $0 } END { print a; print b }'; }
# lib: the library of the model that the environment selects
lib() { echo "$PWD/toolchain/ext/cosim/libcosim_s7top_$(bash fpga/scope/verify/cosim/libkey.sh).so"; }
# the plain model first: libcosim_s7top.so, the copy without a key, is the last model built
COSIM_PLAIN=1 COSIM_DAMAGE= build; PLAIN_LIB=$(COSIM_PLAIN=1 COSIM_DAMAGE= lib)
build
export LD_LIBRARY_PATH=$(dirname $(g++ -print-file-name=libstdc++.so.6))
SHA=$(sha256sum fpga/build/top/top.v | cut -c1-16); S7TOP_LIB=$(lib); export S7TOP_LIB PLAIN_LIB
O=fpga/build/v3stim/v3; M=fpga/build/v3stim/models; mkdir -p $O $M/plain $M/gated
# lists of the model row: takes and reads; a serial frame through the DAC loopback; polls, pops and
# an LCD frame = ui_shot up to its first shot window, then its capture (the other windows repeat the
# first and are slow on the plain model)
sed -n '1,/^N /p;$p' $D/ui_shot.lst > $M/ui_shot_window.lst
MODEL_LISTS="$D/seg_single.lst $D/ser_uart.lst $M/ui_shot_window.lst"
OK=0; N=0
# lists in parallel (each may simulate up to the 1.5 s READY bound), from one nix-shell; judged
# after all finished
export D O M MODEL_LISTS
nix-shell -p python3 --run '
for L in $D/*.lst; do
  B=$(basename $L .lst); python3 fpga/scope/verify/v3stim/replay.py $L $O/$B.pkl > $O/$B.log 2>&1 &
done
for L in $MODEL_LISTS; do
  B=$(basename $L .lst); python3 fpga/scope/verify/v3stim/replay.py $L $M/gated/$B.pkl > $M/gated/$B.log 2>&1 &
  S7TOP_LIB=$PLAIN_LIB python3 fpga/scope/verify/v3stim/replay.py $L $M/plain/$B.pkl > $M/plain/$B.log 2>&1 &
done
wait'
# conservation: every write replayed, every sample popped, every DAC sample read (S ops), no BAD
# take
conserved() {
  tail -1 $1 | grep -qE '^replayed ([0-9]+)/\1 writes, popped ([0-9]+)/\2 samples, sampled ([0-9]+)/\3 dac' && ! grep -q '^BAD' $1
}
for L in $D/*.lst; do
  B=$(basename $L .lst); N=$((N + 1))
  echo "$B: $(tail -1 $O/$B.log)"
  ! conserved $O/$B.log || OK=$((OK + 1))
done
# truth rows (truth.py compares with the stimulus ramp itself) on the pickles and the judge's own
# selftest, in the same Python environment as the replay; logs $O/truth.log, $O/truth_selftest.log
TR=$(nix-shell -p python3 --run "python3 -I fpga/scope/verify/v3stim/truth.py $O" 2>&1 | tee $O/truth.log | grep '^VERDICT v3stim-truth ' | tail -1) || true
TS=$(nix-shell -p python3 --run "python3 -I fpga/scope/verify/v3stim/truth_selftest.py" 2>&1 | tee $O/truth_selftest.log \
  | grep -o '^SELFTEST [A-Z]*' | tail -1) || true
echo "truth: ${TR:-no 'VERDICT v3stim-truth' line ($O/truth.log)}; selftest: ${TS:-no SELFTEST line ($O/truth_selftest.log)}"
TRUTH=$(echo "$TR" | sed -n 's/^VERDICT v3stim-truth [A-Z]* rows=\([0-9]*\/[0-9]*\).*/\1/p'); SELF=${TS#SELFTEST }
# the model row; its lines name list, field and index of the first difference
MC=0; nix-shell -p python3 --run "python3 -I fpga/scope/verify/v3stim/model_compare.py $M/plain $M/gated $(basename -a -s .lst $MODEL_LISTS | paste -sd' ')" \
  > $M/compare.log 2>&1 || MC=$?
cat $M/compare.log
for F in $M/*/*.log; do conserved $F || { MC=1; echo "MODELS replay not conserved: $F: $(tail -1 $F)"; }; done
MODELS=$(sed -n 's/^MODELS [A-Z]* \([0-9]*\/[0-9]*\)$/\1/p' $M/compare.log)
# the pickles name the top.v on disk when they were written: that is the top of this build ($SHA,
# taken before the replay)
TOPS=$(echo "$TR" | sed -n 's/^VERDICT v3stim-truth .* top=\(.*\)$/\1/p')
R=PASS
[ "$TOPS" = "$SHA" ] || R=FAIL
[ $OK = $N ] || R=FAIL
case "$TR" in *" PASS "*) ;; *) R=FAIL ;; esac
[ "$SELF" = PASS ] || R=FAIL
[ $MC = 0 ] || R=FAIL
echo "VERDICT v3stim $R lists=$OK/$N top=$SHA truth=${TRUTH:-none} selftest=${SELF:-none} models=${MODELS:-none}"
[ $R = PASS ]
