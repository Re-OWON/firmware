#!/bin/bash
# Fetches and builds the tools of toolchain/ci/fpga_image.sh that hold no chip data, on a machine that has none of them.
#   [JOBS=<n>] bash toolchain/ci/image_tools.sh TOOLS_DIR      (cwd = the directory that holds toolchain/, fresh clone)
# Reads  the pins: toolchain/*_pin.txt, nixpkgs of toolchain/ci/tools.pin, the default row of fpga/common/flow/forks.tsv.
# Writes TOOLS_DIR (new): the clones and venv/ (Amaranth); toolchain/ext: yosys, nextpnr and the generator of its chip
#        database (toolchain/nextpnr_eg4/fork_chipdb.sh makes that from the chip data); toolchain/local.env.
# Needs  git, python3 with venv, and nix (single user or a daemon that this user may use, or sudo).
# Last line: IMAGE_TOOLS DONE. Exit: 0 = built, 1 = a step failed, 2 = usage.
set -euo pipefail
[ $# = 1 ] && [ ! -e "$1" ] || { sed -n '3p' "$0" >&2; exit 2; }
[ ! -e toolchain/local.env ] || { echo "toolchain/local.env exists: this script is for a fresh clone" >&2; exit 2; }
mkdir -p "$1" toolchain/ext/nextpnr-eg4; TOOLS=$(cd "$1" && pwd)
pin() { sed -n "s/^$2=//p" "$1" | head -1; }
clone() {   # $1 = repository, $2 = directory, $3 = commit or tag; the history is needed, old file contents are not
  git clone --quiet --filter=blob:none --no-checkout "https://github.com/Re-OWON/$1.git" "$TOOLS/$2"
  git -C "$TOOLS/$2" checkout --quiet --detach "$3"
}

clone prjeagle prjeagle "$(head -1 toolchain/prjeagle_pin.txt)"
clone yosys-eg4 yosys-main "$(pin toolchain/yosys_pin.txt tag)"
git -C "$TOOLS/yosys-main" submodule --quiet update --init --depth 1
. fpga/common/flow/fork.sh
FORK=$(fork_default); BIN=$(fork_get "$FORK" bin); VERSION=$(fork_get "$FORK" tar)   # fork-version=<tag>-<n>-g<commit>
clone nextpnr-eg4 nextpnr "${VERSION##*-g}"
echo "TOOL_FORKS=$TOOLS" > toolchain/local.env
echo "IMAGE_TOOLS clones done after $SECONDS s"

python3 -m venv "$TOOLS/venv"
A=toolchain/amaranth_pin.txt
"$TOOLS/venv/bin/pip" install --quiet -r fpga/requirements.txt "amaranth @ git+$(pin $A url)@$(pin $A commit)"

# Every compiler and library comes from the pinned nixpkgs revision.
NIX_PATH=nixpkgs=https://github.com/NixOS/nixpkgs/archive/$(pin toolchain/ci/tools.pin nixpkgs).tar.gz; export NIX_PATH
# Ubuntu's nix-bin makes neither /nix nor a daemon. This user then owns the store; without /nix/var/nix, nix would take
# a store below $HOME, whose paths do not exist for a build.
[ -w /nix/var/nix/db ] || [ -S /nix/var/nix/daemon-socket/socket ] ||
  { sudo mkdir -p /nix/var/nix && sudo chown -R "$(id -u)" /nix; }
sh toolchain/nextpnr_eg4/build_yosys.sh
echo "IMAGE_TOOLS yosys done after $SECONDS s"
nix-shell -p gcc cmake gnumake python3 git boost eigen --run \
  "JOBS=${JOBS:-$(nproc)} sh toolchain/nextpnr_eg4/fork_build.sh ${VERSION##*-g} ${BIN#fk} --no-chipdb"
echo "IMAGE_TOOLS nextpnr done after $SECONDS s"
[ -x "toolchain/ext/nextpnr-eg4/snap/$BIN" ]
echo "IMAGE_TOOLS DONE"
