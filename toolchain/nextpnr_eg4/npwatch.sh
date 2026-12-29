#!/bin/sh
# npwatch: fail-fast watchdog for nextpnr runs (per-stage time limits + no-progress limit).
#
#   npwatch.sh [-l LOG] -- CMD...      run CMD (e.g. `time nextpnr-himbaechel ...`), watch LOG, exit with CMD's rc;
#                                      LOG defaults to the file our stdout is redirected to (`npwatch.sh -- cmd > pnr.log`)
#   npwatch.sh --stage LOG             print the stage LOG has reached (pack place setup route write done failed)
#
# Stages (from nextpnr's log markers, the log has no timestamps):
#   pack   from the start (chipdb + json load, packing, constraints)
#   place  "Placed N cells based on constraints" / "Creating initial analytic placement" / HeAP / SA placer
#   setup  "Setting up routing resources" (router2) / "Setting up routing queue" (router1)
#   route  "Running main router loop" / router iterations
#   write  "Router2 time" / "Router1 time" .. end (timing report, --write json, --sdf, ...)
# Limits (seconds; 0 = off) from NP_STAGE_LIMITS="setup=120,place=600,route=600,idle=180" over the defaults
#   pack=600 place=1800 setup=120 route=2400 write=900 idle=420 total=0
# idle = the log did not grow for that long (any stage). Defaults are generous on purpose: runs seen on gf up to HeAP
# 131 s, SA 81 s, router2 286 s in 2 iterations (TD oracle t_io); 923-1077 s router2 runs (2-3 iterations) only on
# t_iogclk with a binary older than the router2 partition fix (chk_npnr.sh). Normal router setup < 5 s (hung runs sat in
# it 10-15 min).
# Edit this file only by rename (write a copy, mv): sh reads a running script incrementally. When a limit is hit the whole process tree of CMD is stopped by exact PID (TERM, 5 s, KILL), the line
#   BUILD FAILED: stage <x> exceeded <n> s (...)
# goes to the log (stderr) and npwatch exits 124. On every exit a stage-time summary is written to LOG.stages (never
# into LOG on success: the flows print `tail -1 pnr.log`). NPWATCH_POLL (s, default 2). The child stays in our process
# group, so a caller that kills the group (the retired archive/tools/si/si_build.py killpg) still takes nextpnr down.
set -u
POLL=${NPWATCH_POLL:-2}

classify() {   # stage reached by log $1
    [ -f "$1" ] || { echo none; return; }
    awk '
    /BUILD FAILED: stage/                                                        { s = "failed" }
    /Placed [0-9]+ cells based on constraints|Creating initial analytic placement|Running main analytical placer|Running simulated annealing placer|Running placer/ { if (s == "pack") s = "place" }
    /Setting up routing resources|Setting up routing queue/                      { if (s != "failed") s = "setup" }
    /Running main router loop|^Info: +iter=[0-9]|Routing [0-9]+ arcs|^Info: +[0-9]+ \| +[0-9]+ / { if (s == "setup") s = "route" }
    /Router2 time|Router1 time|Routing complete/                                 { if (s != "failed") s = "write" }
    /Program finished normally/                                                  { if (s != "failed") s = "done" }
    /^ERROR:|^Terminating:/                                                     { if (s != "done") s = "error" }
    BEGIN { s = "pack" } END { print s }' "$1"
}

if [ "${1:-}" = "--stage" ]; then classify "${2:?LOG}"; exit 0; fi

LOG=""
while [ $# -gt 0 ]; do
    case "$1" in
    -l) LOG=$2; shift 2 ;;
    --) shift; break ;;
    *) break ;;
    esac
done
[ $# -gt 0 ] || { sed -n '2,21p' "$0"; exit 2; }
[ -n "$LOG" ] || LOG=$(readlink /proc/$$/fd/1 2>/dev/null || echo "")
[ -f "$LOG" ] || LOG=""
[ -n "$LOG" ] || { echo "npwatch: no log file (stdout is not a file, no -l): running unwatched" >&2; exec "$@"; }

# limits
L_pack=600; L_place=1800; L_setup=120; L_route=2400; L_write=900; L_idle=420; L_total=0
for kv in $(echo "${NP_STAGE_LIMITS:-}" | tr ',' ' '); do
    k=${kv%%=*}; v=${kv#*=}
    case "$k" in pack|place|setup|route|write|idle|total) ;; *) echo "npwatch: unknown limit '$k' in NP_STAGE_LIMITS" >&2; continue ;; esac
    case "$v" in ''|*[!0-9]*) echo "npwatch: bad value '$kv' in NP_STAGE_LIMITS" >&2; continue ;; esac
    eval "L_$k=$v"
done

descendants() {   # all PIDs below $1 (exact parent links from /proc), deepest first
    if command -v ps > /dev/null; then kids=$(ps -o pid= --ppid "$1" 2>/dev/null)
    else kids=$(for f in /proc/[0-9]*/stat; do sed -n 's/^\([0-9]*\) .*) [A-Za-z] \([0-9]*\) .*/\1 \2/p' "$f" 2>/dev/null; done | awk -v p="$1" '$2 == p {print $1}'); fi
    for c in $kids; do descendants "$c"; echo "$c"; done
}
killtree() {
    t=$(descendants "$1"); t="$t $1"
    kill -TERM $t 2>/dev/null
    i=0; while [ $i -lt 10 ] && kill -0 "$1" 2>/dev/null; do sleep 0.5; i=$((i + 1)); done
    kill -KILL $t 2>/dev/null
}

"$@" &
CPID=$!
trap 'killtree $CPID; exit 143' TERM INT HUP

T0=$(date +%s); stage=pack; ST=$T0; LASTSZ=-1; LASTCH=$T0; SUM=""; why=""
while kill -0 $CPID 2>/dev/null; do
    sleep "$POLL"
    kill -0 $CPID 2>/dev/null || break
    now=$(date +%s)
    sz=$(stat -c %s "$LOG" 2>/dev/null || echo 0)
    if [ "$sz" != "$LASTSZ" ]; then
        LASTSZ=$sz; LASTCH=$now
        s=$(classify "$LOG")
        case "$s" in error|done|failed) s=$stage ;; esac   # nextpnr is exiting; keep the clock of the last stage
        if [ "$s" != "$stage" ]; then SUM="$SUM $stage=$((now - ST))"; stage=$s; ST=$now; fi
    fi
    eval "lim=\$L_$stage"
    if [ "$lim" -gt 0 ] && [ $((now - ST)) -gt "$lim" ]; then why="stage $stage exceeded $lim s"
    elif [ "$L_idle" -gt 0 ] && [ $((now - LASTCH)) -gt "$L_idle" ]; then why="stage $stage exceeded $L_idle s without log progress (idle limit)"
    elif [ "$L_total" -gt 0 ] && [ $((now - T0)) -gt "$L_total" ]; then why="stage $stage exceeded total $L_total s"
    fi
    if [ -n "$why" ]; then
        last=$(grep -v '^ *$' "$LOG" 2>/dev/null | tail -1 | cut -c1-160)
        killtree $CPID
        wait $CPID 2>/dev/null
        msg="BUILD FAILED: $why (stage time $((now - ST)) s, total $((now - T0)) s, no log change for $((now - LASTCH)) s; last log line: $last; NP_STAGE_LIMITS / NPWATCH=0)"
        echo "$msg" >&2
        echo "npwatch: KILLED$SUM $stage=$((now - ST)) total=$((now - T0)) | $why" > "$LOG.stages"
        exit 124
    fi
done
wait $CPID; rc=$?
now=$(date +%s)
echo "npwatch: rc=$rc$SUM $stage=$((now - ST)) total=$((now - T0)) final=$(classify "$LOG")" > "$LOG.stages"
exit $rc
