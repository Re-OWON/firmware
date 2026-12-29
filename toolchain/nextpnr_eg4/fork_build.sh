#!/bin/sh
# Build the nextpnr EG4 binary from a REF of the nextpnr fork clone (core series + himbaechel/uarch/eg4 are commits of
# the fork: no core patch, no uarch symlink; the old recipe upstream + nextpnr_eg4_core.patch + owonre uarch is git history,
# commit before the TF-D17 drop; it built the historic binaries w17*).
#   toolchain/gf.sh run -j -n NAME -- sh toolchain/nextpnr_eg4/fork_build.sh REF TAG [--clone DIR] [--dry]
#   REF     branch / tag / commit of the fork clone (e.g. eg4-uarch, tf-d11, a main tag eg4-445e2a6-N)
#   TAG     [a-z0-9]+; source tree toolchain/ext/nextpnr-eg4/src-TAG, build dir ..../build-TAG, binary
#           toolchain/ext/nextpnr-eg4/snap/fkTAG (+ fkTAG.src lineage); forks.tsv row: bin=fkTAG, tar=fork-version=<VER>
#   --clone DIR  the fork clone (default NPNR_FORK_CLONE or TOOL_FORKS/nextpnr of toolchain/local.env;
#           on gf the same absolute path, rsynced by the launcher)
#   --dry   print every command, run none
# VER = `git describe --tags --long --abbrev=8 REF` of the clone (tag-N-g<sha8>; the sha8 is always in it). It is passed to
# cmake as -DCURRENT_GIT_VERSION=VER (nextpnr's version.h; no git needed in the build tree), so `fkTAG --version` prints
# "... (Version VER)". chk_npnr.sh (called by every flow) demands exactly that; fkTAG.src carries `fork-version=VER`.
# Tag scheme (main): annotated tags eg4-<upstream sha7>-<N> on the fork, N counting accepted states (eg4-445e2a6-1 exists).
# FORK CHIPDB (TF-D13-CHIPDB): a REF whose himbaechel/uarch/eg4/CMakeLists.txt knows HIMBAECHEL_EG4_DB_DIR (eg4-ec25787-1 and later)
# generates its chip database at build time (gen/arch_gen.py from the prjeagle eagle_20 db). Then step 3 adds -DHIMBAECHEL_EG4_DB_DIR=
# $PRJEAGLE_DB -DHIMBAECHEL_EG4_PRJEAGLE=$PRJEAGLE (toolchain/prjeagle_env.sh: the pinned clone + its db; REFUSES at another commit)
# -DHIMBAECHEL_EG4_CHIPDB_SHA1=<the pin of the ref's own CMakeLists.txt> (the build fails when the generated .bba has another sha1),
# step 4 also builds the target nextpnr-himbaechel-eg4-chipdb, step 5 copies chipdb-eg4x20.bin + eg4x20_meta.json to
# snap/db-fkTAG/ (+ chipdb.src: the `fork-chipdb` line with bin / meta / bba sha1, read by chk_chipdb.py) and adds the same line
# to fkTAG.src; forks.tsv row: dbn=db-fkTAG. An older REF keeps the snapshot chipdb (snap/db-f92h2 of eg4_chipdb.py).
# env: OLD_BUILD  build dir whose CMakeCache.txt supplies the cmake -D flags (default: first toolchain/ext/nextpnr-eg4/*/CMakeCache.txt);
#      JOBS build threads (20).
# Steps ("step i/6 <name>"): 1 resolve REF + VER, 2 source tree = git worktree of the clone at the commit (fresh path only,
# nothing removed or overwritten) + the fix check (the router2 thread-box start fix is an ancestor of REF; it replaces the
# eg4_router2_partfix_1 marker of chk_npnr.sh, which the fork does not print), 3 cmake configure (flags of OLD_BUILD, uarch forced
# to eg4, -DCURRENT_GIT_VERSION), 4 build_npnr.sh BUILD JOBS, 5 copy to snap/ + .src, 6 chk_npnr.sh (version check).
# Last line: `FORK_BUILD DONE <bin> version=<VER>[ chipdb=<dir>]` or `FORK_BUILD FAIL (<step>)`.
cd "$(dirname "$0")/../.." || { echo "FORK_BUILD FAIL (cd)"; exit 1; }
HDS=$PWD
. toolchain/local_env.sh
REF=; TAG=; DRY=; CLONE=${NPNR_FORK_CLONE:-${TOOL_FORKS:-TOOL_FORKS-not-set}/nextpnr}
while [ $# -gt 0 ]; do
  case $1 in
    --dry) DRY=1;;
    --clone) shift; CLONE=${1:-};;
    *) if [ -z "$REF" ]; then REF=$1; elif [ -z "$TAG" ]; then TAG=$1; else echo "FORK_BUILD FAIL (usage: extra argument $1)"; exit 1; fi;;
  esac
  shift
done
usage() { echo "usage: fork_build.sh REF TAG [--clone DIR] [--dry]   (TAG = [a-z0-9]+)"; echo "FORK_BUILD FAIL (usage)"; exit 1; }
[ -n "$REF" ] && [ -n "$TAG" ] && [ -n "$CLONE" ] || usage
case $TAG in *[!a-z0-9]*) usage;; esac
EXT=toolchain/ext/nextpnr-eg4
SRC=$EXT/src-$TAG; BLD=$EXT/build-$TAG; SNAP=$EXT/snap; BIN=fk$TAG; CDBD=$SNAP/db-$BIN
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
# fork chipdb mode: the ref's own CMakeLists generates the chip database (see the header)
CDB=; PIN=
CML=$(git -C "$CLONE" show "$SHA:himbaechel/uarch/eg4/CMakeLists.txt" 2>/dev/null)
case $CML in *HIMBAECHEL_EG4_DB_DIR*) CDB=1
  PIN=$(printf '%s\n' "$CML" | sed -n 's/^set(HIMBAECHEL_EG4_CHIPDB_SHA1 "\([0-9a-f]*\)".*/\1/p' | head -1)
  [ "${#PIN}" = 40 ] || { echo "no 40-digit HIMBAECHEL_EG4_CHIPDB_SHA1 default in the CMakeLists.txt of $REF (got '$PIN')"; fail "1 resolve"; };;
esac
if [ -n "$CDB" ]; then
  if [ -n "$DRY" ]; then
    PRJEAGLE=${PRJEAGLE:-${TOOL_FORKS:-TOOL_FORKS-not-set}/prjeagle}
    PRJEAGLE_DB=${PRJEAGLE_DB:-$HDS/toolchain/ext/prjeagle_db/$(cut -c1-12 "$HDS/toolchain/prjeagle_pin.txt" | head -1)/eagle_20}
    echo "(dry: prjeagle_env.sh not sourced; on gf it refuses unless $PRJEAGLE is at the pin of toolchain/prjeagle_pin.txt)"
  else
    . toolchain/prjeagle_env.sh || fail "1 prjeagle pin"
    PRJEAGLE_DB=$(cd "$PRJEAGLE_DB" && pwd) || fail "1 prjeagle db"   # absolute: the generator runs in the build dir
  fi
  echo "fork chipdb mode: generated from $PRJEAGLE_DB with prjeagle $PRJEAGLE, bba sha1 pin $PIN (CMakeLists.txt of $REF)"
fi

step 2 "source tree $SRC = worktree of $SHA + fix check"
[ ! -e "$SRC" ] || { echo "$SRC exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$BLD" ] || { echo "$BLD exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$CDBD" ] || { echo "$CDBD exists: fresh paths only (pick a new TAG)"; fail "2 source tree"; }
[ ! -e "$SNAP/$BIN" ] && [ ! -e "$SNAP/$BIN.src" ] || { echo "$SNAP/$BIN(.src) exists: fresh paths only"; fail "2 source tree"; }
if [ -z "$DRY" ]; then
  [ -n "$(git -C "$CLONE" log --format=%h -1 --grep="$FIXSUBJ" "$SHA")" ] || { echo "$REF lacks the router2 thread-box fix ('$FIXSUBJ')"; fail "2 fix check"; }
else echo "+ git -C $CLONE log -1 --grep='$FIXSUBJ' $SHA   (must find the router2 thread-box fix)"; fi
run git -C "$CLONE" worktree add --detach "$HDS/$SRC" "$SHA" || fail "2 source tree"

step 3 "cmake configure ($BLD, version $VER)"
OB=${OLD_BUILD:-$(ls "$EXT"/*/CMakeCache.txt 2>/dev/null | grep -v "/build-$TAG/" | head -1 | xargs -r dirname)}
CC=$OB/CMakeCache.txt
if [ ! -f "$CC" ]; then
  [ -n "$DRY" ] || { echo "no CMakeCache.txt of the old build ($OB): set OLD_BUILD"; fail "3 cmake"; }
  echo "(dry: no old CMakeCache.txt here; on gf the -D flags come from it)"; CC=/dev/null
fi
# the flags of docs/23 'Setup' (ARCH, BUILD_PYTHON, USE_IPO, CMAKE_BUILD_TYPE, Eigen3_DIR, Boost) + compilers / GUI / tests
# switches, each read as KEY:TYPE=VALUE from the old cache; HIMBAECHEL_UARCH is forced to eg4 below
FL=$(sed -n 's/^\(ARCH\|BUILD_PYTHON\|USE_IPO\|CMAKE_BUILD_TYPE\|Eigen3_DIR\|Boost_DIR\|boost_headers_DIR\|Boost_INCLUDE_DIR\|BUILD_GUI\|BUILD_TESTS\|BUILD_RUST\|CMAKE_C_COMPILER\|CMAKE_CXX_COMPILER\):[A-Z]*=\(.*\)$/-D\1=\2/p' "$CC")
if [ -z "$DRY" ]; then
  for k in ARCH Eigen3_DIR; do printf '%s\n' "$FL" | grep -q "^-D$k=" || { echo "old cache $CC has no $k"; fail "3 cmake"; }; done
fi
# gf.sh run's nix-shell has no cmake: take the cmake of the old build (CMAKE_COMMAND), same store as its compiler/Eigen/Boost
command -v cmake >/dev/null 2>&1 || { CM=$(sed -n 's/^CMAKE_COMMAND:INTERNAL=//p' "$CC"); [ -x "$CM" ] && PATH=$(dirname "$CM"):$PATH && echo "cmake from old cache: $CM"; }
OIFS=$IFS; IFS='
'; set -f; set -- $FL; set +f; IFS=$OIFS   # one -D flag per line (values may hold spaces)
CDBFL=; [ -z "$CDB" ] || CDBFL="-DHIMBAECHEL_EG4_DB_DIR=$PRJEAGLE_DB -DHIMBAECHEL_EG4_PRJEAGLE=$PRJEAGLE -DHIMBAECHEL_EG4_CHIPDB_SHA1=$PIN"
echo "cmake flags from $CC: $* -DHIMBAECHEL_UARCH=eg4 -DCURRENT_GIT_VERSION=$VER $CDBFL"
# $CDBFL unquoted: three -D words without spaces (paths of the pinned clone / db)
run cmake -S "$SRC" -B "$BLD" "$@" -DHIMBAECHEL_UARCH=eg4 "-DCURRENT_GIT_VERSION=$VER" $CDBFL || fail "3 cmake configure"

step 4 "build_npnr.sh $BLD $JOBS"
run sh toolchain/nextpnr_eg4/build_npnr.sh "$BLD" "$JOBS" || fail "4 build"
CDB_BIN=$BLD/share/himbaechel/eg4/chipdb-eg4x20.bin; CDB_BBA=$BLD/himbaechel/uarch/eg4/chipdb-eg4x20.bba; CDB_META=$BLD/himbaechel/uarch/eg4/eg4x20_meta.json
if [ -n "$CDB" ]; then   # the chipdb target (build_npnr.sh builds all; this makes the outputs explicit and stops here if one is missing)
  run cmake --build "$BLD" --target nextpnr-himbaechel-eg4-chipdb -j "$JOBS" || fail "4 chipdb build"
  if [ -z "$DRY" ]; then for f in "$CDB_BIN" "$CDB_BBA" "$CDB_META"; do [ -f "$f" ] || { echo "missing $f"; fail "4 chipdb outputs"; }; done; fi
fi

step 5 "snap/$BIN + $BIN.src"
run mkdir -p "$SNAP" || fail "5 snap"
run cp -p "$BLD/nextpnr-himbaechel" "$SNAP/$BIN" || fail "5 snap"
LINE="$BIN = nextpnr fork ref $REF fork-sha=$SHA fork-version=$VER (core series + himbaechel/uarch/eg4 are fork commits, no patch); fork_build.sh TAG=$TAG built $(date -u +%Y-%m-%dT%H:%MZ) from $SRC"
echo "+ echo '<lineage line>' > $SNAP/$BIN.src"; echo "  $LINE"
[ -n "$DRY" ] || echo "$LINE" > "$SNAP/$BIN.src" || fail "5 snap"
if [ -n "$CDB" ]; then
  run mkdir "$CDBD" || fail "5 chipdb dir"
  run cp -p "$CDB_BIN" "$CDBD/chipdb-eg4x20.bin" || fail "5 chipdb copy"
  run cp -p "$CDB_META" "$CDBD/eg4x20_meta.json" || fail "5 chipdb copy"
  if [ -z "$DRY" ]; then
    S1() { sha1sum < "$1" | cut -c1-40; }
    BBA1=$(S1 "$CDB_BBA"); [ "$BBA1" = "$PIN" ] || { echo "generated .bba sha1 $BBA1 != pin $PIN"; fail "5 chipdb sha1"; }
    CLINE="fork-chipdb ref=$REF fork-sha=$SHA fork-version=$VER bin-sha1=$(S1 "$CDBD/chipdb-eg4x20.bin") meta-sha1=$(S1 "$CDBD/eg4x20_meta.json") bba-sha1=$BBA1 pin-sha1=$PIN prjeagle=$(git -C "$PRJEAGLE" rev-parse HEAD) eagle-db=$PRJEAGLE_DB built=$(date -u +%Y-%m-%dT%H:%MZ)"
    echo "$CLINE" > "$CDBD/chipdb.src" || fail "5 chipdb.src"
    echo "$BIN chipdb: $CDBD/chipdb-eg4x20.bin $(echo "$CLINE" | sed 's/^fork-chipdb [^ ]* [^ ]* [^ ]* //')" >> "$SNAP/$BIN.src" || fail "5 snap"
    echo "$CLINE"
  else echo "+ <fork-chipdb line (bin / meta / bba sha1, pin $PIN)> > $CDBD/chipdb.src and as 2nd line of $SNAP/$BIN.src"; fi
fi

step 6 "chk_npnr.sh $SNAP/$BIN (--version must name $VER)"
run env NPNR_EXPECT_VERSION="$VER" sh toolchain/nextpnr_eg4/chk_npnr.sh "$SNAP/$BIN" || fail "6 chk_npnr"
[ -z "$CDB" ] || run python3 -I toolchain/nextpnr_eg4/chk_chipdb.py "$CDBD/eg4x20_meta.json" || fail "6 chk_chipdb"
echo "FORK_BUILD DONE $SNAP/$BIN version=$VER${CDB:+ chipdb=$CDBD}"
