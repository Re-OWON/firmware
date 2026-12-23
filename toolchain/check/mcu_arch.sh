#!/bin/bash
# MCU architecture gate, host-side (check 6 reads the release ELF, build fw first). mcu/app/tests/mcu_arch.rs (cargo test -p app)
# runs this script and asserts exit 0. Six checks; check 3 also greps the scope-core sources, because scope-core depends on regs
# and the compiler does not hold its allowlist. Each prints "CHECK n <name>: PASS|FAIL (<violations>)" and up to $LIST (default 8) violating lines;
# exit 1 if any check fails. Usage: toolchain/check/mcu_arch.sh [-a]   (-a lists every violation)
#   1 main.rs <= 800 lines
#   2 `gd32f3|cortex_m` only inside mcu/fw (other crates' src and Cargo.toml)
#   3 forbidden Cargo edges in mcu/*/Cargo.toml: fpga-model outside [dev-dependencies] (also [target.<cfg>.dev-dependencies]) / the optional `span-port-model`
#     feature; console -> app and files -> console outside [dev-dependencies]
#   4 no `<file>.rs:<line>` reference in a comment (line numbers rot)
#   5 every `static` item in fw carries a one-line reason: ISR-shared | debugger-read | buffer >= 1 KB | taken-flag | static-lifetime (a value a `&'static` borrow needs),
#     in a comment on the same line or in the comment / attribute block directly above it
#   6 release ELF (mcu/target/thumbv7em-none-eabihf/release/hds307s-fw, FAIL when missing): no symbol of a memory.x cold-block
#     pattern below HOT_END (toolchain/flash/flashmap.py), no hot-list symbol (pass_*, Shadow::poll, Sweep::step, usb, draw_screen, main, SIN_Q) above it
#     (also every OBJECT symbol matched by a `.rodata.*` glob of that block lies at or above it; per-glob counts are
#     printed, a glob matching no symbol is a NOTE line; a `.text.*` glob matching no symbol is a FAIL)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
MCU=$ROOT/mcu
LIST=8; [ "${1:-}" = "-a" ] && LIST=100000
fail=0
eval "$(python3 -I "$ROOT/toolchain/flash/flashmap.py" --sh)" || { echo "FAIL flashmap.py (memory.x FLASH line)"; exit 2; }   # decimal HOT_END ..
HOT_HEX=$(printf '0x%08x' "$HOT_END")
SRC() { find "$MCU" -path "$MCU/target" -prune -o -path '*/target' -prune -o -name '*.rs' -print | sort; }
report() {   # report <n> <name> <violations-file>
  local n=$(grep -c . "$3")
  if [ "$n" -eq 0 ]; then echo "CHECK $1 $2: PASS (0)"; else echo "CHECK $1 $2: FAIL ($n)"; head -n "$LIST" "$3" | sed 's/^/    /'; fail=1; fi
}
T=$(mktemp -d); V=$T/v

# 1: main.rs length
: > $V
L=$(wc -l < "$MCU/fw/src/main.rs"); [ "$L" -gt 800 ] && echo "mcu/fw/src/main.rs: $L lines (> 800)" > $V
report 1 "main.rs <= 800 lines" $V

# 2: target-specific crates only in fw and in the target-only modules of the own bootloader (main.rs and payload.rs compile these six for
#    target_os = "none" only; its logic modules crc, layout, package, update stay checked)
: > $V
{ SRC | grep -v "^$MCU/fw/"; find "$MCU" -name Cargo.toml -not -path '*/target/*' -not -path "$MCU/fw/*"; } | grep -vE "^$MCU/boot/(Cargo.toml|src/(chip|payload|rescue|run|start|usb_clock)\.rs)$" | sort | xargs grep -nE 'gd32f3|cortex_m' 2>/dev/null | sed "s|^$ROOT/||" > $V
report 2 "gd32f3|cortex_m outside mcu/fw and the chip modules of mcu/boot" $V

# 3: forbidden Cargo edges. Per mcu/*/Cargo.toml (the manifests are the edges the compiler follows):
#   - fpga-model (the register model, a host test double) only in [dev-dependencies], or [dependencies] with `optional = true`
#     reachable only from the feature `span-port-model` (fpgamap), never in a build of the fw
#   - console -> app only in [dev-dependencies] (app is a console dev-dependency only; a normal edge is a cycle with fw's layering)
#   - files -> console only in [dev-dependencies] (files hands plain data, fw console_cmd file_reply formats
#     the SAVE and REF? lines)
#   - scope-core (no bus access, no row address): every non-comment `regs` use in mcu/scope-core/src (all files, the inline #[cfg(test)]
#     modules too; `use regs`, `regs::<ROOT_CONST>`) must be one of the generated field packers `regs::(gen_mode|fe_ch|ser_cfg)::`
#     or `regs::TRIG_LATENCY`: a number of the trigger block (no address, no access) that the smallest `post` is computed
#     from; docs/47 section 3 wants it from the generated register map, not typed a second time in scope-core
: > $V
for tf in "$MCU"/*/Cargo.toml; do
  crate=$(basename "$(dirname "$tf")")
  awk -v C="$crate" -v F="${tf#$ROOT/}" '
    /^\[/ { sec = $0; gsub(/[ \t]/, "", sec); next }
    /^[ \t]*#/ || /^[ \t]*$/ { next }
    sec ~ /dependencies\]$/ && sec !~ /^\[(target\..*\.)?dev-dependencies\]$/ {          # normal / build / target dependencies
      if ($0 ~ /^[ \t]*fpga-model[ \t]*[=.]/ && C != "fpga-model" && $0 !~ /optional[ \t]*=[ \t]*true/)
        print F ":" NR ": fpga-model outside [dev-dependencies] (" sec "): " $0
      if (C == "console" && $0 ~ /^[ \t]*app[ \t]*[=.]/) print F ":" NR ": console -> app outside [dev-dependencies]: " $0
      if (C == "files" && $0 ~ /^[ \t]*console[ \t]*[=.]/) print F ":" NR ": files -> console outside [dev-dependencies]: " $0
    }
    sec == "[features]" && $0 ~ /fpga-model/ && $0 !~ /^[ \t]*span-port-model[ \t]*=/ {
      print F ":" NR ": fpga-model reachable from a feature other than span-port-model: " $0 }' "$tf" >> $V
done
# scope-core: strip `//` comments, drop the allowed packer paths, flag what is left of `regs::` / `use regs` / `extern crate regs`
find "$MCU/scope-core/src" -name '*.rs' | sort | xargs awk '
  { l = $0; sub(/\/\/.*/, "", l)
    gsub(/(^|[^A-Za-z0-9_.])regs::(gen_mode|fe_ch|ser_cfg)::/, " ", l)
    gsub(/(^|[^A-Za-z0-9_.])regs::TRIG_LATENCY([^A-Za-z0-9_]|$)/, " ", l)
    if (l ~ /(^|[^A-Za-z0-9_.])regs::/ || l ~ /(^|[^A-Za-z0-9_])use[ \t]+(::)?\{?[ \t]*regs([^A-Za-z0-9_]|$)/ || l ~ /extern[ \t]+crate[ \t]+regs/)
      print FILENAME ":" FNR ": scope-core regs use outside the packer paths gen_mode|fe_ch|ser_cfg and TRIG_LATENCY: " $0 }' | sed "s|^$ROOT/||" >> $V
report 3 "forbidden Cargo edges (fpga-model, console -> app, files -> console), scope-core regs allowlist" $V

# 4: file.rs:line references in comments
SRC | xargs grep -nE '//.*[A-Za-z0-9_]\.rs:[0-9]+' | sed "s|^$ROOT/||" > $V
report 4 ".rs:<line> reference in a comment" $V

# 5: static without a reason line (fw)
: > $V
for f in $(SRC | grep "^$MCU/fw/"); do
  awk -v F="${f#$ROOT/}" '
    function reasoned(s) { return s ~ /ISR-shared|debugger-read|buffer >= 1 ?KB|taken-flag|static-lifetime/ }
    /^[ \t]*(pub(\([a-z:]+\))?[ \t]+)?static([ \t]+mut)?[ \t]+[A-Za-z_][A-Za-z0-9_]*[ \t]*:/ {
      ok = reasoned($0) || reasoned(block); if (!ok) print F ":" NR ": " $0; block = ""; next }
    /^[ \t]*(\/\/|#\[)/ { block = block "\n" $0; next }
    { block = "" }' "$f" >> $V
done
report 5 "static in fw without a reason line" $V

# 6: placement on the release ELF: a symbol matched by a cold-block module pattern of mcu/fw/memory.x
# (statements of the .text_fmt_slow output section) lies at or above HOT_END, a hot-list symbol (main loop pass_*,
# Shadow::poll, Sweep::step, usb_device, draw_screen, main, fft SIN_Q) lies below it. A missing ELF is a FAIL, never a pass.
# MCU_ARCH_HOST_TEST=1 (set by mcu/app/tests/mcu_arch.rs) skips it, visibly; stack_frames.sh runs this script after the fw build.
# Generic pass fns (_RINv) count when the fn's OWN path (anchored at the symbol start) is fw::pass::<mod>::pass_*.
# The pass_* alternatives match non-generic symbols only (_RNv): a generic cold fn whose type arguments name a
# pass closure (files::refs mask_band_show::<..pass_files..>) was a false hot hit.
# ELF6 / MEMX6 override the files (negative test: ELF6=<elf> MEMX6=<memory.x copy with a wrong pattern>).
: > $V
ELF=${ELF6:-$MCU/target/thumbv7em-none-eabihf/release/hds307s-fw}
MEMX=${MEMX6:-$MCU/fw/memory.x}
HEX='function hex(h,  i, v) { v = 0; for (i = 1; i <= length(h); i++) v = v * 16 + index("0123456789abcdef", substr(h, i, 1)) - 1; return v }'
if [ ! -f "$ELF" ]; then echo "no release ELF at ${ELF#$ROOT/}: build fw first (cargo build --release -p hds307s-fw)" > $V
else
  # cold patterns: every `.text.*` glob inside the .text_fmt_slow block, comments stripped, glob -> regex on the mangled name
  # (GLOB-CLASS: a `[..]` class is kept, it reads the same as a regex; cut at `[` it widened gen_mod[1-9][a-z]* to all of gen_mod)
  awk '/^[ \t]*\.text_fmt_slow/ { on = 1 } on && /^[ \t]*} > FLASH/ { exit } on' "$MEMX" | sed -e 's|/\*.*\*/||' | grep -v '^[ \t]*/\*' \
    | grep -oE '\.text\.\*([A-Za-z0-9_*]|\[[^]]*\])+' | sed -e 's|^\.text\.||' -e 's|\*|.*|g' | sort -u > $T/cold.re
  [ -s $T/cold.re ] || echo "no cold pattern found in ${MEMX#$ROOT/} (.text_fmt_slow block)" > $V
  arm-none-eabi-nm "$ELF" | awk '$2 ~ /^[tT]$/ && $3 !~ /^\./ && $3 !~ /1B$/' > $T/syms   # not local labels, not the read-only statics inside fns (`<fn>1B`, in .rodata)
  awk -v Z=$HOT_END -v H=$HOT_HEX "$HEX"'
    NR == FNR { re[++n] = $0; next }
    { a = hex($1); m = 0; for (i = 1; i <= n; i++) if ($3 ~ re[i]) { c[i]++; if (!m++ && a < Z) print "cold symbol below " H ": " $1 " " substr($3, 1, 110) " (" re[i] ")" } }
    END { for (i = 1; i <= n; i++) if (!c[i]) print "cold .text glob matches no symbol: " re[i] }' $T/cold.re $T/syms >> $V   # MEMX-CSVIO-GLOB: a dead glob = FAIL
  # The `.rodata.*` globs of the cold block (named statics: the section is `.rodata.<mangled symbol>`, so the
  # glob matches the symbol name; they are OBJECT symbols in readelf, nm types them `t` as the section is AX). Statement lines only
  # (`*(...)`), so a glob quoted in a multi-line comment is not a pattern. Each matched symbol lies at or above HOT_END; a glob that
  # matches no symbol is reported as a NOTE (an anonymous `.Lanon` literal has no name to match, a renamed module shows up here).
  awk '/^[ \t]*\.text_fmt_slow/ { on = 1 } on && /^[ \t]*} > FLASH/ { exit } on' "$MEMX" | grep -E '^[ \t]*\*\(' \
    | grep -oE '\.rodata\.\*([A-Za-z0-9_*]|\[[^]]*\])+' | sed -e 's|^\.rodata\.||' -e 's|\*|.*|g' | sort -u > $T/cold_ro.re
  [ -s $T/cold_ro.re ] || echo "no .rodata cold pattern found in ${MEMX#$ROOT/} (.text_fmt_slow block)" >> $V
  arm-none-eabi-readelf -sW "$ELF" | awk '$4 == "OBJECT" && $2 ~ /^0*8/ { print $2, $8 }' > $T/objs
  awk -v Z=$HOT_END -v H=$HOT_HEX "$HEX"'
    NR == FNR { re[++n] = $0; next }
    { a = hex($1); for (i = 1; i <= n; i++) if ($2 ~ re[i]) { c[i]++; if (a < Z) print "cold rodata symbol below " H ": " $1 " " substr($2, 1, 110) " (" re[i] ")"; break } }
    END { for (i = 1; i <= n; i++) print (c[i] ? "info" : "note") " .rodata glob " re[i] ": " c[i] + 0 " symbols" > "/dev/stderr" }' $T/cold_ro.re $T/objs >> $V 2> $T/ro.info
  awk -v Z=$HOT_END -v H=$HOT_HEX -v USB_COLD='10usb_device6device.*(14get_descriptor|11control_out)|10usb_device12control_pipe|10usb_device10descriptor|10usb_device3bus.*(5alloc|8alloc_ep)|8UsbClass.*(29get_configuration_descriptors|10control_in|11control_out)' "$HEX"'
    # USB enumeration / control-request code is cold by design (memory.x cold block): exempt below (USB_COLD)
    ($3 ~ /^_RNv/ && $3 ~ /3app.*pass_|4pass.*pass_/) || $3 ~ /^_RINvNtNtCs[0-9A-Za-z]*_10hds307s_fw4pass[0-9]+[a-z_]+[0-9]+pass_/ || $3 ~ /6Shadow4poll|5Sweep4step|10usb_device|cortex_m_rt_main|11draw_screen|10scope_core7fft_mcu5SIN_Q$/ { h++; if (hex($1) >= Z && $3 !~ USB_COLD) print "hot symbol at or above " H ": " $1 " " substr($3, 1, 110) }
    END { if (h < 10) print "hot list found only " h " symbols (expected >= 10)" }' $T/syms >> $V
fi
if [ -n "${MCU_ARCH_HOST_TEST:-}" ]; then
  # cargo test cannot know whether the release ELF is current: check 6 runs in stack_frames.sh after each fw build
  echo "CHECK 6 placement on the release ELF: SKIP (host test; toolchain/flash/stack_frames.sh runs it on the fresh ELF)"
else report 6 "cold-module symbols below / hot-list symbols above $HOT_HEX (release ELF)" $V
  sed -e 's/^/    CHECK 6 /' $T/ro.info 2>/dev/null; fi
exit $fail
