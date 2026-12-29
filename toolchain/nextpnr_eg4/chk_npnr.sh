#!/bin/sh
# refuse a nextpnr binary that is not the expected build (stale binary guard).
#   toolchain/nextpnr_eg4/chk_npnr.sh NPNR [EXPECT_VERSION]      exit 0 = ok, 1 = refused (message on stderr)
# Fork binaries (fork_build.sh, TF-D17): the expected version is EXPECT_VERSION, else env NPNR_EXPECT_VERSION (pnr.sh: the
# `tar` token fork-version=VER of forks.tsv), else the `fork-version=VER` token of NPNR.src. `NPNR --version` must print
# VER ("... (Version VER)", nextpnr -DCURRENT_GIT_VERSION = git describe --tags --long of the fork ref); else REFUSED, no
# override (a mismatch = a binary of another fork ref than the one named). When both a request and the .src token exist
# they must agree. The router2 partfix marker is not checked then: fork_build.sh proves the fix commit is an ancestor of the ref.
# Historic binaries (w17*, no fork-version): each required fix leaves a marker string in the binary (a log text that the
# compiler keeps). Add a line per new fix. EG4_NPNR_STALE_OK=1: warn only (marker check only).
#   eg4_router2_partfix_1  router2 thread boxes start at mid + 1: without it TD oracle t_iogclk spins in router2
#                          for > 900 s and t_io routes clock tracks through the fabric (1.78 ns skew, hold
#                          error), ../docs/23 "[c34]"
B=$1
[ -f "$B" ] || { echo "chk_npnr: $B not found" >&2; exit 1; }
case $B in */*) ;; *) B=./$B;; esac   # a bare name must run as a file, not via PATH
EXP=${2:-${NPNR_EXPECT_VERSION:-}}
SRCV=$(sed -n 's/.*fork-version=\([^ ]*\).*/\1/p' "$B.src" 2>/dev/null | head -1)
if [ -n "$EXP" ] || [ -n "$SRCV" ]; then
  [ -z "$EXP" ] || [ -z "$SRCV" ] || [ "$EXP" = "$SRCV" ] || { echo "chk_npnr: REFUSED: $B.src names fork-version=$SRCV but $EXP is expected" >&2; exit 1; }
  [ -n "$EXP" ] || EXP=$SRCV
  GOT=$("$B" --version 2>&1 | head -3)
  case $GOT in
    *"(Version $EXP)"*) exit 0;;
  esac
  echo "chk_npnr: REFUSED: $B --version does not name the expected fork version '$EXP' (got: $(echo "$GOT" | tr '\n' ' ')); rebuild it with toolchain/nextpnr_eg4/fork_build.sh REF TAG" >&2
  exit 1
fi
miss=
for m in eg4_router2_partfix_1; do
  grep -aq "$m" "$B" || miss="$miss $m"
done
[ -z "$miss" ] && exit 0
# binaries built with the fix before the marker existed are listed by md5 in npnr_partfix_ok.txt (an md5 list, because a
# file-time rule is defeated by a cp without -p)
if [ "$miss" = " eg4_router2_partfix_1" ] && grep -q "^$(md5sum < "$B" | cut -c1-32) " "$(dirname "$0")/npnr_partfix_ok.txt" 2>/dev/null; then
  echo "chk_npnr: WARNING: $B has no partfix marker but is a listed post-fix build (npnr_partfix_ok.txt); rebuild to get the marker" >&2
  exit 0
fi
echo "chk_npnr: $B is STALE: built without$miss (see the list in toolchain/nextpnr_eg4/chk_npnr.sh); rebuild it with toolchain/nextpnr_eg4/fork_build.sh REF TAG from the nextpnr fork" >&2
[ -n "$EG4_NPNR_STALE_OK" ] && { echo "chk_npnr: EG4_NPNR_STALE_OK set: continuing with a stale binary" >&2; exit 0; }
exit 1
