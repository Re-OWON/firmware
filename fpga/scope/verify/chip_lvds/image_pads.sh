#!/usr/bin/env bash
# The pads of a built image of the LVDS board, from its bits: pad_bits.py (every pin as in the reference image) and
# lane_ipclk.py (no lane on another word clock). Both run, also after a fault of the first. From the directory that
# holds fpga/ and toolchain/:
#   HDS_BOARD=hds2102_ls|lvds_pads bash fpga/scope/verify/chip_lvds/image_pads.sh FRAMES REFERENCE_FRAMES
# Reads two frames.bin of `python3 -m prjeagle.bitfile FPGA.bin --dump DIR`; pad_bits.py checks the sha256 of the reference.
# Writes no file. Last line: VERDICT image_pads PASS|FAIL board=.. pad_bits=.. lane_ipclk=.. frames_sha256=..
# Exit code 0 = PASS, 1 = FAIL, 2 = usage or no prjeagle.
set -u
[ $# = 2 ] && [ -f "$1" ] && [ -f "$2" ] && [ -n "${HDS_BOARD:-}" ] || { sed -n '5p' "$0" >&2; exit 2; }
. toolchain/prjeagle_env.sh || exit 2
export HDS_BOARD
bits=PASS lanes=PASS
python3 fpga/boards/lvds_pads/pad_bits.py "$1" "$2" || bits=FAIL
python3 fpga/scope/verify/chip_lvds/lane_ipclk.py "$1" || lanes=FAIL
[ $bits$lanes = PASSPASS ] && all=PASS || all=FAIL
echo "VERDICT image_pads $all board=$HDS_BOARD pad_bits=$bits lane_ipclk=$lanes frames_sha256=$(sha256sum < "$1" | cut -d' ' -f1)"
[ $all = PASS ]
