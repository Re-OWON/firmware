# The heavy-job guard for sh / bash scripts (cwd = hds307s/): `. toolchain/heavy_guard.sh` before any work; $0 = the calling
# script, HEAVY_HINT = the command to name in the message, or the arguments of the runner of the build host (default: run). The rule is heavy_guard() in
# toolchain/bitstream/heavy_guard.py, which this calls: exit 97 off the build host, OWON_LOCAL_OK=1 overrides.
python3 toolchain/bitstream/heavy_guard.py "$0" ${HEAVY_HINT:+"$HEAVY_HINT"} || exit 97
