#!/usr/bin/env bash
# Trigger: three testbenches on a build with small counters (emit_tb.py), damages, quick synthesis
# of the full-size build.
#   block        tb_trigger.v: arm / event logic, levels, means, auto timeout, force, holdoff
#   block_short  the same without its holdoff row of 2^20 clocks (damages)
#   ref          tb_trigger_ref.v: replays the vectors of ref_model.py, a cycle model of every trigger type
#   spi          tb_trigger_spi.v: replays mcu/testdata/trigger_spi.txt, SPI words at clock periods of 16 clocks to 1 ms with
#                the hits that the firmware's decoder gives (mcu/scope-core/src/serial_rows/spi_pause.rs), and the first
#                word after a settings write. spi_file.py compares the same hits with the pause rule of ref_model.py
#   spi_short    the same up to a period of 1 us (damages)
# ref_model.py needs mcu/testdata/trigger_serial.txt. It also regenerates the vector file (12 MB,
# not published) that the firmware's host test replays: a difference fails the run. Damages that
# must be caught: damages.tsv. Checks per undamaged run: checks.tsv. Exit 0 only when the last line
# is `VERDICT trigger PASS ...` (format: fpga/verify/README.md). Run from the directory that holds
# fpga/, toolchain/ and mcu/:
#   AMARANTH_PY=<python with amaranth> bash fpga/verify/trigger/verify.sh
set -e
B=trigger; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full $O/ref
. fpga/verify/lib.sh; . fpga/verify/damage.sh
python3 -I fpga/verify/check_names.py $V/damages.tsv block_short,block $V/tb_$B.v
python3 -I fpga/verify/check_names.py $V/damages.tsv ref $V/tb_trigger_ref.v
python3 -I fpga/verify/check_names.py $V/damages.tsv spi_short $V/tb_trigger_spi.v
# $O/full: the full-size build; dut replaces it by the build with small counters in the directory of
# each run. fields.vh: offsets of the settings record fields that the testbenches drive
(cd fpga && $PY -m hds307s.emit $B "$ABS/$O/full" && $PY verify/native/mk_fields_vh.py $B > "$ABS/$O/full/fields.vh")
python3 -I $V/ref_model.py $O/ref $O/trigger_vectors.txt
python3 -I $V/spi_file.py
R=PASS; TXT=mcu/testdata/trigger_vectors.txt
# the stored copy (12 MB) is not in the published tree: there the output of ref_model.py is only
# made, not compared
if [ -f $TXT ]; then cmp $TXT $O/trigger_vectors.txt || { echo "BAD $TXT differs from the output of ref_model.py"; R=FAIL; }
else echo "no stored $TXT in this tree: not compared"; fi
dut() { (cd "$2" && $PY "$ABS/$V/emit_tb.py" "$ABS/$3"); }
sim() {
  case $1 in
    block)       run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2 -I $O/ref" ;;
    block_short) run_tb $V/tb_$B.v "$3" "$2/$B.v" "-I $2 -I $O/ref -Ptb_trigger.LONG=0" ;;
    # reads its vectors from $O/ref
    ref)         TB_CWD=$O/ref run_tb $V/tb_${B}_ref.v "$3" "$2/$B.v" "-I $2 -I $O/ref" ;;
    spi)         run_tb $V/tb_${B}_spi.v "$3" "$2/$B.v" "-I $2 -I $O/ref" ;;
    spi_short)   run_tb $V/tb_${B}_spi.v "$3" "$2/$B.v" "-I $2 -I $O/ref -Ptb_trigger_spi.LONG=0" ;;
  esac
}
SOK=0; SBAD=0
for v in block block_short ref spi spi_short; do
  good $v; simok "$OK" "$BAD" || R=FAIL
  [[ $v = *_short ]] || { SOK=$((SOK + ${OK:-0})); SBAD=$((SBAD + ${BAD:-1})); }
done
damages; [ "$DMG_OK" = 1 ] || R=FAIL
synth $O/full $B   # the full-size build
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
