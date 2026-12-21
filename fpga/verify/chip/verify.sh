#!/bin/bash
# Chip verification (build host, cwd = hds307s/; spec docs/43 §4): tb_chip.v on the emitted chip of three images (caps =
# regmap_v3.image_caps, docs/46 §3):
#   product (default emit, caps 0x68F3): tb without define: the debug rows (page 1 0x91-0x9F, BW-2 0xA6-0xA8) absent (read 0,
#     writes ignored), 0x49 / 0xBE answer (Q-D6), the screenshot rows 0xA0-0xA5 answer (row "product: shot path answers",
#     RULES P10, next-stage D2); damage: board wiring without the bit 13/14 swap (-DDMG);
#   test flag (HDS_TEST_FLAG=1 emit, caps = regmap_v3 IMAGE_CAPS test, tb CAPS_TEST): tb -DTEST: page 1, BW-2 R1 / R2, screenshot path; damage: the PLL
#     phase-select tied to C1 (R1 rows must FAIL);
#   unit (HDS_REDUCED=1 emit): tb -DUT: pull probe + TDC + 64 capture pairs, docs/44; damage = two TEST_ROWS addresses
#     swapped in the tb map copy.
# Every damage must FAIL. Budget: quick synth of the whole chip (core + clk_io, docs/31 §8) of the product and the test
# image, BRAM9K / BRAM32K / MULT18 printed per image, both within the EG4X20 budget.
# NETLIST mode (env NETLIST_V, see below): post-route netlist sim + MBOOT reload-address log check, VERDICT chip-netlist.
# Last line: VERDICT chip PASS|FAIL|FAIL-budget|FAIL-synth|FAIL-rule4 sim=ok/bad test=ok/bad ut=ok/bad
#   dmg=<bad>,r1:<bad>,ut:<bad> LUT=... (product chip) test:LUT=..,BRAM=..,B32K=..,MULT=.. (synth = chip)
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/chip/verify.sh
set -e
. fpga/verify/ivl.sh   # iverilog -> ivl: a port-width mismatch fails the compile (TB-PORTW)
B=chip; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/product $O/test $O/unit $O/synth; ABS=$PWD
PY=~/amaranth-venv/bin/python
export HDS_BUILD=C0DE   # known build word 0x06 in the product / test image; the tb reads it back (`BUILD, mk_map_vh.py)
# NETLIST mode (RELOAD-B review D5): NETLIST_V=<decoded post-route netlist hds_s7pnr_s<S>.v of chip/pnr.sh> [HDS_TEST_FLAG=1
# for a test-flag pnr] HDS_BUILD_NL=<the pnr build word> bash fpga/verify/chip/verify.sh -> ONLY tb_chip.v -DNETLIST on that netlist:
# RESULT bad=0 and mboot_log_check.sh PASS (the three reload lines of the routed MBOOT address, no MBOOT: WARNING). Last line
# VERDICT chip-netlist PASS|FAIL-sim|FAIL-mboot ok=<n> bad=<n> mboot=<the check's line>
if [ -n "${NETLIST_V:-}" ]; then
  [ -f "$NETLIST_V" ] || { echo "VERDICT chip-netlist FAIL-sim no netlist '$NETLIST_V'"; exit 1; }
  [ -z "${HDS_BUILD_NL:-}" ] || export HDS_BUILD=$HDS_BUILD_NL
  TF=${HDS_TEST_FLAG:+-DTEST}
  (cd fpga && $PY verify/chip/mk_map_vh.py $ABS/$O)   # chip_map.vh only (register addresses, caps, build word)
  ivl -g2005 -DNETLIST $TF -I $V -I $O -s tb -o $O/tb_nl.vvp $V/tb_$B.v $NETLIST_V toolchain/sim/eg4_prims.v toolchain/sim/eg4_logic_sim.v fpga/hds307s/eg4_async.v \
    || { echo "VERDICT chip-netlist FAIL-sim iverilog"; exit 1; }
  stdbuf -oL vvp -n $O/tb_nl.vvp > $O/tb_netlist.log; grep BAD $O/tb_netlist.log | head -20 >&2 || true
  read NOK NBAD <<< "$(sed -n 's/^RESULT ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/tb_netlist.log)"
  ML=$(bash $V/mboot_log_check.sh $O/tb_netlist.log) && MR=ok || MR=bad; echo "$ML"
  R=PASS; [ -n "$NOK" ] && [ "$NOK" -gt 0 ] && [ "${NBAD:-1}" = 0 ] || R=FAIL-sim
  [ "$MR" = ok ] || R=FAIL-mboot
  echo "VERDICT chip-netlist $R ok=${NOK:-0} bad=${NBAD:-1} mboot=$ML"
  [ "$R" = PASS ]; exit
fi
for t in chip top; do (cd fpga && $PY -m hds307s.emit $t $ABS/$O/product); done   # top.v: rule-4 multiply check below
(cd fpga && HDS_TEST_FLAG=1 $PY -m hds307s.emit chip $ABS/$O/test)
(cd fpga && HDS_REDUCED=1 $PY -m hds307s.emit chip $ABS/$O/unit)
(cd fpga && $PY verify/chip/mk_map_vh.py $ABS/$O)   # chip_map.vh: the tb writes registers by interface v3 name
P="toolchain/sim/eg4_prims.v toolchain/sim/eg4_logic_sim.v fpga/hds307s/eg4_async.v"
# tb lint: a force inside an always @(posedge ...) block with no #delay before it races the sampling FFs of the same
# edge (reads half the samples) -> refuse the tb
awk '{sub(/\/\/.*/,"")} /always @\(posedge/{b=1;d=0} b&&/#[0-9]/{d=1} b&&/force/&&!d{print FILENAME":"FNR": force at a clock edge without #delay"; e=1} /^  end/{b=0} END{exit e}' $V/tb_$B.v || { echo "VERDICT $B FAIL tb lint (force at edge)"; exit 1; }
run() {  # $1 = extra iverilog flags, $2 = image dir (product | test | unit | a damage dir) -> "ok bad"
  # a failed compile must not run the previous image's tb.vvp (it would report the full count) -> remove it, compile error = bad
  rm -f $O/tb.vvp; ivl -g2005 $1 -I $V -I $O -s tb -o $O/tb.vvp $V/tb_$B.v $O/${2:-product}/chip.v $P || { echo "BAD iverilog $1" >&2; echo "0 1"; return; }
  stdbuf -oL vvp -n $O/tb.vvp > $O/tb.log; grep BAD $O/tb.log | head -20 >&2 || true
  sed -n 's/^RESULT ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/tb.log
}
read OK BAD <<< "$(run "" product)"; echo "sim product image: ok=$OK bad=$BAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head -20
cp $O/tb.log $O/tb_product.log
read TOK TBAD <<< "$(run "-DTEST" test)"; echo "sim test-flag image: ok=$TOK bad=$TBAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head -40
cp $O/tb.log $O/tb_test.log
read UOK UBAD <<< "$(run "-DUT" unit)"; echo "sim unit image: ok=$UOK bad=$UBAD"; grep -E '^(INFO|RESULT)' $O/tb.log | head -40
cp $O/tb.log $O/tb_unit.log
# unit damage: the tb map copy with ut_probe_level_0 / _1 swapped (a bank row on the wrong address) -> the unit tb must FAIL
mkdir -p $O/dmg_ut; sed -e "s/^\(.define R_UT_PROBE_LEVEL_\)0 /\1X /; s/^\(.define R_UT_PROBE_LEVEL_\)1 /\10 /; s/^\(.define R_UT_PROBE_LEVEL_\)X /\11 /" \
  $O/chip_map.vh > $O/dmg_ut/chip_map.vh
NUT=$(cmp -s $O/chip_map.vh $O/dmg_ut/chip_map.vh && echo 0 || echo 1)
read XOK UDBAD <<< "$(run "-I $O/dmg_ut -DUT" unit)"; [ "$NUT" = 1 ] || UDBAD=0; echo "damage UT (probe level 0/1 swapped, applied $NUT): bad=${UDBAD:-0}"
read DOK DBAD <<< "$(run -DDMG product)"; echo "damage (no 13/14 swap, product): bad=${DBAD:-0}"
# R1 damage (test-flag image: the product has no DAC phase stepper): PLL psclksel tied to 1 (DAC phase steps land on C1,
# the capture clock) -> the R1 rows must FAIL
mkdir -p $O/dmg_r1; sed "s/\.psclksel([^)]*)/.psclksel(3'h1)/" $O/test/chip.v > $O/dmg_r1/chip.v
NR1=$(cmp -s $O/test/chip.v $O/dmg_r1/chip.v && echo 0 || echo 1)
read ROK RBAD <<< "$(run "-DTEST" dmg_r1)"; [ "$NR1" = 1 ] || RBAD=0; echo "damage R1 (psclksel stuck 1, applied $NR1): bad=${RBAD:-0}"
# budget: the whole chip (core + clk_io: unit test bank, BRAM probe) per image; eg4_latch lives beside the emit (as pnr.sh)
budget() {  # $1 = image dir -> sets S (stat line) and the counts
  mkdir -p $O/synth_$1; cat $O/$1/chip.v fpga/hds307s/eg4_async.v > $O/synth_$1/hds307s_fpga.v
  bash toolchain/nextpnr_eg4/probe.sh $O/synth_$1 hds307s_fpga | tee $O/synth_$1.txt
}
cnt() { echo "$1" | grep -oE "[A-Za-z0-9_\$]*($2)[A-Za-z0-9_\$]*=[0-9]+" | awk -F= '{s+=$2} END{print s+0}'; }
budget product; S=$(cat $O/synth_product.txt)
budget test; ST=$(cat $O/synth_test.txt)
SYNF=$(grep -q "yosys FAILED" $O/synth_product.txt $O/synth_test.txt && echo " synth=FAILED" || true)
LUT=$(cnt "$S" LUT); FF=$(cnt "$S" 'DFF|_FF|REG'); B32K=$(cnt "$S" BRAM32K); BRAM=$(( $(cnt "$S" BRAM) - B32K )); MULT=$(cnt "$S" MULT18)
TLUT=$(cnt "$ST" LUT); TB32K=$(cnt "$ST" BRAM32K); TBRAM=$(( $(cnt "$ST" BRAM) - TB32K )); TMULT=$(cnt "$ST" MULT18)
echo "BUDGET product: BRAM9K=$BRAM/64 BRAM32K=$B32K/16 MULT18=$MULT/32 LUT=$LUT"
echo "BUDGET test:    BRAM9K=$TBRAM/64 BRAM32K=$TB32K/16 MULT18=$TMULT/32 LUT=$TLUT"
[ -n "$OK" ] && [ "$OK" -gt 0 ] && [ "$BAD" = 0 ] && [ -n "$TOK" ] && [ "$TOK" -gt "$OK" ] && [ "$TBAD" = 0 ] && \
  [ -n "$UOK" ] && [ "$UOK" -gt "$OK" ] && [ "$UBAD" = 0 ] && \
  [ "${DBAD:-0}" -gt 0 ] && [ "${RBAD:-0}" -gt 0 ] && [ "${UDBAD:-0}" -gt 0 ] && R=PASS || R=FAIL
# chip budget (EG4X20, docs/31 §8): BRAM9K 64, BRAM32K 16, MULT18 32 per image; a 0 count = void synth, never a pass
for c in "$BRAM $B32K $MULT $LUT" "$TBRAM $TB32K $TMULT $TLUT"; do set -- $c
  [ "$1" -le 64 ] && [ "$2" -le 16 ] && [ "$3" -le 32 ] && [ "$4" -gt 0 ] || R=FAIL-budget; done
[ -z "$SYNF" ] || R=FAIL-synth   # a failed quick synth makes the run void, never a PASS
# design rule: no general multiply in the fabric (yosys maps e.g. `g2 * 6` to an unregistered MULT9X9C that breaks
# timing): a '*' in the emitted top whose right operand is not a power-of-2 constant (= a shift) fails the run
cp $O/product/top.v $O/synth/top.v
MULQ=$(awk '/^ *assign .* \* /{x=$0; sub(/.* \* /,"",x); sub(/;.*/,"",x); v=-1
  if (x ~ /^[0-9]+.h[0-9a-f]+$/) { h=x; sub(/.*h/,"",h); v=strtonum("0x" h) }
  if (v <= 0 || and(v, v - 1) != 0) print FILENAME":"FNR": "$0}' $O/synth/top.v | head -3)
[ -z "$MULQ" ] || { echo "RULE4 multiply: $MULQ" >&2; R=FAIL-rule4; }
L="VERDICT $B $R sim=$OK/$BAD test=$TOK/$TBAD ut=$UOK/$UBAD dmg=${DBAD:-0},r1:${RBAD:-0},ut:${UDBAD:-0} LUT=$LUT FF=$FF BRAM=$BRAM B32K=$B32K MULT=$MULT test:LUT=$TLUT,BRAM=$TBRAM,B32K=$TB32K,MULT=$TMULT depth=$(echo "$S" | grep -o "levels=[0-9-]*" | cut -d= -f2 | paste -sd,)$SYNF (synth = chip)"
echo "$L"
