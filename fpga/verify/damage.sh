# Damage set (sourced by fpga/verify/<blk>/verify.sh after run() is defined; uses $O, $B, $ABS, $PY; cwd = hds307s/):
# a damage is a deliberate fault that the block's tb must catch (bad > 0). One damage per contract row class the block
# owns (docs/31: W setting, R read window, S strobe, stream, §10 invariant).
# Two call forms, both counted in DN / DCAUGHT; RUNNER (default run) = the tb runner function, called as
# `RUNNER <damaged artefact> RUNARGS` and printing "ok bad" (empty = no RESULT = not caught); RUNARGS = extra args of
# that run (an iverilog tb parameter set, e.g. -Ptb_recorder.DEEPRT=1).
#   dmg CLASS LABEL SED FILE [RUNARGS]: the emitted Verilog FILE damaged by SED (must change the file).
#   srcdmg CLASS LABEL OLD NEW [RUNARGS]: the Python source: exact text OLD (exactly once) in fpga/hds307s/$SRC
#     (default $B.py) of a copied tree replaced by NEW, the copy emitted (EMIT) and the tb run on it. EMIT = a module name
#     (default $B; `python -m hds307s.emit EMIT`, artefact EMIT.v), a script path ending in .py (run in the copied tree
#     with the output dir, artefact $B.v; trigger emit_tb.py) or none (no emit: the artefact is the copied tree itself,
#     facade tb_v3.py runs the source under amaranth.sim).
# DCLASS = the CLASS of the damage in flight (a RUNNER may name its log by it).
# Not caught: sed did not apply / dead wire only (dmg), anchor missing / emit failed (srcdmg), no RESULT (both).
# Anchors of every srcdmg line are checked before launch by fpga/verify/dmg_check.py <verify.sh> (sed anchors in the
# emitted Verilog are not: gf_preflight.sh reports 'sed did not apply' at launch).
# After the calls: dmg_done sets DMG = "caught/total" for the VERDICT line and DMG_OK = 1 only when every damage was
# caught; DMARKS = <CLASS><+|-|?> per damage in call order (+ caught, - not caught, ? anchor missing; facade's v3dmg=).
DN=0; DCAUGHT=0; DMARKS=""
# dmg_judge CLASS LABEL "ok bad": the damage line + the count; dmg_miss CLASS LABEL WHY [MARK]: a damage that never ran
dmg_judge() {
  local ok bad; read ok bad <<< "$3"
  echo "damage $DN [$1] ($2): bad=${bad:-0}$([ -n "$ok" ] || echo ' (no RESULT: compile/run failed = not caught)')"
  if [ "${bad:-0}" -gt 0 ]; then DCAUGHT=$((DCAUGHT + 1)); DMARKS="$DMARKS$1+"; else DMARKS="$DMARKS$1-"; fi
}
dmg_miss() { echo "damage $DN [$1] ($2): $3 = not caught"; DMARKS="$DMARKS$1${4:--}"; }
dmg() {
  DN=$((DN + 1)); DCLASS=$1; local f=$O/${B}_dmg$DN.v
  sed "$3" $4 > $f
  if cmp -s $4 $f; then echo "damage $DN [$1] ($2): sed did not apply"; DMARKS="$DMARKS$1?"; return; fi
  # a damaged 'assign W = ..' whose W is read nowhere (Amaranth keeps name wires but inlines their driver) changes nothing:
  # not caught only when EVERY changed line is such a dead assign (one sed may also hit a live line, e.g. a cell input)
  local w l live=0 dead=""; while IFS= read -r l; do
    w=$(printf '%s\n' "$l" | sed -n 's/^> *assign \([A-Za-z_][A-Za-z0-9_$]*\) =.*/\1/p')
    if [ -n "$w" ] && [ "$(grep -cw -- "$w" $f)" -le 2 ]; then dead="$dead $w"; else live=1; fi
  done < <(diff $4 $f | grep '^>')
  [ $live = 0 ] && { dmg_miss "$1" "$2" "${dead# } dead wire(s) only (no reader)"; return; }
  dmg_judge "$1" "$2" "$(${RUNNER:-run} $f "$5")"
}
srcdmg() {
  DN=$((DN + 1)); DCLASS=$1; local T art e=${EMIT:-$B} out=$O/srcdmg$DN; T=$(mktemp -d); cp -r fpga/hds307s "$T/"
  python3 -I fpga/verify/srcdmg.py "$T/hds307s/${SRC:-$B.py}" "$3" "$4" || { dmg_miss "$1" "$2" "anchor missing" "?"; return; }
  case $e in
    none) art=$T ;;
    *.py) mkdir -p $out; art=$out/$B.v; (cd "$T" && $PY $ABS/$e $ABS/$out > /dev/null) || { dmg_miss "$1" "$2" "emit failed"; return; } ;;
    *) mkdir -p $out; art=$out/$e.v; (cd "$T" && $PY -m hds307s.emit $e $ABS/$out > /dev/null) || { dmg_miss "$1" "$2" "emit failed"; return; } ;;
  esac
  dmg_judge "$1" "$2" "$(${RUNNER:-run} $art "$5")"
}
dmg_done() { DMG=$DCAUGHT/$DN; [ $DN -gt 0 ] && [ $DCAUGHT = $DN ] && DMG_OK=1 || DMG_OK=0; }
