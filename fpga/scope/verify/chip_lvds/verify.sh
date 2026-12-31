#!/usr/bin/env bash
# Whole chip of the LVDS board on its pins: tb_chip_lvds.v on the emitted chip of HDS_BOARD=hds2102_ls,
# damages, quick synthesis. Damages that must be caught: damages.tsv. Checks per undamaged run:
# checks.tsv. Exit 0 only when the last line is `VERDICT chip_lvds PASS ...` (format:
# fpga/common/verify/README.md). Run from the directory that holds fpga/ and toolchain/:
#   AMARANTH_PY=<python with amaranth> [HDS_BOARD=hds2102_ls] bash fpga/scope/verify/chip_lvds/verify.sh [undamaged | damages]
# Netlist mode (NETLIST_V=<netlist> HDS_BUILD_NL=<build word>): the same checks on the decoded netlist
# of an image (hds.v of flow/pnr.sh) and two damages of its lane pads (netlist_damage.py); last line
# `VERDICT chip_lvds-netlist PASS|FAIL ...`. NETLIST_V=synth makes the netlist here, by synthesis.
set -e
[ "${HDS_BOARD:-hds2102_ls}" = hds2102_ls ] || { echo "chip_lvds: no bench for the board '$HDS_BOARD'" >&2; exit 2; }
export HDS_BOARD=hds2102_ls HDS_BUILD=C0DE   # build word: the testbench reads it back
unset HDS_VERILOG                            # check.yml makes that Verilog for the board of the tree: this bench emits its own
[ -z "${NETLIST_V:-}" ] || [ "$NETLIST_V" = synth ] || export HDS_BUILD=${HDS_BUILD_NL:?HDS_BUILD_NL: the build word of the image}
B=chip_lvds; O=fpga/build/verify_$B; V=fpga/scope/verify/$B
mkdir -p $O/base
. fpga/common/verify/lib.sh; . fpga/common/verify/damage.sh
python3 -I fpga/common/verify/check_names.py $V/damages.tsv product $V/tb_$B.v $V/tb_*.vh
BASE=$O/base
(cd fpga && $PY scope/verify/chip/mk_map_vh.py "$ABS/$BASE")
# the hard blocks with a time step of 1 fs: link_clk at 100 ppm off is 0.4 ps longer per period
sed 's|^`timescale 1ns/1ps|`timescale 1ns/1fs|' toolchain/sim/eg4_prims.v > $BASE/eg4_prims_fs.v
grep -q '^`timescale 1ns/1fs' $BASE/eg4_prims_fs.v
dut() { (cd "$2" && $PY -m scope.emit chip "$ABS/$3"); }
sim() {
  ivl -g2005 -s tb -I "$2" -I $V -o "$O/$3.vvp" $V/tb_$B.v "$2/chip.v" $V/eg4_iddrx2_sim.v \
    toolchain/sim/eg4_logic_sim.v "$2/eg4_prims_fs.v" || { echo "void run ($3): iverilog failed" >&2; return 0; }
  run_vvp "$O/$3.vvp" "$3"
}
# synth_netlist OUT: the emitted chip after the synthesis of the chip build, as Verilog. The synthesis leaves
# the tristate buffers of the bidirectional pads as $_TBUF_, which nextpnr packs into the pad cell; no pack
# runs here, so each one becomes its definition in the cell library of yosys. Any other $_ cell is an error.
synth_netlist() {
  local cmd
  . toolchain/nextpnr_eg4/yosys_fork.sh; . toolchain/nextpnr_eg4/eg4_synthopt.sh
  eg4_synth_check "$YOSYS" && eg4_synth_settings && cmd=$(eg4_synth_command hds2102_ls_fpga "$EG4_LUT" "$YOSYS_ABC") || return 1
  mkdir -p $O/nl && dut product fpga $O/nl || return 1
  "$YOSYS" -q -l $O/nl/yosys.log -p "read_verilog -lib $EG4_SHARE/eg4_cells_bb.v; read_verilog -lib $EG4_SHARE/eg4_cells_sim.v; \
    read_verilog $O/nl/chip.v; $cmd; techmap -map +/simcells.v t:\$_TBUF_; select -assert-none t:\$_*; write_verilog -noattr $1"
}
# netlist_sim NETLIST OUT: simulate, print "ok bad". The adders of a netlist after synthesis are in the library of yosys
netlist_sim() {
  ivl -g2005 -s tb -I $BASE -I $V -o "$O/$2.vvp" $V/tb_$B.v "$1" $V/eg4_iddrx2_sim.v toolchain/sim/eg4_logic_sim.v \
    $BASE/eg4_prims_fs.v ${EG4_SHARE:+-l "$EG4_SHARE/cells_sim.v"} || { echo "void run ($2): iverilog failed" >&2; return 0; }
  run_vvp "$O/$2.vvp" "$2"
}
# netlist_damaged KIND ROW: KIND of netlist_damage.py must give the row; writes 1 or 0 to $O/nl_KIND.caught
netlist_damaged() {
  local why; echo 0 > $O/nl_$1.caught
  python3 -I $V/netlist_damage.py $1 "$NETLIST_V" $O/nl_$1.v || return 0
  STOP_ROW=$2 netlist_sim $O/nl_$1.v nl_$1 > /dev/null 2>&1
  if why=$(python3 -I fpga/common/verify/damage.py caught $O/nl_$1.log "$2" 2>&1); then echo 1 > $O/nl_$1.caught; echo "damage ($1): caught by 'BAD $2'"
  else echo "damage ($1): not caught: $why"; fi
}
if [ -n "${NETLIST_V:-}" ]; then
  export TB_TIMEOUT="${TB_TIMEOUT:-14400}"   # one netlist simulation takes longer than the 3600 s of lib.sh
  if [ "$NETLIST_V" = synth ]; then
    NETLIST_V=$O/nl/netlist.v; synth_netlist $NETLIST_V || { echo "VERDICT chip_lvds-netlist FAIL synthesis"; exit 1; }
  fi
  [ -f "$NETLIST_V" ] || { echo "VERDICT chip_lvds-netlist FAIL no netlist '$NETLIST_V'"; exit 1; }
  read -r SOK SBAD <<< "$(netlist_sim "$NETLIST_V" netlist)" || true
  read -r SOK SBAD <<< "$(expect_checks netlist "$SOK" "$SBAD")" || true
  R=FAIL; DMG=not-run
  if simok "$SOK" "$SBAD"; then
    ROW="lane bits: the snapshot has a bit of a lane at another place"
    netlist_damaged lanes "$ROW" & netlist_damaged bits "$ROW" & wait
    DMG=$(cat $O/nl_lanes.caught $O/nl_bits.caught | grep -c 1)/2 || true
    [ "$DMG" != 2/2 ] || R=PASS
  fi
  echo "VERDICT chip_lvds-netlist $R sim=${SOK:-0}/${SBAD:-1} dmg=$DMG"
  [ $R = PASS ]; exit
fi
damages_only
good product; SOK=$OK; SBAD=$BAD
damages
mkdir -p $O/synth; cp $O/good_product/chip.v $O/synth/hds2102_ls_fpga.v
synth $O/synth hds2102_ls_fpga
simok "$SOK" "$SBAD" && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "sim=$SOK/$SBAD dmg=$DMG"
