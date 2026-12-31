#!/bin/sh
# Stack frame rule (mcu/fw/src/stack_guard.rs: frames <= 1 KB keep an overflow close to the MPU
# guard at the RAM base, where it faults and is recorded; the statics lie above the stack, an
# overflow never reaches them). Lists every function whose `sub sp` exceeds LIMIT in the release fw
# ELF and exits 1 when one is not in ALLOWED (main = the bottom frame, entered with the whole stack
# free; further allowances by name). The count sees only `sub sp, #imm` per function: not alloca or
# a computed frame size, and NOT the depth of a call path (the sum of the frames on it).
# The one stack rule: 4096 B of stack stay unused on the deepest path. This script holds the half a
# build can hold: exit 1 when the stack total is < STACKMIN (see there). A path that got deeper
# passes here; only the reading `stack free` of the console command `LOOP?` on the scope shows it
# (must be >= 4096 B, for what ran since the last reset). main's frame counts into that depth like
# any other and has no limit of its own: its size is printed. Exit 1 also when objdump
# lists no function at all (a wrong ELF would pass with 0 frames), when the total flash end +
# MARGIN > STATUS_PAGE (TOTAL-FLASH), or when a
# hot symbol (fft_mcu SIN_Q, main, TakeRunner::poll and its per-step callees, Sweep::step) lies at
# or above HOT_END. The cold list (every pattern of the memory.x cold block) is checked by
# mcu_arch.sh check 6, run at the end of this script; mcu/fw/memory.x header has the whole hot /
# cold placement rule. Flash map constants (APP_BASE, STATUS_PAGE, HOT_END, FLASH_END):
# toolchain/flash/flashmap.py (memory.x FLASH line and _fast_flash_end + chip facts), the one source
# of every address in this script. Prints the fast-flash margin (its limit is an ASSERT of memory.x:
# an image over it does not link) and the 10 largest fast-region symbols. Memory functions (memmove,
# memcpy, memset, memclr, memcmp, bcmp and their __aeabi forms) must not reach themselves by calls
# or tail jumps: the compiler turns a copy loop inside one into a call of itself and the image hangs
# at the first use. An image that was not built in mcu/fw is refused with exit 2.
# Usage: sh toolchain/flash/stack_frames.sh [ELF]   (default
# mcu/target/thumbv7em-none-eabihf/release/hds307s-fw)
[ -n "$1" ] && ELF=$(realpath "$1")
# the directory that holds mcu/ and toolchain/ (relative paths below)
cd "$(dirname "$0")/../.." || exit 1
# decimal FLASH_END APP_BASE STATUS_PAGE HOT_END ..; assigned first: `eval "$(cmd)"` has the status
# of eval of the text, not of cmd
FLASHMAP=$(python3 -I toolchain/flash/flashmap.py --sh) || { echo "FAIL flashmap.py (memory.x FLASH line)"; exit 2; }
eval "$FLASHMAP"
ELF=${ELF:-$PWD/mcu/target/thumbv7em-none-eabihf/release/hds307s-fw}
# stale-ELF guard: a failed build leaves the old ELF; refuse it when any mcu source/manifest, the
# linker wrapper or the cargo config that names it, or an input of the generated regs (inputs() of
# mcu/regs, the one home of that list) is newer (no argument only).
REGS_NEWER=
[ -n "$1" ] || REGS_NEWER=$(python3 -I -c 'import os, sys
sys.path.insert(0, "mcu/regs")
import gen_regs
elf = os.path.getmtime(sys.argv[1])
print("\n".join(p for p in gen_regs.inputs() if os.path.getmtime(p) > elf))' "$ELF") \
  || { echo "FAIL regs input list (inputs() in mcu/regs)"; exit 2; }
if [ -z "$1" ] && [ -n "$(find mcu -name target -type d -prune -o \( -name "*.rs" -o -name Cargo.toml -o -name Cargo.lock -o -name "*.x" -o -name config.toml -o -name "thumbv7em*.json" \) -newer "$ELF" -print -quit; find toolchain/flash/link_cold.py -newer "$ELF"; echo "$REGS_NEWER")" ]; then
  echo "FAIL stale ELF: mcu sources newer than $ELF (fw build failed? PATH needs ~/.cargo/bin first: Fedora /usr/bin/cargo has no thumb target)"; exit 2; fi
# A build from mcu/ writes another, larger image to the same path. It has the `core` shipped with
# rustc, whose panics call panic_fmt; in the image built in mcu/fw a panic is one trap instruction.
if arm-none-eabi-nm "$ELF" | grep -q '4core9panicking9panic_fmt'; then
  echo "FAIL plain image: $ELF was not built in mcu/fw; build it with \`cd mcu/fw && cargo build --release\`"; exit 2; fi
LIMIT=1024
ALLOWED='__cortex_m_rt_main'
MARGIN=4096     # free flash below STATUS_PAGE
# RAM less statics budget (mcu/README.md) less guard = 12288 B: the longest call path of the built
# image with the USB interrupt and the fault handler on top (7668 B, an estimate and no bound) plus
# the 4096 B that stay unused, rounded up
STACKMIN=$((65280 - 51968 - 1024))
arm-none-eabi-objdump -d -C --no-show-raw-insn "$ELF" | awk -v lim=$LIMIT -v ok="$ALLOWED" '
  /^[0-9a-f]+ <.*>:$/ { fn = $0; nfn++; next }
  /sub(\.w|w)?[ \t]+sp, (sp, )?#[0-9]+/ {
    match($0, /#[0-9]+/); n = substr($0, RSTART + 1, RLENGTH - 1) + 0
    if (fn ~ /__cortex_m_rt_main/ && n > mf) mf = n   # main frame at any size
    if (n > lim) { tag = (fn ~ ok) ? "allowed" : "OVER"; if (tag == "OVER") bad++; printf "%s %d %s\n", tag, n, substr(fn, 1, 120) }
  }
  END { print (bad ? "FAIL" : "PASS"), bad + 0, "frame(s) >", lim, "in", nfn + 0, "fn read"
        if (!nfn) print "FAIL no function read from the ELF (objdump listed none)"
        print "INFO main frame", mf + 0, "B (no limit of its own)"
        exit (bad || !nfn ? 1 : 0) }'
rc=$?
# Fast-flash margin: GD32F303 runs zero-wait only below HOT_END; .rodata_fast (tables + hot crates +
# main loop) ends below it (checked at the link, mcu/fw/memory.x). Prints the margin and the
# slow-region code size.
arm-none-eabi-objdump -h "$ELF" | awk -v hot=$HOT_END '$2==".rodata_fast"{e=strtonum("0x"$4)+strtonum("0x"$3)} $2==".text"{t=strtonum("0x"$4)+strtonum("0x"$3)}
  END { printf "fast-flash hot end 0x%08x (limit 0x%08x, margin %d B), slow code %d B\n", e, hot, hot - e, (t > hot ? t - hot : 0) }'
# Total-flash check: the app region ends at STATUS_PAGE (mcu/fw/memory.x FLASH end); the image (all
# LOAD sections with contents whose LMA lies in APP_BASE..FLASH_END: code, tables, the .data load
# image) must end >= MARGIN B below it. .data is boot-once state only when it stays small: big zero
# / MaybeUninit statics belong in .bss, initialised in place by a cold boot fn (a large initialised
# static is a flash copy of its whole size).
arm-none-eabi-objdump -h "$ELF" | awk -v mg=$MARGIN -v base=$APP_BASE -v fend=$FLASH_END -v sp=$STATUS_PAGE '$1 ~ /^[0-9]+$/ { n = $2; sz = strtonum("0x"$3); lma = strtonum("0x"$5); next }
  /CONTENTS/ && /LOAD/ && sz > 0 && lma >= base && lma < fend { if (lma + sz > e) e = lma + sz; if (n == ".data") d = sz }
  END { ok = (e > 0 && e + mg <= sp); printf "%s total-flash end 0x%08x (limit 0x%08x, margin %d B >= %d), .data %d B\n", (ok ? "PASS" : "FAIL"), e, sp, sp - e, mg, d; exit (ok ? 0 : 1) }' || rc=1
# Hot symbols must be fast too (a linker glob that stops matching shrinks the section silently); the
# two methods may be inlined (absent = ok); SIN_Q, main, ui::face::text and the poll pattern
# must match.
arm-none-eabi-nm "$ELF" | awk -v hot=$HOT_END '/10scope_core7fft_mcu5SIN_Q$|cortex_m_rt_main$|10TakeRunner4poll|5setup11same_record|4pops17capture_run_means|5Sweep(4step|N.*E4step)|2ui4face4text$|10draw_stats$|4pass6screen3hot11sweep_track$/ { n++; if (strtonum("0x"$1) >= hot) { bad++; print "SLOW", $3 } }
  /10scope_core7fft_mcu5SIN_Q$/ { s=1 } /cortex_m_rt_main$/ { m=1 } /2ui4face4text$/ { t=1 }
  /10TakeRunner4poll/ { p=1 }
  END { ok = (!bad && s && m && t && p); print (ok ? "PASS" : "FAIL"), "hot symbols fast:", n + 0, "checked"; if (!p) print "FAIL no symbol matches the poll pattern 10TakeRunner4poll (a renamed poll type needs the pattern changed here and in mcu_arch.sh)"; exit (ok ? 0 : 1) }' || rc=1
# Cold list: every pattern of the memory.x cold block is checked by mcu_arch.sh check 6 below (no
# hand-kept subset here).
printf '10 largest fast-region symbols (< 0x%08x), size B, address, name:\n' $HOT_END
arm-none-eabi-nm -C -S --size-sort "$ELF" | awk -v hot=$HOT_END 'strtonum("0x"$1) < hot && NF >= 4 { print strtonum("0x"$2), $1, substr($0, index($0, $4), 100) }' | tail -10 | sort -rn
# Stack total (the stack below the statics; mcu/fw/memory.x .stack,
# mcu/fw/src/stack_guard.rs): the stack lies below the statics, the MPU guard (_stack_guard_size B)
# sits at the RAM base = _stack_end; the usable stack (LOOP? total) = _stack_start - (_stack_end +
# guard size). Every statics byte cut is a stack byte (no 1 KB steps). FAIL (exit 1) when total <
# STACKMIN or the guard base is not the RAM base 0x20000000.
arm-none-eabi-nm "$ELF" | awk -v min=$STACKMIN '$3=="_stack_end"{e=strtonum("0x"$1)} $3=="_stack_start"{t=strtonum("0x"$1)}
  $3=="_stack_guard_size"{g=strtonum("0x"$1)}
  END { tot = t - (e + g)
        ok = (e == 0x20000000 && t > 0 && g >= 32 && tot >= min)
        printf "%s stack: guard base _stack_end 0x%08x + %d B, _stack_start 0x%08x, stack total %d B (limit >= %d B, margin %d B)\n", (ok ? "PASS" : "FAIL"), e, g, t, tot, min, tot - min; exit (ok ? 0 : 1) }' || rc=1
# Hot path: no slow-flash callee reachable from screen::draw / Sweep::step outside the allow-list
# + HOT-ALLOWLIST: the memory.x allow-list block must equal the walk; and no unlisted slow callee of
# the functions of the main-loop pass
python3 toolchain/flash/hot_calls.py "$ELF" --memx mcu/fw/memory.x || rc=1
# Memory functions: none reaches itself
python3 -I toolchain/flash/mem_self_call.py "$ELF" || rc=1
# Per-sample / per-pass helpers (MUST_INLINE) called out of line on the hot path
python3 toolchain/flash/hot_calls.py "$ELF" --inline || rc=1
# MCU arch gate incl. check 6 (placement on this fresh release ELF; the host test skips check 6)
ELF6="$ELF" bash toolchain/check/mcu_arch.sh || rc=1   # the ELF judged above, absolute
exit $rc
