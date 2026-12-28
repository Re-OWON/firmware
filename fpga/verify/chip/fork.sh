# Reader of the nextpnr fork table fpga/verify/chip/forks.tsv, sourced by sh / bash scripts (cwd =
# the tree root):
#   . fpga/verify/chip/fork.sh
#   fork_get FORK COLUMN       value of COLUMN (header name of forks.tsv) for the fork name; status 1 if there is no such fork
#   fork_get_bin BIN COLUMN    same, the row found by its binary name (w17fd34o)
#   fork_default               the PNR_FORK default fork (the row with default=1)
#   fork_names                 all fork names, one line, space separated
#   fork_resolve FORK          sets DBN, exports BIN and TAR (what pnr.sh, eg4_nlflow.sh and regress_td.sh use); status 1 if unknown
FORKS_TSV=${FORKS_TSV:-fpga/verify/chip/forks.tsv}
_fork_col() {   # $1 = key column, $2 = key value, $3 = wanted column
  awk -F'\t' -v kc="$1" -v kv="$2" -v wc="$3" '
    /^#/ || !NF { next }
    !hdr { for (i = 1; i <= NF; i++) h[$i] = i; hdr = 1; next }
    $(h[kc]) == kv { if (!(wc in h)) { print "fork.sh: no column " wc " in " FILENAME > "/dev/stderr"; exit }; print $(h[wc]); found = 1; exit }
    END { exit !found }' "$FORKS_TSV"
}
fork_get() { _fork_col fork "$1" "$2"; }
fork_get_bin() { _fork_col bin "$1" "$2"; }
fork_default() { _fork_col default 1 fork; }
fork_names() { awk -F'\t' '/^#/ || !NF { next } !hdr { hdr = 1; next } { printf "%s%s", sep, $1; sep = " " } END { print "" }' "$FORKS_TSV"; }
fork_resolve() {
  DBN=$(fork_get "$1" dbn) && BIN=$(fork_get "$1" bin) && TAR=$(fork_get "$1" tar) || return 1
  export BIN TAR
}
