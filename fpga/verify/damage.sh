# Damage runs, sourced by fpga/verify/<block>/verify.sh after lib.sh and the functions dut and sim.
#
# damages: run every line of $V/damages.tsv (format: fpga/verify/damage.py). A damage is caught only when
#   - the undamaged run of its variant passes,
#   - the damaged design emits, compiles and its simulation ends with a RESULT line and no TIMEOUT line, and
#   - the log holds the line "BAD <expected row>".
# Sets DMG = "caught/total", DMG_OK = 1 when all are caught (and there is at least one), and DMARKS = one mark per damage:
# <id>+ caught, <id>- not caught, <id>? the text to change was not found. <id> = the [X] at the start of the label, else
# the number of the damage.
damages() {
  local n file variant row label id why d t caught=0 total=0 tsv=$V/damages.tsv
  DMARKS=
  python3 -I fpga/verify/damage.py list "$tsv" > "$O/damages.list" || { DMG=0/0; DMG_OK=0; return 0; }
  while IFS=$'\t' read -r n file variant row label <&3; do
    total=$((total + 1)); why=; id=$n; d=$O/dmg$n
    case $label in "["*"]"*) id=${label#"["}; id=${id%%"]"*} ;; esac
    good "$variant"
    if [ -z "${GF_PREFLIGHT:-}" ] && ! simok "$OK" "$BAD"; then why="the undamaged run of variant $variant fails"
    else
      mkdir -p "$d"; cp -r "$BASE/." "$d/"
      t=$(mktemp -d "$O/src.XXXXXX"); cp -r fpga/hds307s "$t/"
      case $file in *.py) why=$(python3 -I fpga/verify/damage.py apply "$tsv" "$n" "$t/hds307s/$file" 2>&1) || true ;; esac
      [ -n "$why" ] || dut "$variant" "$t" "$d" > "$O/dmg$n.emit" 2>&1 || why="emit failed"
      case $file in *.py) ;; *) [ -n "$why" ] || why=$(python3 -I fpga/verify/damage.py apply "$tsv" "$n" "$d/$file" 2>&1) || true ;; esac
      if [ -z "$why" ]; then
        if [ -n "$(sim "$variant" "$d" "dmg$n" 2> "$O/dmg$n.err")" ]; then
          why=$(python3 -I fpga/verify/damage.py caught "$O/dmg$n.log" "$row" 2>&1) || true
        else
          why=$(grep '^void run' "$O/dmg$n.err" | tail -1) || true; why=${why:-void run}
        fi
      fi
    fi
    case $why in
      "") caught=$((caught + 1)); DMARKS="$DMARKS$id+"; echo "damage $n ($label): caught by 'BAD $row'" ;;
      "anchor missing"*) DMARKS="$DMARKS$id?"; echo "damage $n ($label): not caught: $why" ;;
      *) DMARKS="$DMARKS$id-"; echo "damage $n ($label): not caught: $why" ;;
    esac
  done 3< "$O/damages.list"
  DMG=$caught/$total; DMG_OK=0; [ $total = 0 ] || [ $caught != $total ] || DMG_OK=1
}
