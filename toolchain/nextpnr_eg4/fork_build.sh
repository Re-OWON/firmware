#!/bin/sh
# Build the nextpnr EG4 binary from a REF of the nextpnr fork clone (core series + himbaechel/uarch/eg4 are commits of
# the fork).
#   sh toolchain/nextpnr_eg4/fork_build.sh REF TAG [--clone DIR] [--no-chipdb] [--dry]
#   REF     branch / tag / commit of the fork clone (e.g. eg4-uarch, tf-d11, a main tag eg4-445e2a6-N)
#   TAG     [a-z0-9]+; source tree toolchain/ext/nextpnr-eg4/src-TAG, build dir ..../build-TAG, binary
#           toolchain/ext/nextpnr-eg4/snap/fkTAG (+ fkTAG.src lineage); forks.tsv row: bin=fkTAG, tar=fork-version=<VER>
#   --clone DIR  the fork clone (default NPNR_FORK_CLONE or TOOL_FORKS/nextpnr of toolchain/local.env)
#   --no-chipdb  the binary only: needs no chip data (the tools container); fork_chipdb.sh TAG makes the database later
#   --dry   print every command, run none
# VER = `git describe --tags --long --abbrev=8 REF` of the clone (tag-N-g<sha8>; the sha8 is always in it). It is passed to
# cmake as -DCURRENT_GIT_VERSION=VER (nextpnr's version.h; no git needed in the build tree), so `fkTAG --version` prints
# "... (Version VER)". chk_npnr.sh (called by every flow) demands exactly that; fkTAG.src carries `fork-version=VER`.
# Tag scheme: annotated tags eg4-<upstream sha7>-<N> on the fork, N counting accepted states (eg4-445e2a6-1 exists).
# CHIP DATABASE: cmake never gets the chip data. For a REF whose uarch eg4 has its generator, arch_gen (eg4-ec25787-1 and later) step 5 also
# copies the generator, its package himbaechel_dbgen, the files it reads and bbasm to snap/gen-fkTAG/, and step 6 runs
# fork_chipdb.sh, which makes snap/db-fkTAG/ from them and the chip data; forks.tsv row: dbn=db-fkTAG. An older REF makes no chip database.
# env: OLD_BUILD  build dir whose CMakeCache.txt supplies the cmake -D flags (default: first toolchain/ext/nextpnr-eg4/*/CMakeCache.txt, none: fixed flags);
#      JOBS build threads (20).
# Steps ("step i/6 <name>"): 1 resolve REF + VER, 2 source tree = git worktree of the clone at the commit (fresh path only,
# nothing removed or overwritten) + the fix check (the router2 thread-box start fix is an ancestor of REF; it replaces the
# eg4_router2_partfix_1 marker of chk_npnr.sh, which the fork does not print), 3 cmake configure (flags of OLD_BUILD, uarch forced
# to eg4, -DCURRENT_GIT_VERSION), 4 build_npnr.sh BUILD JOBS, 5 copy to snap/ + .src, 6 chk_npnr.sh (version check) + fork_chipdb.sh.
# Last line: `FORK_BUILD DONE <bin> version=<VER>` or `FORK_BUILD FAIL (<step>)`.
cd "$(dirname "$0")/../.." || { echo "FORK_BUILD FAIL (cd)"; exit 1; }
HDS=$PWD
. toolchain/local_env.sh
: "${FORK_NOTES:=$(_le_get FORK_NOTES)}"; [ -z "$FORK_NOTES" ] || grep "^- \[w\] FORK-RIDERS " "$FORK_NOTES"   # what waits for a new build of the fork
REF=; TAG=; DRY=; NODB=; CLONE=${NPNR_FORK_CLONE:-${TOOL_FORKS:-TOOL_FORKS-not-set}/nextpnr}
while [ $# -gt 0 ]; do
  case $1 in
    --dry) DRY=1;;
    --no-chipdb) NODB=1;;
    --clone) shift; CLONE=${1:-};;
    *) if [ -z "$REF" ]; then REF=$1; elif [ -z "$TAG" ]; then TAG=$1; else echo "FORK_BUILD FAIL (usage: extra argument $1)"; exit 1; fi;;
  esac
  shift
done
usage() { echo "usage: fork_build.sh REF TAG [--clone DIR] [--no-chipdb] [--dry]   (TAG = [a-z0-9]+)"; echo "FORK_BUILD FAIL (usage)"; exit 1; }
[ -n "$REF" ] && [ -n "$TAG" ] && [ -n "$CLONE" ] || usage
case $TAG in *[!a-z0-9]*) usage;; esac
EXT=toolchain/ext/nextpnr-eg4
SRC=$EXT/src-$TAG; BLD=$EXT/build-$TAG; SNAP=$EXT/snap; BIN=fk$TAG; GEN=$SNAP/gen-$BIN; CDBD=$SNAP/db-$BIN
JOBS=${JOBS:-20}
N=6
run() { echo "+ $*"; [ -n "$DRY" ] || "$@"; }
fail() { echo "FORK_BUILD FAIL ($1)"; exit 1; }
step() { echo "step $1/$N $2"; }
# the commit that fixes the router2 thread boxes (chk_npnr.sh marker eg4_router2_partfix_1 in the old patch)
FIXSUBJ='router2: start the right / bottom thread boxes at mid + 1'

step 1 "resolve $REF in $CLONE"
if [ -d "$CLONE/.git" ] || [ -f "$CLONE/.git" ]; then
  SHA=$(git -C "$CLONE" rev-parse --verify "$REF^{commit}" 2>/dev/null) || { echo "$REF is no commit of $CLONE"; fail "1 resolve"; }
  VER=$(git -C "$CLONE" describe --tags --long --abbrev=8 "$SHA" 2>/dev/null) || VER=$(git -C "$CLONE" rev-parse --short=8 "$SHA")
  case $VER in *"$(echo "$SHA" | cut -c1-8)"*) ;; *) echo "VER '$VER' does not carry the commit id of $SHA"; fail "1 resolve";; esac
elif [ -n "$DRY" ]; then SHA="<sha-of-$REF>"; VER="<describe-of-$REF>"; echo "(dry: no clone $CLONE)"
else echo "$CLONE is no git clone"; fail "1 resolve"; fi
echo "ref $REF = $SHA, version $VER"
UARCH=himbaechel/uarch/eg4; CDB=
if git -C "$CLONE" cat-file -e "$SHA:$UARCH/gen/arch_gen.py" 2>/dev/null || [ -n "$DRY" ]; then CDB=1; fi
[ -z "$CDB" ] || [ -n "$NODB" ] || [ -n "$DRY" ] || (. toolchain/prjeagle_env.sh) || fail "1 prjeagle"   # before the long build

step 2 "source tree $SRC = worktree of $SHA + fix check"
[ ! -e "$SRC" ] || { echo "$SRC exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$BLD" ] || { echo "$BLD exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$GEN" ] && [ ! -e "$CDBD" ] || { echo "$GEN or $CDBD exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$SNAP/$BIN" ] && [ ! -e "$SNAP/$BIN.src" ] || { echo "$SNAP/$BIN(.src) exists: fresh paths only"; fail "2 source tree"; }
if [ -z "$DRY" ]; then
  [ -n "$(git -C "$CLONE" log --format=%h -1 --grep="$FIXSUBJ" "$SHA")" ] || { echo "$REF lacks the router2 thread-box fix ('$FIXSUBJ')"; fail "2 fix check"; }
else echo "+ git -C $CLONE log -1 --grep='$FIXSUBJ' $SHA   (must find the router2 thread-box fix)"; fi
run git -C "$CLONE" worktree add --detach "$HDS/$SRC" "$SHA" || fail "2 source tree"

step 3 "cmake configure ($BLD, version $VER)"
OB=${OLD_BUILD:-$(ls "$EXT"/*/CMakeCache.txt 2>/dev/null | grep -v "/build-$TAG/" | head -1 | xargs -r dirname)}
CC=$OB/CMakeCache.txt
if [ -f "$CC" ]; then
  # the flags (ARCH, BUILD_PYTHON, USE_IPO, CMAKE_BUILD_TYPE, Eigen3_DIR, Boost) + compilers / GUI / tests
  # switches, each read as KEY:TYPE=VALUE from the old cache; HIMBAECHEL_UARCH is forced to eg4 below
  FL=$(sed -n 's/^\(ARCH\|BUILD_PYTHON\|USE_IPO\|CMAKE_BUILD_TYPE\|Eigen3_DIR\|Boost_DIR\|boost_headers_DIR\|Boost_INCLUDE_DIR\|BUILD_GUI\|BUILD_TESTS\|BUILD_RUST\|CMAKE_C_COMPILER\|CMAKE_CXX_COMPILER\):[A-Z]*=\(.*\)$/-D\1=\2/p' "$CC")
  [ -n "$DRY" ] || for k in ARCH Eigen3_DIR; do printf '%s\n' "$FL" | grep -q "^-D$k=" || { echo "old cache $CC has no $k"; fail "3 cmake"; }; done
elif [ -n "${OLD_BUILD:-}" ]; then echo "no CMakeCache.txt in OLD_BUILD $OLD_BUILD"; fail "3 cmake"
else
  echo "no old build: fixed flags, cmake finds the libraries of the calling shell (nix-shell -p gcc cmake boost eigen)"
  CC=
  FL=$(printf -- '-D%s\n' ARCH=himbaechel CMAKE_BUILD_TYPE=Release USE_IPO=OFF BUILD_PYTHON=OFF BUILD_GUI=OFF BUILD_RUST=OFF BUILD_TESTS=OFF)
fi
# no cmake in the shell: take the cmake of the old build (CMAKE_COMMAND), same store as its compiler/Eigen/Boost
command -v cmake >/dev/null 2>&1 || [ -z "$CC" ] || { CM=$(sed -n 's/^CMAKE_COMMAND:INTERNAL=//p' "$CC"); [ -x "$CM" ] && PATH=$(dirname "$CM"):$PATH && echo "cmake from old cache: $CM"; }
OIFS=$IFS; IFS='
'; set -f; set -- $FL; set +f; IFS=$OIFS   # one -D flag per line (values may hold spaces)
echo "cmake flags from ${CC:-this script}: $* -DHIMBAECHEL_UARCH=eg4 -DCURRENT_GIT_VERSION=$VER"
run cmake -S "$SRC" -B "$BLD" "$@" -DHIMBAECHEL_UARCH=eg4 "-DCURRENT_GIT_VERSION=$VER" || fail "3 cmake configure"

step 4 "build_npnr.sh $BLD $JOBS"
run sh toolchain/nextpnr_eg4/build_npnr.sh "$BLD" "$JOBS" || fail "4 build"

step 5 "snap/$BIN + $BIN.src"
run mkdir -p "$SNAP" || fail "5 snap"
run cp -p "$BLD/nextpnr-himbaechel" "$SNAP/$BIN" || fail "5 snap"
LINE="$BIN = nextpnr fork ref $REF fork-sha=$SHA fork-version=$VER (core series + himbaechel/uarch/eg4 are fork commits, no patch); fork_build.sh TAG=$TAG built $(date -u +%Y-%m-%dT%H:%MZ) from $SRC"
echo "+ echo '<lineage line>' > $SNAP/$BIN.src"; echo "  $LINE"
[ -n "$DRY" ] || echo "$LINE" > "$SNAP/$BIN.src" || fail "5 snap"
if [ -n "$CDB" ]; then
  run mkdir "$GEN" && run cp -pR "$BLD/bba/bbasm" "$SRC/$UARCH/CMakeLists.txt" "$SRC/$UARCH/constids.inc" "$SRC/$UARCH/gfxids.inc" "$SRC/$UARCH/gen" \
    "$SRC/himbaechel/himbaechel_dbgen" "$GEN/" ||
    fail "5 generator"
fi

step 6 "chk_npnr.sh $SNAP/$BIN (--version must name $VER)"
run env NPNR_EXPECT_VERSION="$VER" sh toolchain/nextpnr_eg4/chk_npnr.sh "$SNAP/$BIN" || fail "6 chk_npnr"
[ -z "$CDB" ] || [ -n "$NODB" ] || run sh toolchain/nextpnr_eg4/fork_chipdb.sh "$TAG" || fail "6 chip database"
echo "FORK_BUILD DONE $SNAP/$BIN version=$VER"
