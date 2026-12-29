# Source it (cwd hds307s/):  . toolchain/timing_tables.sh || exit 2      -> IOPATH_JSON, CHECKS_JSON (absolute paths)
# The cell delay table and the setup / hold table that the timing readers (prjeagle.sta.sdf, prjeagle.uarch_timing) take.
# Both are files of the pinned prjeagle ($PRJEAGLE, prjeagle/data/eg4x20/). The paths come
# from timing_table_paths() in nextpnr_eg4/timing/eg4_timing.py, so shell and Python readers use one rule; a clone that is
# not at toolchain/prjeagle_pin.txt stops with a message.
_tt=$(python3 -I toolchain/nextpnr_eg4/timing/eg4_timing.py --tables) || { unset _tt; return 1 2>/dev/null || exit 1; }
IOPATH_JSON=${_tt% *}; CHECKS_JSON=${_tt#* }; export IOPATH_JSON CHECKS_JSON; unset _tt
