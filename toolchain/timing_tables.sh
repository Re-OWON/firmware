# Source it (cwd hds307s/):  . toolchain/timing_tables.sh || exit 2      -> IOPATH_JSON, CHECKS_JSON (absolute paths)
# The cell delay table and the setup / hold table that the timing readers (prjeagle.sta.sdf, prjeagle.uarch_timing) take.
# The tree ships neither: toolchain/timingdata.sh makes them from your own TD 5.0.3 into toolchain/ext/chipdata/5.0.3
# ($CHIPDATA_DIR overrides the directory). The paths come from timing_table_paths() in nextpnr_eg4/timing/eg4_timing.py, so
# shell and Python readers use one rule; a missing file stops with a message that names timingdata.sh.
_tt=$(python3 -I toolchain/nextpnr_eg4/timing/eg4_timing.py --tables) || { unset _tt; return 1 2>/dev/null || exit 1; }
IOPATH_JSON=${_tt% *}; CHECKS_JSON=${_tt#* }; export IOPATH_JSON CHECKS_JSON; unset _tt
