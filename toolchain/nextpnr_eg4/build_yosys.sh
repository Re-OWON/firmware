#!/bin/sh
# yosys fork build: the source is src.tar = the local fork clone at the tag pinned in toolchain/yosys_pin.txt (git archive) + every
# submodule at the commit the tag records (git archive of its checkout), one top directory yosys-src/, sorted, mtime 0, owner 0
# (reproducible; its sha256 is the pin). The nix build takes src.tar as src, so it needs no network: the submodules are fetched once
# in the clone (git -C CLONE submodule update --init --depth 1). Plain stdenv derivation (cmake, release, slang and unit tests
# off, bundled libs on); dependency lists come from nixpkgs yosys. `yosys -V` names "git sha1 <tag>,"; stamp pin.stamp = the pin's data lines.
#   pin selection: env YOSYS_PIN=PATH (default toolchain/yosys_pin.txt); yosys_fork.sh reads the same variable.
#   build directory toolchain/ext/yosys-<tag>: toolchain/ext is shared by all job trees of the build host, so a build of a new
#   base never replaces the yosys that running jobs use.
#   sh toolchain/nextpnr_eg4/build_yosys.sh --patch    write toolchain/ext/yosys-<tag>/src.tar from the clone (pin checked), no build
#   sh toolchain/nextpnr_eg4/build_yosys.sh            build
#   sh toolchain/nextpnr_eg4/build_yosys.sh --check    pin check only (clone tag == pin, base ancestor, src sha == pin), writes nothing
# env: YOSYS_FORK_CLONE (clone, default TOOL_FORKS/yosys-main of toolchain/local.env). With the clone present src.tar is
# regenerated; without it an src.tar copied there by hand is used, its sha256 must equal the pin's.
# REFUSES: a clone whose tag is not the pinned commit, a base that is not an ancestor, a submodule move, a tarball with another sha.
cd "$(dirname "$0")/../.." || exit 1
PIN=${YOSYS_PIN:-toolchain/yosys_pin.txt}
pin() { sed -n "s/^$1=//p" $PIN | head -1; }
TAG=$(pin tag); COMMIT=$(pin commit); BASE=$(pin base); BASEC=$(pin base_commit); WANT=$(pin src_sha256)
[ -n "$TAG" ] && [ -n "$COMMIT" ] && [ -n "$BASE" ] && [ -n "$BASEC" ] && [ -n "$WANT" ] ||
  { echo "BUILD_YOSYS FAIL: incomplete $PIN (needs tag, commit, base, base_commit, src_sha256)"; exit 1; }
ART=src.tar; YF=toolchain/ext/yosys-$TAG
. toolchain/local_env.sh
CL=${YOSYS_FORK_CLONE:-${TOOL_FORKS:-TOOL_FORKS-not-set}/yosys-main}
MODE=${1:-build}
fail() { echo "BUILD_YOSYS FAIL: $*"; exit 1; }
# mksrc OUT: pin checks on the clone, then src.tar (clone at the tag + its submodules at the recorded commits, one dir yosys-src/)
mksrc() {
  [ "$(git -C "$CL" rev-parse --verify "$TAG^{commit}" 2>/dev/null)" = "$COMMIT" ] ||
    fail "REFUSED: tag $TAG of $CL is '$(git -C "$CL" rev-parse --verify "$TAG^{commit}" 2>/dev/null)', pinned $COMMIT ($PIN)"
  [ "$(git -C "$CL" rev-parse --verify "$BASE^{commit}" 2>/dev/null)" = "$BASEC" ] || fail "REFUSED: base $BASE of $CL is not $BASEC"
  git -C "$CL" merge-base --is-ancestor "$BASEC" "$COMMIT" || fail "REFUSED: $BASE is not an ancestor of $TAG"
  [ -z "$(git -C "$CL" diff --submodule=short "$BASEC" "$COMMIT" | grep '^+Subproject')" ] || fail "REFUSED: $TAG moves a submodule vs $BASE"
  umask 022   # the modes in src.tar: the same for root, whose tar would keep those of git archive, and for every user
  _st=$(mktemp -d) || fail "mktemp"
  git -C "$CL" archive --format=tar --prefix=yosys-src/ "$COMMIT" | tar -x --no-same-permissions -C "$_st" || fail "git archive of $TAG"
  git -C "$CL" ls-tree -r "$COMMIT" | awk '$1=="160000" {print $3, $4}' | while read -r _sha _path; do
    [ "$(git -C "$CL/$_path" rev-parse HEAD 2>/dev/null)" = "$_sha" ] ||
      { echo "BUILD_YOSYS FAIL: submodule $_path of $CL is not at the recorded $_sha (run: git -C $CL submodule update --init --depth 1)"; exit 1; }
    mkdir -p "$_st/yosys-src/$_path" && git -C "$CL/$_path" archive --format=tar "$_sha" | tar -x --no-same-permissions -C "$_st/yosys-src/$_path" || exit 1
  done || exit 1
  tar --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner -C "$_st" -cf "$1" yosys-src || fail "tar"
  rm -r "${_st:?}/yosys-src"; rmdir "$_st"
}
psha() { sha256sum < "$1" | cut -d' ' -f1; }
case $MODE in
--check)
  T=$(mktemp -d) || exit 1; mksrc $T/$ART; [ "$(psha $T/$ART)" = "$WANT" ] || fail "REFUSED: $ART of $TAG has sha256 $(psha $T/$ART), pinned $WANT"
  rm "${T:?}/$ART"; rmdir "$T"
  echo "BUILD_YOSYS CHECK OK tag $TAG commit $COMMIT $ART sha256 $WANT ($(git -C "$CL" diff --shortstat "$BASEC" "$COMMIT"))"; exit 0;;
--patch|build) ;;
*) echo "usage: build_yosys.sh [--patch|--check]"; exit 1;;
esac
mkdir -p $YF
# --patch: the clone is required (pin checked in mksrc). build: the clone regenerates the artifact only when it holds the pinned
# commit; any other clone leaves the src.tar that is there, whose sha256 is checked below.
if [ "$MODE" = --patch ]; then
  { [ -d "$CL/.git" ] || [ -f "$CL/.git" ]; } || fail "no clone $CL"
  mksrc $YF/$ART.new && mv $YF/$ART.new $YF/$ART || exit 1
elif [ "$(git -C "$CL" rev-parse --verify "$TAG^{commit}" 2>/dev/null)" = "$COMMIT" ]; then
  mksrc $YF/$ART.new && mv $YF/$ART.new $YF/$ART || exit 1
else
  echo "BUILD_YOSYS: clone $CL lacks $TAG at the pin, using the present $YF/$ART (sha checked)"
fi
[ -s $YF/$ART ] || fail "no $YF/$ART and no clone $CL (build_yosys.sh --patch writes it on a machine with the clone)"
[ "$(psha $YF/$ART)" = "$WANT" ] || fail "REFUSED: $YF/$ART has sha256 $(psha $YF/$ART), pinned $WANT"
[ "$MODE" = --patch ] && { echo "BUILD_YOSYS PATCH OK $YF/$ART tag $TAG sha256 $WANT"; exit 0; }
P=$PWD/$YF/$ART
# plain stdenv build of src.tar (no network: every submodule is inside the tarball); the nixpkgs yosys only lends its dependency lists
nix-build -E "with import <nixpkgs> {}; stdenv.mkDerivation { pname = \"yosys-fork\"; version = \"$TAG\"; src = $P; doCheck = false;
    nativeBuildInputs = yosys.nativeBuildInputs ++ [ cmake pkg-config bison flex python3 ]; buildInputs = yosys.buildInputs;
    cmakeFlags = [ \"-DCMAKE_BUILD_TYPE=Release\" \"-DYOSYS_ENABLE_UNIT_TESTS=OFF\" \"-DYOSYS_WITHOUT_SLANG=ON\" \"-DYOSYS_USE_BUNDLED_LIBS=ON\" \"-DYOSYS_CHECKOUT_INFO:STRING=$TAG\" ]; }" \
    -o $YF/result 2>&1 | tail -20
Y=$YF/result/bin/yosys; [ -x $Y ] || fail "no $Y"
$Y -V | grep -q "git sha1 $TAG," || fail "$Y -V does not name 'git sha1 $TAG,' (got: $($Y -V))"
$Y -h synth_anlogic | grep -q -- '^ *-eg4$' || fail "no -eg4 in synth_anlogic -h"
grep -v '^#' $PIN > $YF/pin.stamp
echo "BUILD_YOSYS OK $($Y -V) $(readlink -f $Y) pin=$TAG $COMMIT"
