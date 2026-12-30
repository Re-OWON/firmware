# The checks of a routed FPGA image that need no file of the chip vendor and are not in fpga/common/flow/pnr.sh.
# Sourced by toolchain/ci/fpga_image.sh and the packaging script, after toolchain/prjeagle_env.sh (sh or bash; cwd: the
# directory that holds fpga/):
#   image_gates RUN_DIR OUT_DIR META KIND [CLOCKS]
# RUN_DIR = fpga/build/pnr/runs/s7pnr_s<seed> of a finished pnr.sh, META = eg4x20_meta.json of its chip database, KIND = restore for
# the restore image, CLOCKS = the clocks whose timing must be met (space list, default all).
# Writes OUT_DIR: p14m2.log, p14m2/, bitgen_golden.*/, sta_gate.txt. Return code 0 = every check passed, 1 = a PKG FAIL or PKG VOID line.
not_asked() {   # the one line of a check that has no subject in the restore image: $1 = the check, $2 = why
  echo "PKG check not asked of the restore image: $1 ($2)"
}
bel_gate() {   # $1 = routed.json: no cell placed by hand, except the pads of the pins file and the GND driver of nextpnr
  pin=$(python3 -c "import json,sys; m=[m for m in json.load(open(sys.argv[1]))['modules'].values() if m.get('attributes',{}).get('top')][0]; print(sum('BEL' in c.get('attributes',{}) or (c['type'] not in ('IOB','EG_PHY_PAD','GND_DRV') and int(c.get('attributes',{}).get('BEL_STRENGTH','1'),2) != 1) for c in m['cells'].values()))" "$1")
  [ "$pin" = 0 ] || { echo "PKG FAIL: $1: ${pin:-unreadable} design cells BEL-pinned"; return 1; }
}
bitgen_tests_gate() {   # $1 = decoded.json of the run, empty for the restore image (it has no emb_32k tile)
  for T in "bitgen_pads_test.py BITGEN_PADS_TEST" "bitgen_emb32k_test.py BITGEN_EMB32K_TEST $1"; do
    set -- $T; TO=$(python3 toolchain/nextpnr_eg4/$1 ${3:-} 2>&1) || true; echo "$TO" | tail -n 1
    echo "$TO" | tail -n 1 | grep -q "^$2 PASS\$" || { echo "PKG FAIL: $1 not PASS"; echo "$TO" | tail -n 8; return 1; }
  done
}
golden_gate() {   # $1 = out dir, $2 = META: the pinned bitgen + header reproduce the stored golden image byte for byte
  BG=$(mktemp -d "$1/bitgen_golden.XXXXXX") || return 1
  sh toolchain/package/bitgen_golden.sh "$BG/o" "$2" 2>&1 | tail -n 4 | tee "$BG/log.txt"
  grep -q '^PKG bitgen golden PASS' "$BG/log.txt" || { echo "PKG FAIL: bitgen golden (output $BG)"; return 1; }
}
hold_gate() {   # $1 = p14m2.log, $2 = its sta.txt: rc 0, pairs judged, no no-route pair, every HOLD count 0 failing, else PKG FAIL + return 1
  grep -q '^sta rc=0$' $1 && grep -q '^HOLD per-pair judged' $2 && grep -q '^HOLD pairs without a clock route (no CRPR credit): 0 ' $2 ||
    { grep -E 'HOLD|sta rc|CLKTREE' $1 | cut -c1-200; echo "PKG FAIL: P14M2 hold: sta rc != 0, no per-pair line or no-route pairs ($1)"; return 1; }
  # the analyzer exits 0 also when hold paths fail; the count is its line '<clock> HOLD (derate ..): N endpoint arcs, M failing, worst W ns', one per clock
  hl=$(grep -E '^[^ ]+ HOLD \(derate' $2 || true)
  [ -n "$hl" ] || { echo "PKG FAIL: P14M2 hold: no '<clock> HOLD (derate ..): N endpoint arcs, M failing' line in $2"; return 1; }
  hbad=$(echo "$hl" | awk '{ if (!match($0, /: [0-9]+ endpoint arcs, [0-9]+ failing/)) { print $1 "=unreadable"; next }
         n = substr($0, RSTART, RLENGTH); sub(/.*arcs, /, "", n); if (n + 0 > 0) print $1 "=" n + 0 }')
  [ -z "$hbad" ] || { echo "PKG FAIL: P14M2 hold failing endpoints in clocks: $(echo $hbad) ($2)"; return 1; }
}
hold_run() {   # $1 = run dir (absolute), $2 = out dir: the hold analysis of the run, then its judgement
  HS=${1##*/s7pnr_s}
  P14M2_OUT=$2/p14m2 bash toolchain/nextpnr_eg4/timing/p14m2_hold.sh "${1%/fpga/build/pnr/runs/*}" "$HS" > "$2/p14m2.log" 2>&1 ||
    { tail -n 3 "$2/p14m2.log"; echo "PKG FAIL: p14m2_hold.sh failed"; return 1; }
  hold_gate "$2/p14m2.log" "$2/p14m2/s$HS/sta.txt" || return 1
  echo "PKG P14M2 hold PASS seed $HS: $(grep '^HOLD per-pair judged' "$2/p14m2/s$HS/sta.txt" | cut -c1-120)"
}
domains_gate() {   # $1 = preflash_domains.py, $2 = sta.txt, $3 = sta_domains.json, $4 = hds.v of the run, $5 = KIND; PKG FAIL line naming the clock domains of the image without a clock line
  dkind=
  if [ "${5:-}" = restore ]; then
    dkind=restore; not_asked "clock lines of cap125 and pll0ref" "no PLL0, no core clock"
  fi
  dmiss=$(python3 -I $1 untimed $2 $3 $4 $dkind) || { echo "PKG FAIL: clock domain(s) without a clock line in $2 (names from $3): ${dmiss:-none readable}"; return 1; }
}
endpoint_gate() {   # $1 = sta.txt, $2 = KIND: the timing judged a design, not a stub: a stub had 59 endpoints, the product image has
  # about 15000, the restore image (some 50 flip-flops) 124
  epmin=1000; [ "${2:-}" != restore ] || epmin=100
  epn=$(awk '/ MHz \(T / && match($0, /: [0-9]+ endpoints,/) { s += substr($0, RSTART + 2, RLENGTH - 13) } END { print s + 0 }' "$1")
  [ "$epn" -ge $epmin ] || { echo "PKG VOID: decoded STA has $epn endpoints in $1 (< $epmin: no design was timed)"; return 1; }
  echo "PKG STA endpoints: $epn (>= $epmin)"
}
sta_gate() {   # $1 = run dir, $2 = out dir, $3 = KIND, $4 = clocks: setup, nominal and conservative (capture clock at min, no CRPR)
  [ -f "$1/sta.txt" ] || { echo "PKG FAIL: no $1/sta.txt"; return 1; }
  sta=$(awk -v g=" $4 " '/ MHz \(T / { if ($0 !~ /endpoints, [0-9]+ failing/) { print "BAD " $1; next }; n = $0; sub(/.* endpoints, /, "", n); n += 0
         print ((g == " all " || index(g, " " $1 " ")) ? "GATE " : "REC ") $1 " " n }' "$1/sta.txt")
  [ -n "$sta" ] || { echo "PKG FAIL: no clock lines in $1/sta.txt"; return 1; }
  endpoint_gate "$1/sta.txt" "$3" || return 1
  ! echo "$sta" | grep -q '^BAD' || { echo "PKG FAIL: sta.txt clock line without 'endpoints, N failing': $(echo "$sta" | grep '^BAD' | tr '\n' ' ')"; return 1; }
  cslack=$(awk -v g=" $4 " '/ conservative \(capture clk at min/ { s = "none"; if (match($0, /worst slack -?[0-9.]+ ns/)) s = substr($0, RSTART + 12, RLENGTH - 15)
         print "CONS " $1 " " s " ns " ((g == " all " || index(g, " " $1 " ")) ? "GATE" : "REC") }' "$1/sta.txt")
  { echo "PKG_GATE_CLOCKS=$4"; echo "$sta"; echo "$cslack"; } > "$2/sta_gate.txt" || return 1
  # a missing clock line passes the endpoint sum: every clock domain the image must have is asked for by name
  if [ "$4" = all ]; then
    [ -f "$1/sta_domains.json" ] || { echo "PKG FAIL: no $1/sta_domains.json (pll_post.py writes it)"; return 1; }
    domains_gate toolchain/nextpnr_eg4/timing/preflash_domains.py "$1/sta.txt" "$1/sta_domains.json" "$1/hds.v" "$3" || return 1
  else
    for c in $4; do echo "$sta" | grep -q "^GATE $c " || { echo "PKG FAIL: gate clock $c not in sta.txt"; return 1; }; done
  fi
  nocons=$(echo "$sta" | awk '$1 == "GATE" { print $2 }' | while read -r c; do echo "$cslack" | grep -Eq "^CONS $c -?[0-9]" || printf '%s ' "$c"; done)
  [ -z "$nocons" ] || { echo "PKG FAIL: gate clock without conservative slack line in sta.txt: $nocons"; return 1; }
  echo "$sta" | awk '$1 == "REC" && $3 > 0 { print "STA recorded, not gating: " $2 " " $3 " failing" }'
  sbad=$(echo "$sta" | awk '$1 == "GATE" && $3 > 0 { printf "%s=%s ", $2, $3 }')
  [ -z "$sbad" ] || { echo "PKG FAIL: decoded STA failing in gate clocks: $sbad"; return 1; }
  cons=$(awk -v g=" $4 " '/ conservative \(capture clk at min/ && (g == " all " || index(g, " " $1 " ")) {
           n = $0; sub(/.*no CRPR\): /, "", n); if (n + 0 > 0) print $1 "=" n + 0 }' "$1/sta.txt")
  [ -z "$cons" ] || { echo "PKG FAIL: conservative STA failing in gate clocks: $cons"; return 1; }
  grep -q ' conservative (capture clk at min' "$1/sta.txt" || { echo "PKG FAIL: no conservative STA lines in $1/sta.txt"; return 1; }
}
refused_gate() {   # $1 = dec_sdf.log: a refused arc leaves a path untimed
  [ -f "$1" ] && ! grep -q REFUSED "$1" || { echo "PKG FAIL: $1 missing or REFUSED arcs"; return 1; }
}
bitfile_gate() {   # $1 = fpga.bin, $2 = routed.json: the file loads, keeps the flash port and enables exactly the routed PLLs
  python3 - "$1" "$2" <<'E' || { echo "PKG FAIL: bit file check ($1)"; return 1; }
import json, sys
sys.path.insert(0, "fpga")
from prjeagle import bitfile as A
from prjeagle.chipfacts import SITE_K
from scope.regmap_v3 import SLOT_A_END
top = [m for m in json.load(open(sys.argv[2]))["modules"].values() if m.get("attributes", {}).get("top")][0]
routed = sorted(SITE_K[c["attributes"]["NEXTPNR_BEL"]] for c in top["cells"].values() if c["type"] == "EG_PHY_PLL")
d = open(sys.argv[1], "rb").read()
assert len(d) <= SLOT_A_END, "image does not end below the jump-record block 0x0C0000"
r = A.parse(d)
cmds = dict((op, body) for op, body in r["cmds"])
cfg2 = cmds.get(A.HEADER_OPS["cfg2"])
cfg1 = cmds.get(A.HEADER_OPS["cfg1"])
mb = bool(cfg2 is not None and cfg2[-1] & 1)
persist = bool(cfg1 is not None and int.from_bytes(cfg1, "big") >> 12 & 1)
print("image", len(d), "crc_errors", r["crc_errors"], "frames", len(r["frames"]), "cfg2", cfg2 and cfg2.hex(),
      "multiboot", mb, "persist", persist)
assert r["crc_errors"] == 0 and mb and persist, "CRC errors, multiboot or persist bit missing"
# cfg2 bit 23+k = PLL block k enabled; a written PLL block without its bit = dead PLL
pl = sorted(bid for t, bid, m in r["mem"] if t == 1 and any(m))
en = sorted(k for k in range(4) if int.from_bytes(cfg2, "big") >> (23 + k) & 1)
print("PLL blocks", pl, "cfg2 PLL enables", en)
assert pl == en == routed, "cfg2 PLL enables %s / written blocks %s / routed sites %s differ" % (en, pl, routed)
E
}
image_gates() {   # see the header
  ig_run=$(cd "$1" && pwd) && [ -d "$2" ] || { echo "PKG FAIL: image_gates: no run dir $1 or no out dir $2"; return 1; }
  ig_dec=$ig_run/decoded.json; [ "$4" != restore ] || ig_dec=
  bel_gate "$ig_run/routed.json" || return 1
  bitgen_tests_gate "$ig_dec" || return 1
  golden_gate "$2" "$3" || return 1
  hold_run "$ig_run" "$2" || return 1
  sta_gate "$ig_run" "$2" "$4" "${5:-all}" || return 1
  refused_gate "$ig_run/dec_sdf.log" || return 1
  bitfile_gate "$ig_run/fpga.bin" "$ig_run/routed.json"
}
