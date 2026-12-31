#!/bin/bash
# Test of the PLL check of one seed in flow/pnr.sh: the real text of pll_rules() and of its call in
# the seed loop, cut out of the script, run with a made-up pll_post.py that prints given lines and
# ends with a given exit code. The lines are those of the end of main() of flow/pll_post.py:
# "PLL_POST PASS <name>", "PLL_POST FAILED <name>: ...".
# And of its pad check, pads_rules(), with the real toolchain/package/package.py, a list of records of
# this test and a made-up image_pads.sh that writes what the real one writes: its record fpga.pads and
# the VERDICT line. The fault it catches: an image of the board HDS2102 LVDS whose pads nobody compared passes.
# Usage: bash fpga/common/flow/pnr_seed_test.sh   (cwd anywhere); last line pnr_seed_test: PASS|FAIL
H=$(cd "$(dirname "$0")" && pwd); T=$(mktemp -d); bad=0
sed -n '/^pll_rules() {/,/^}/p' "$H/pnr.sh" > "$T/function.sh"
grep '^  pll_rules \$R s7pnr_s\$S ' "$H/pnr.sh" > "$T/call.sh"
[ -s "$T/function.sh" ] && [ "$(wc -l < "$T/call.sh")" = 1 ] ||
  { echo "pnr_seed_test: FAIL (pll_rules or its one call not found in pnr.sh)"; exit 1; }
mkdir -p "$T/fpga/common/flow" "$T/run"
cat > "$T/fpga/common/flow/pll_post.py" <<'P'
import os, sys
assert sys.argv[1:3] == ["run", "s7pnr_s7"] and sys.argv[3].split("/")[-2:] == ["db", "eg4x20_meta.json"], sys.argv
sys.stdout.write(os.environ["STUB_TEXT"])
sys.exit(int(os.environ["STUB_RC"]))
P
{ echo 'set -u; rc=0; R=run; DBN=db; CLOCK_LIST='; cat "$T/function.sh"; echo 'for S in 7; do'; cat "$T/call.sh"
  echo '  echo SEED-GOES-ON'; echo 'done'; echo 'exit $rc'; } > "$T/loop"
seed() {  # $1 = name, $2 = pass | fail, $3 = exit code of pll_post.py, $4 = its output
  # what an earlier run left behind must not count
  echo "PLL_POST PASS s7pnr_s7" > "$T/run/pll_post.txt"
  out=$(cd "$T" && STUB_TEXT=$4 STUB_RC=$3 bash loop 2>&1); rc=$?
  got=other
  case "$out" in
    *"PNR FAILED (pll_post.py rc $3 "*) case "$out" in *SEED-GOES-ON*) ;; *) [ $rc != 1 ] || got=fail ;; esac ;;
    *SEED-GOES-ON) [ $rc != 0 ] || got=pass ;;
  esac
  r=PASS; [ $got = "$2" ] || { r=FAIL; bad=1; }
  echo "$r $1: $got, want $2 (rc $rc)"
}
N=$'\n'; OK="PLL ok u_clocks.pll3 on X0Y71/PLL"; END="PLL_POST PASS s7pnr_s7"
seed "rc 0 and the final line" pass 0 "$OK$N$END$N"
seed "a comparison that did not run" pass 0 "comparison not run: a.bin$N$END$N"
seed "rc 0 without the final line" fail 0 "$OK$N"
seed "the final line with rc 1" fail 1 "$OK$N$END$N"
seed "the final line of another run" fail 0 "$OK${N}PLL_POST PASS s7pnr_s70$N"
seed "a line after the final line" fail 0 "$END${N}Traceback$N"
seed "the failed line" fail 1 "PLL_POST FAILED s7pnr_s7: 1 failures$N"
seed "the failed line with rc 0" fail 0 "PLL_POST FAILED s7pnr_s7: 1 failures$N"
seed "no output, rc 0" fail 0 ""
seed "no output, rc 1" fail 1 ""

P=$T/pads REF=toolchain/ext/hds_re/6B9C037A/dump/frames.bin
sed -n '/^PADS_REF=/,/^}/p' "$H/pnr.sh" > "$T/pads.sh"
[ "$(grep -c '^  \[ -z "\$PADS_REF" \] || pads_rules \$R || rc=1$' "$H/pnr.sh")" = 1 ] && grep -q '^pads_rules() {' "$T/pads.sh" ||
  { echo "pnr_seed_test: FAIL (pads_rules or its one call not found in pnr.sh)"; exit 1; }
mkdir -p "$P/toolchain/flash" "$P/$(dirname $REF)" "$P/fpga/scope/verify/chip_lvds"
ln -s "$H/../../../toolchain/package" "$P/toolchain/package"
ln -s "$H/../../../toolchain/flash/"*.py "$H/../../../toolchain/flash/boards.json" "$P/toolchain/flash/"
ln -s "$H/../../../mcu" "$H/../../../installer" "$P/"
ln -s "$H/../../boards" "$H/../../common" "$P/fpga/"      # pad_reference of the board
cat > "$P/fpga/scope/verify/chip_lvds/image_pads.sh" <<'P'
[ $# = 2 ] || shift
[ "$STUB_RC" != 0 ] || echo "image_sha256=of-this-run" > "${1%.bin}.pads"
echo "VERDICT image_pads $([ "$STUB_RC" = 0 ] && echo PASS || echo FAIL) board=$HDS_BOARD"; exit "$STUB_RC"
P
pads() {  # $1 = name, $2 = pass | fail, $3 = text of the output, $4 = fpga.pads after it: yes | no, $5 = frames there:
  # yes | no, $6 = exit code of image_pads.sh, $7 = the record: board and kind, or none; $8 = kind of the image
  local d; d=$P/run$((++runs)); mkdir "$d"; echo "image $runs" > "$d/fpga.bin"
  rm -f "$P/$REF"; [ "$5" = no ] || : > "$P/$REF"
  local sum; sum=$(sha256sum < "$d/fpga.bin" | cut -d' ' -f1)
  { echo "# records"; printf 'board=hds2102_ls\nimage=product\nimage_sha256=%064d\n' 0
    [ "$7" = none ] || printf 'board=%s\nimage=%s\nimage_sha256=%s\n' $7 "$sum"; } > "$P/toolchain/flash/fpga-images.pads"
  out=$(cd "$P" && STUB_RC=$6 HDS_BOARD=hds2102_ls HDS_IMAGE=$8 bash -uc '. "$1"; pads_rules "$2"' _ "$T/pads.sh" "$(basename "$d")" 2>&1); rc=$?
  got=other
  case "$rc $out" in 0*"PNR FAILED"*) ;; 0*"$3"*) got=pass ;; 1*"PNR FAILED ("*"$3"*) got=fail ;; esac
  left=no; [ ! -e "$d/fpga.pads" ] || left=yes
  r=PASS; [ "$got $left" = "$2 $4" ] || { r=FAIL; bad=1; echo "$out"; }
  echo "$r pads: $1: $got, want $2, fpga.pads $left (rc $rc)"
}
runs=0
pads "the frames are there" pass "VERDICT image_pads PASS" yes yes 0 none product
pads "the frames are there, other pads, an old record" fail "image_pads.sh rc 1" no yes 1 "hds2102_ls product" product
pads "no frames, a record" pass "record in $P/toolchain/flash/fpga-images.pads" no no 1 "hds2102_ls product" product
pads "no frames, a record of the restore image" pass "record in" no no 1 "hds2102_ls restore" restore
pads "no frames, no record" fail "$REF, the frames of the original image, for image_pads.sh, or a record" no no 0 none product
pads "no frames, the record of another board" fail "or a record" no no 0 "hds2202 product" product
pads "no frames, the record of another kind" fail "or a record" no no 0 "hds2102_ls restore" product
echo "pnr_seed_test: $([ $bad = 0 ] && echo PASS || echo FAIL)"
exit $bad
