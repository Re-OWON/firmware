#!/bin/sh
# Build a nextpnr-himbaechel binary and record its version stamp: md5 of the binary
# with the hash of the uarch sources it was built from and the build time go to toolchain/ext/nextpnr-eg4/stamps.tsv and
# BUILD_DIR/nextpnr-himbaechel.stamp; every flow prints "stamp binary <id> chipdb <id>" (eg4_stamp.py) from them.
#   toolchain/nextpnr_eg4/build_npnr.sh BUILD_DIR [JOBS]       (runs in hds307s/; BUILD_DIR configured as ../docs/23 Setup)
#   copying the binary elsewhere keeps its id (md5). For a binary built another way: eg4_stamp.py record binary FILE
set -e
cd "$(dirname "$0")/../.."
B=$1; J=${2:-8}
[ -d "$B" ] || { echo "build_npnr: no build dir $B" >&2; exit 2; }
cmake --build "$B" -j "$J" > "$B/build_npnr.log" 2>&1 || { grep -E "error" "$B/build_npnr.log" | head -20; echo "build_npnr: BUILD FAILED ($B/build_npnr.log)"; exit 1; }
python3 toolchain/nextpnr_eg4/eg4_stamp.py record binary "$B/nextpnr-himbaechel"
