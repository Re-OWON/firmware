# The pinned prjeagle, the bitstream tools of the EG4 (python -m prjeagle.<module>). Source it (cwd hds307s/):
#     . toolchain/prjeagle_env.sh        -> PRJEAGLE (clone), PYTHONPATH (+ clone), PRJEAGLE_DB (its chip database)
# Refuses (exit 1 / return 1) unless HEAD of the clone is the commit of the tag in toolchain/prjeagle_pin.txt; prjeagle_env.py
# decides that. Env: PRJEAGLE (clone, default TOOL_FORKS/prjeagle of toolchain/local.env), PRJEAGLE_DB (database to use),
# PRJ_TD (an installation of TD 5.0.3 to read the database from, default the one in toolchain/ext).
# Without PRJEAGLE_DB, `python -m prjeagle.importer` makes toolchain/ext/prjeagle_db/<pin>/eagle_20 when it is absent: in a
# fresh directory that is then renamed, because jobs that run at the same time share toolchain/ext.
PRJEAGLE_PIN=$(head -n 1 toolchain/prjeagle_pin.txt)   # POSIX sh / bash: every caller runs with cwd hds307s/
_pe_got=$(python3 -I toolchain/prjeagle_env.py --clone) || { unset _pe_got; return 1 2>/dev/null || exit 1; }
PRJEAGLE=$_pe_got
export PRJEAGLE PRJEAGLE_PIN PYTHONPATH="$PRJEAGLE${PYTHONPATH:+:$PYTHONPATH}"
if [ -z "${PRJEAGLE_DB:-}" ]; then
    _pe_db=toolchain/ext/prjeagle_db/$PRJEAGLE_PIN/eagle_20
    if [ ! -f "$_pe_db/arch.txt" ]; then
        _pe_td=${PRJ_TD:-$(echo toolchain/ext/TD_5.0.3_*)}
        mkdir -p "$(dirname "$_pe_db")" && _pe_tmp=$(mktemp -d "$(dirname "$_pe_db")/new.XXXXXX") &&
            python3 -m prjeagle.importer "$_pe_td" "$_pe_tmp/eagle_20" > "$_pe_tmp/importer.log" 2>&1 &&
            { mv "$_pe_tmp/eagle_20" "$_pe_db" 2>/dev/null || [ -f "$_pe_db/arch.txt" ]; } || {
            echo "prjeagle_env: REFUSED: no chip db $_pe_db and the importer failed on $_pe_td (log ${_pe_tmp:-?}/importer.log)" >&2
            return 1 2>/dev/null || exit 1; }
    fi
    PRJEAGLE_DB=$_pe_db
fi
export PRJEAGLE_DB
unset _pe_got _pe_db _pe_td _pe_tmp
