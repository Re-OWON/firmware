#!/usr/bin/env bash
# The pads of a built image of an LVDS board, from its bits: pad_bits.py (every pin as in the reference image) and
# lane_ipclk.py (no lane on another word clock). Both run, also after a fault of the first. From the directory that
# holds fpga/ and toolchain/:
#   HDS_BOARD=hds2102_ls|hds2202_ls|lvds_pads bash fpga/scope/verify/chip_lvds/image_pads.sh [restore] FPGA.bin REFERENCE_FRAMES
# The word `restore` is for the restore image: pad_bits.py restore, and no lane_ipclk.py, because this image has no lanes.
# Reads the image, and the frames.bin that `python3 -m prjeagle.bitfile FILE --dump DIR` makes of the original image;
# pad_bits.py checks its sha256 (pad_reference of the board package). The frames of FPGA.bin are made here, in a new directory below TMPDIR that stays.
# On PASS it writes FPGA.pads beside the image: board, image=product|restore, sha256 of the image and of its frames, date. The release tools take no
# image of this board without that record (toolchain/package/package.py check_pad_record). An older one is emptied first.
# Last line: VERDICT image_pads PASS|FAIL board=.. image=.. pad_bits=.. lane_ipclk=PASS|FAIL|none frames_sha256=..
# Exit code 0 = PASS, 1 = FAIL, 2 = usage, no prjeagle, or an image or a record that cannot be read or written.
set -u
image=product mode=()
if [ "${1:-}" = restore ]; then image=restore mode=(restore); shift; fi
[ $# = 2 ] && [[ $1 = *.bin ]] && [ -f "$1" ] && [ -f "$2" ] && [ -n "${HDS_BOARD:-}" ] || { sed -n '5p' "$0" >&2; exit 2; }
record=${1%.bin}.pads
if [ -e "$record" ]; then : > "$record" || exit 2; fi
. toolchain/prjeagle_env.sh || exit 2
export HDS_BOARD
sha() { sha256sum < "$1" | cut -d' ' -f1; }
dump=$(mktemp -d "${TMPDIR:-/tmp}/image_pads.XXXXXX") && cp "$1" "$dump/fpga.bin" || exit 2
python3 -m prjeagle.bitfile "$dump/fpga.bin" --dump "$dump" > "$dump/bitfile.log" || { cat "$dump/bitfile.log" >&2; exit 2; }
frames=$dump/frames.bin
bits=PASS lanes=none
python3 fpga/boards/lvds_pads/pad_bits.py "${mode[@]}" "$frames" "$2" || bits=FAIL
if [ $image = product ]; then
    python3 fpga/scope/verify/chip_lvds/lane_ipclk.py "$frames" && lanes=PASS || lanes=FAIL
fi
[ $bits = PASS ] && [ $lanes != FAIL ] && all=PASS || all=FAIL
if [ $all = PASS ]; then
    printf 'board=%s\nimage=%s\nimage_sha256=%s\nframes_sha256=%s\ndate=%s\n' "$HDS_BOARD" $image "$(sha "$dump/fpga.bin")" "$(sha "$frames")" "$(date -u +%F)" > "$record" || exit 2
fi
echo "VERDICT image_pads $all board=$HDS_BOARD image=$image pad_bits=$bits lane_ipclk=$lanes frames_sha256=$(sha "$frames")"
[ $all = PASS ]
