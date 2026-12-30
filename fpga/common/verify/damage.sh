# Damage runs, sourced by fpga/*/verify/<block>/verify.sh after lib.sh and the functions dut and sim.
# `damages` runs every line of $V/damages.tsv (format: fpga/common/verify/README.md, "Damages"). A damage
# is caught only when the undamaged run of its variant passes, the damaged design emits and
# compiles, and the log of its simulation holds the line "BAD <expected row>" with no TIMEOUT before
# it. The simulation ends at that line; one without it runs to its end.
# The argument of verify.sh: none = undamaged runs and damages; `undamaged` = never a damage, only a
# look whether each finds its text; `damages` = only the damages and the undamaged runs that judge
# them. checks.sh says whether the damages have to run.
MODE=both
case $#:${1:-} in 0:) ;; 1:undamaged | 1:damages) MODE=$1 ;; *) echo "verify.sh: '$*': only undamaged or damages" >&2; exit 2 ;; esac

# damage_run N FILE VARIANT ROW: one damage; prints why it is not caught, nothing when it is caught
damage_run() {
  local n=$1 file=$2 variant=$3 row=$4 d=$O/dmg$1 tsv=$V/damages.tsv why= t STOP_ROW=$4
  mkdir -p "$d"; cp -r "$BASE/." "$d/"
  t=$(src_copy "$O")
  case $file in *.py) why=$(python3 -I fpga/common/verify/damage.py apply "$tsv" "$n" "$(module_path "$t" "$file")" 2>&1) || true ;; esac
  [ -n "$why" ] || dut "$variant" "$t" "$d" > "$O/dmg$n.emit" 2>&1 || why="emit failed"
  case $file in *.py) ;; *) [ -n "$why" ] || why=$(python3 -I fpga/common/verify/damage.py apply "$tsv" "$n" "$d/$file" 2>&1) || true ;; esac
  if [ -z "$why" ]; then
    if [ -n "$(sim "$variant" "$d" "dmg$n" 2> "$O/dmg$n.err")" ]; then
      why=$(python3 -I fpga/common/verify/damage.py caught "$O/dmg$n.log" "$row" 2>&1) || true
    else
      why=$(grep '^void run' "$O/dmg$n.err" | tail -1) || true; why=${why:-void run}
    fi
  fi
  echo "$why"
}

# goods_of LIST: the undamaged runs of the variants in LIST (output of damage.py list) that were not
# made yet
goods_of() {
  local v; local -a need=()
  for v in $(cut -f3 "$1" | sort -u); do case $GOOD in *" $v "*) ;; *) need+=("$v") ;; esac; done
  [ ${#need[@]} = 0 ] || goods "${need[@]}"
}

# damage_texts: no damage runs. DMG_OK = 1 when the undamaged run of every variant of the table
# passes and every damage finds its text in the design (a change of the design can take it away)
damage_texts() {
  local v
  DMG=not-run; DMARKS=not-run; DMG_OK=1
  goods_of "$O/damages.all"
  for v in $(cut -f3 "$O/damages.all" | sort -u); do good "$v"; simok "$OK" "$BAD" || DMG_OK=0; done
  python3 -I fpga/common/verify/damage.py fit "$V/damages.tsv" fpga "$O/good" || DMG_OK=0
}

# damages_only: stands before the undamaged runs of a verify.sh. After `verify.sh damages` it runs
# the damages and ends the script with their verdict: sim=not-run, no synthesis.
damages_only() {
  local r=FAIL
  [ $MODE = damages ] || return 0
  damages; [ "$DMG_OK" != 1 ] || r=PASS
  LUT=0 FF=0 BRAM=0 B32K=0 MULT=0 DEPTH= SYNF=" synth=not-run"
  verdict $r "sim=not-run dmg=$DMG"
}

# damages: runs the table. DMG_JOBS (environment, default 1) damages run at the same time; each
# writes only its own $O/dmg<n>* files and its own copy of the package. The report comes at the
# end, in the order of the table; before that, $O/dmg<n>.why exists for each damage that is done
# (empty = caught). DMG_PART=<k>/<n> (environment, default 1/1): only every n-th damage, from the
# k-th on; the runs 1/n to n/n have each damage once. Such a run is judged by its own damages, and
# its verdict names the part. Sets DMG = "caught/total", DMG_OK = 1 when all are caught (and there
# is at least one), and DMARKS = one mark per damage: <id>+ caught, <id>- not caught, <id>? the text
# to change was not found. <id> = the [X] at the start of the label, else the number of the damage.
# After `verify.sh undamaged`: damage_texts instead.
damages() {
  local n file variant row label id why caught=0 total=0 running=0 part=${DMG_PART:-1/1}
  DMARKS=
  [[ $part =~ ^([1-9][0-9]*)/([1-9][0-9]*)$ ]] && [ "${BASH_REMATCH[1]}" -le "${BASH_REMATCH[2]}" ] ||
    { echo "DMG_PART='$part': need <k>/<n> with k from 1 to n" >&2; exit 2; }
  bash fpga/common/verify/checks.sh "$B"
  python3 -I fpga/common/verify/damage.py list "$V/damages.tsv" > "$O/damages.all" || { DMG=0/0; DMG_OK=0; return 0; }
  if [ $MODE = undamaged ]; then damage_texts; return 0; fi
  awk -v k="${BASH_REMATCH[1]}" -v n="${BASH_REMATCH[2]}" 'NR % n == k % n' "$O/damages.all" > "$O/damages.list"
  goods_of "$O/damages.list"
  while IFS=$'\t' read -r n file variant row label <&3; do
    good "$variant"; rm -f "$O/dmg$n.why"
    if [ -z "${GF_PREFLIGHT:-}" ] && ! simok "$OK" "$BAD"; then
      echo "the undamaged run of variant $variant fails" > "$O/dmg$n.why"; continue
    fi
    if [ $running -ge "${DMG_JOBS:-1}" ]; then wait -n || true; running=$((running - 1)); fi
    { damage_run "$n" "$file" "$variant" "$row" > "$O/dmg$n.part" && mv "$O/dmg$n.part" "$O/dmg$n.why"; } < /dev/null &
    running=$((running + 1))
  done 3< "$O/damages.list"
  wait
  while IFS=$'\t' read -r n file variant row label <&3; do
    total=$((total + 1)); id=$n
    case $label in "["*"]"*) id=${label#"["}; id=${id%%"]"*} ;; esac
    if [ -f "$O/dmg$n.why" ]; then why=$(cat "$O/dmg$n.why"); else why="the run ended without a result"; fi
    case $why in
      "") caught=$((caught + 1)); DMARKS="$DMARKS$id+"; echo "damage $n ($label): caught by 'BAD $row'" ;;
      "anchor missing"*) DMARKS="$DMARKS$id?"; echo "damage $n ($label): not caught: $why" ;;
      *) DMARKS="$DMARKS$id-"; echo "damage $n ($label): not caught: $why" ;;
    esac
  done 3< "$O/damages.list"
  DMG=$caught/$total; DMG_OK=0; [ $total = 0 ] || [ $caught != $total ] || DMG_OK=1
  [ -z "${DMG_PART:-}" ] || DMG="$DMG part=$part"
}
