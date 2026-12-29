# The synthesis step of the EG4 flow (sourced by fpga/verify/chip/flow_build.sh and probe.sh): the pass
# `synth_anlogic -eg4` of the pinned yosys fork (yosys_fork.sh). The mapping files belong to that yosys and are installed
# in its share/anlogic/eg4_* (sources: techlibs/anlogic of the fork); there is no copy in this tree.
#   eg4_synth_check YOSYS            error unless YOSYS has the pass (-eg4, -nocmp2lut) and its mapping files; sets EG4_SHARE (their directory)
#   eg4_synth_settings [LUTS]        the settings of the flow: EG4_ABC9 (exported) and EG4_LUT, defaults below; LUTS = the
#                                    caller's override of the LUT sizes (PNR_LUT, PROBE_LUT), empty = default; error if invalid
#   eg4_synth_command TOP LUTS ABC   prints the pass command; LUTS = LUT sizes (4, 4:5 or 4:6), ABC = the abc binary
# -nocmp2lut: a compare stays a compare until the carry chains are mapped, so every compare goes on a carry chain, also one
# with a constant (reason and numbers: toolchain/README.md "Synthesis").
# The defaults of the flow are defined here and nowhere else (pnr.sh, flow_build.sh and probe.sh take them from
# eg4_synth_settings):
#   EG4_ABC9 = 1 (default) | 0 | default | flow | flow2 | flow3 | flow3mfs: the LUT mapper: 1 / default = abc9 (as the upstream
#     pass), 0 = abc, a script name = abc9 with the yosys script abc9.script.<name>
#   LUT sizes 4:6 (upstream: LUT4 + LUT5 + LUT6; eg4_legalize.py maps LUT6 to FUNC6); 4 = LUT4 only, 4:5
EG4_ABC9_DEFAULT=1
EG4_LUT_DEFAULT=4:6
eg4_synth_settings() {
  EG4_ABC9=${EG4_ABC9:-$EG4_ABC9_DEFAULT}; export EG4_ABC9
  EG4_LUT=${1:-$EG4_LUT_DEFAULT}
  case "$EG4_LUT" in 4|4:5|4:6) ;; *) echo "eg4_synthopt: LUT sizes $EG4_LUT: only 4, 4:5, 4:6" >&2; return 1;; esac
}
eg4_synth_check() {
  _d=$(dirname "$1")
  if [ -x "$_d/yosys-config" ]; then EG4_SHARE=$("$_d/yosys-config" --datdir)/anlogic; else EG4_SHARE=$_d/../share/yosys/anlogic; fi
  _h=$("$1" -h synth_anlogic 2>/dev/null)
  for _o in eg4 nocmp2lut; do
    printf '%s\n' "$_h" | grep -q -- "^ *-$_o\$" ||
      { echo "eg4_synthopt: $1 has no 'synth_anlogic -$_o': not the yosys fork of the pin (toolchain/yosys_pin.txt or \$YOSYS_PIN, build_yosys.sh)" >&2; return 1; }
  done
  for _f in eg4_cells_bb.v eg4_cells_sim.v eg4_cells_map.v; do
    [ -f "$EG4_SHARE/$_f" ] || { echo "eg4_synthopt: $EG4_SHARE/$_f is missing: incomplete installation of $1 (build_yosys.sh)" >&2; return 1; }
  done
}
eg4_synth_command() {
  case "${EG4_ABC9:-$EG4_ABC9_DEFAULT}" in
    0) _a=" -abc" ;;
    1|default) _a= ;;
    flow|flow2|flow3|flow3mfs) _a=" -abc9script $EG4_ABC9" ;;
    *) echo "eg4_synthopt: unknown EG4_ABC9=$EG4_ABC9" >&2; return 1 ;;
  esac
  echo "synth_anlogic -eg4 -top $1 -lut $2 -abcexe $3 -nocmp2lut$_a"
}
