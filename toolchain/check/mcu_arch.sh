#!/bin/bash
# MCU architecture gate, host-side (check 6 reads the release ELF, build fw first).
# code_gate.sh runs it with --no-elf and wants a PASS of each check but 6. Five checks
# (the numbers stay: 1 is gone, file sizes are in the quick gate); check 3 also greps the scope-core
# sources, because scope-core depends on regs and the compiler does not hold its allowlist. Each
# prints "CHECK n <name>: PASS|FAIL (<violations>)" and up to $LIST (default 8) violating lines;
# exit 1 if any check fails, 2 on an unknown argument. Usage: toolchain/check/mcu_arch.sh [-a]
# [--no-elf]   (-a lists every violation; --no-elf leaves out check 6, the quick gate uses it)
#   2 `gd32f3|cortex_m` (a manifest: `cortex-m`, not in a comment) only inside mcu/fw and
#     mcu/drivers (other crates' src and Cargo.toml; the root Cargo.toml only names versions);
#     the RAM loader (installer/ramloader/, where the tree has it) is scanned too
#   3 forbidden Cargo edges in mcu/*/Cargo.toml: fpga-model outside [dev-dependencies] (also
#     [target.<cfg>.dev-dependencies]) / the optional `span-port-model` feature; also refused: a
#     dependency line that enables `span-port-model` outside [dev-dependencies], a [features] line
#     that names it except its own definition (crate edges: the quick gate)
#   4 no `<file>.rs:<line>` reference in a comment (line numbers rot)
#   5 every `static` item in fw carries a one-line reason: ISR-shared | debugger-read | buffer >= 1
#     KB | taken-flag | static-lifetime (a value a `&'static` borrow needs) | release mark (a value
#     that only the release check reads out of the image), in a comment on the
#     same line or in the comment / attribute block directly above it
#   6 release ELF (mcu/target/thumbv7em-none-eabihf/release/hds307s-fw, FAIL when missing): no
#     symbol of a memory.x cold-block pattern below HOT_END (toolchain/flash/flashmap.py), no
#     hot-list symbol (pass_*, TakeRunner::poll, Sweep::step, usb, pass_draw, main, SIN_Q; each name
#     counted alone, 0 symbols = FAIL) above it (also every OBJECT symbol matched by a `.rodata.*`
#     glob of that block lies at or above it; per-glob counts are printed, a glob matching no symbol
#     is a NOTE line; a `.text.*` glob matching no symbol is a FAIL, but for the table ABSENT
#     of the board the ELF was built for; the must-be-cold tables
#     (FLAT_HZ, POW2_Q16, GRAMMAR, every console `lit!` static LIT): each in the ELF and at or above
#     HOT_END)
set -u
ROOT=$(cd "$(dirname "$0")/../.." && pwd)
MCU=$ROOT/mcu
LIST=8; NO_ELF=0
for a in "$@"; do
  case "$a" in -a) LIST=100000 ;; --no-elf) NO_ELF=1 ;; *) echo "mcu_arch.sh: unknown argument $a (usage: [-a] [--no-elf])" >&2; exit 2 ;; esac
done
fail=0
# decimal HOT_END ..
eval "$(python3 -I "$ROOT/toolchain/flash/flashmap.py" --sh)" || { echo "FAIL flashmap.py (memory.x FLASH line)"; exit 2; }
HOT_HEX=$(printf '0x%08x' "$HOT_END")
TREES=("$MCU"); [ ! -d "$ROOT/installer/ramloader" ] || TREES+=("$ROOT/installer/ramloader")
SRC() { find "${TREES[@]}" -path "$MCU/target" -prune -o -path '*/target' -prune -o -name '*.rs' -print | sort; }
report() {   # report <n> <name> <violations-file>
  local n=$(grep -c . "$3")
  if [ "$n" -eq 0 ]; then echo "CHECK $1 $2: PASS (0)"; else echo "CHECK $1 $2: FAIL ($n)"; head -n "$LIST" "$3" | sed 's/^/    /'; fail=1; fi
}
T=$(mktemp -d) || exit 2; V=$T/v
trap 'rm -rf -- "$T"' EXIT

# 2: target-specific crates only in fw, in mcu/drivers (the chip drivers fw and boot share), in
#    the target-only modules of the own bootloader (main.rs compiles these for target_os = "none"
#    only; its logic modules app, crc, layout, load, sequence stay checked) and in the
#    binary of the RAM loader (its library half stays checked: protocol, handler, header, areas,
#    runtime)
: > $V
{ SRC | grep -vE "^$MCU/(fw|drivers)/"; find "${TREES[@]}" -name Cargo.toml -not -path '*/target/*' -not -path "$MCU/fw/*" -not -path "$MCU/drivers/*"; } | grep -vE "^($MCU/(Cargo.toml|boot/(Cargo.toml|src/(chip|rescue|run|start)\.rs))|$ROOT/installer/ramloader/(Cargo.toml|build.rs|src/(adc|chip|clock|fmc|gpio|main|run|run/usb_registers|spi|start)\.rs))$" | sort | xargs grep -nE 'gd32f3|cortex_m|^[^#/]*cortex-m' 2>/dev/null | sed "s|^$ROOT/||" > $V
report 2 "gd32f3|cortex_m outside mcu/fw, mcu/drivers and the chip modules of mcu/boot" $V

# 3: forbidden Cargo edges. Per mcu/*/Cargo.toml (the manifests are the edges the compiler follows):
#   - fpga-model (the register model, a host test double) only in [dev-dependencies], or
#     [dependencies] with `optional = true` reachable only from the feature `span-port-model`
#     (fpgamap), never in a build of the fw
#   - scope-core (no bus access, no row address): every non-comment `regs` use in mcu/scope-core/src
#     (all files, the inline #[cfg(test)] modules too; `use regs`, `regs::<ROOT_CONST>`) must be one
#     of the generated field packers `regs::(gen_mode|fe_ch|ser_cfg)::`, `regs::TRIG_LATENCY`: a
#     number of the trigger block (no address, no access) that the smallest `post` is computed from;
#     docs/developer/47-record-contract.md, "Record", wants it from the generated register map, not typed a
#     second time in scope-core; or `regs::board::HAS_INTERLEAVE`: what the board can do (no address,
#     no access), from which the highest rate and the longest record follow
: > $V
for tf in "$MCU"/*/Cargo.toml; do
  crate=$(basename "$(dirname "$tf")")
  awk -v C="$crate" -v F="${tf#$ROOT/}" '
    # the table form is [dependencies.fpga-model] with its own lines
    function flush() { if (tbl && !opt && C != "fpga-model")
      print F ":" tblnr ": fpga-model outside [dev-dependencies] (" sec "): table form"; tbl = 0 }
    /^\[/ { flush(); sec = $0; gsub(/[ \t]/, "", sec); opt = 0
      if (sec ~ /dependencies\.fpga-model\]$/ && sec !~ /dev-dependencies\.fpga-model\]$/) { tbl = 1; tblnr = NR }
      next }
    /^[ \t]*#/ || /^[ \t]*$/ { next }
    tbl && /^[ \t]*optional[ \t]*=[ \t]*true/ { opt = 1 }
    sec ~ /dependencies\]$/ && sec !~ /^\[(target\..*\.)?dev-dependencies\]$/ {          # normal / build / target dependencies
      if ($0 ~ /^[ \t]*fpga-model[ \t]*[=.]/ && C != "fpga-model" && $0 !~ /optional[ \t]*=[ \t]*true/)
        print F ":" NR ": fpga-model outside [dev-dependencies] (" sec "): " $0
      if ($0 ~ /span-port-model/)       # the feature pulls fpga-model into the normal build
        print F ":" NR ": span-port-model enabled outside [dev-dependencies] (" sec "): " $0
    }
    sec == "[features]" && $0 ~ /fpga-model|span-port-model/ && $0 !~ /^[ \t]*span-port-model[ \t]*=/ {
      print F ":" NR ": fpga-model reachable from a feature other than span-port-model: " $0 }
    END { flush() }' "$tf" >> $V
done
# scope-core: strip `//` comments, drop the allowed packer paths, flag what is left of `regs::` /
# `use regs` / `extern crate regs`
find "$MCU/scope-core/src" -name '*.rs' | sort | xargs awk '
  { l = $0; sub(/\/\/.*/, "", l)
    gsub(/(^|[^A-Za-z0-9_.])regs::(gen_mode|fe_ch|ser_cfg)::/, " ", l)
    gsub(/(^|[^A-Za-z0-9_.])regs::(TRIG_LATENCY|board::HAS_INTERLEAVE)([^A-Za-z0-9_]|$)/, " ", l)
    if (l ~ /(^|[^A-Za-z0-9_.])regs::/ || l ~ /(^|[^A-Za-z0-9_])use[ \t]+(::)?\{?[ \t]*regs([^A-Za-z0-9_]|$)/ || l ~ /extern[ \t]+crate[ \t]+regs/)
      print FILENAME ":" FNR ": scope-core regs use outside the packer paths gen_mode|fe_ch|ser_cfg, TRIG_LATENCY and board::HAS_INTERLEAVE: " $0 }' | sed "s|^$ROOT/||" >> $V
report 3 "forbidden Cargo edges (fpga-model), scope-core regs allowlist" $V

# 4: file.rs:line references in comments
SRC | xargs grep -nE '//.*[A-Za-z0-9_]\.rs:[0-9]+' | sed "s|^$ROOT/||" > $V
report 4 ".rs:<line> reference in a comment" $V

# 5: static without a reason line (fw)
: > $V
for f in $(SRC | grep "^$MCU/fw/"); do
  awk -v F="${f#$ROOT/}" '
    function reasoned(s) { return s ~ /ISR-shared|debugger-read|buffer >= 1 ?KB|taken-flag|static-lifetime|release mark/ }
    /^[ \t]*(pub([ \t]*\([^)]*\))?[ \t]+)?static([ \t]+mut)?[ \t]+[A-Za-z_][A-Za-z0-9_]*[ \t]*:/ {
      ok = reasoned($0) || reasoned(block); if (!ok) print F ":" NR ": " $0; block = ""; next }
    /^[ \t]*(\/\/|#\[)/ { block = block "\n" $0; next }
    { block = "" }' "$f" >> $V
done
report 5 "static in fw without a reason line" $V

# 6: placement on the release ELF: a symbol matched by a cold-block module pattern of
# mcu/fw/memory.x (statements of the .text_fmt_slow output section) lies at or above HOT_END, a
# hot-list symbol (main loop pass_*, TakeRunner::poll, Sweep::step, usb_device, pass_draw (holds
# draw_screen), main, fft SIN_Q) lies below it. A missing ELF is a FAIL, never a pass.
# --no-elf leaves it out, visibly; stack_frames.sh runs this script after the fw build. Generic pass
# fns (_RINv) count when the fn's OWN path (anchored at the symbol start) is
# fw::pass::<mod>::pass_*. The pass_* alternatives match non-generic symbols
# only (_RNv): a generic cold fn whose type arguments name a pass closure (files::refs
# mask_band_show::<..pass_files..>) was a false hot hit. SYMS6=<file in `nm` format> replaces the nm
# of the text symbols (selftest samples). ELF6 / MEMX6 override the files (negative test: ELF6=<elf>
# MEMX6=<memory.x copy with a wrong pattern>).
: > $V
ELF=${ELF6:-$MCU/target/thumbv7em-none-eabihf/release/hds307s-fw}
MEMX=${MEMX6:-$MCU/fw/memory.x}
HEX='function hex(h,  i, v) { v = 0; for (i = 1; i <= length(h); i++) v = v * 16 + index("0123456789abcdef", substr(h, i, 1)) - 1; return v }'
if [ "$NO_ELF" = 1 ]; then :
elif [ ! -f "$ELF" ]; then echo "no release ELF at ${ELF#$ROOT/}: build fw first (cargo build --release -p hds307s-fw)" > $V
else
  # cold patterns: every `.text.*` glob inside the .text_fmt_slow block, comments stripped, glob ->
  # regex on the mangled name (GLOB-CLASS: a `[..]` class is kept, it reads the same as a regex; cut
  # at `[` it widened gen_mod[1-9][a-z]* to all of gen_mod)
  awk '/^[ \t]*\.text_fmt_slow/ { on = 1 } on && /^[ \t]*} > FLASH/ { exit } on' "$MEMX" | sed -e 's|/\*.*\*/||' | grep -v '^[ \t]*/\*' \
    | grep -oE '\.text\.\*([A-Za-z0-9_*]|\[[^]]*\])+' | sed -e 's|^\.text\.||' -e 's|\*|.*|g' | sort -u > $T/cold.re
  [ -s $T/cold.re ] || echo "no cold pattern found in ${MEMX#$ROOT/} (.text_fmt_slow block)" > $V
  # not local labels, not the read-only statics inside fns (`<fn>1B`, in .rodata)
  { if [ -n "${SYMS6:-}" ]; then cat "$SYMS6"; else arm-none-eabi-nm "$ELF"; fi; } | awk '$2 ~ /^[tT]$/ && $3 !~ /^\./ && $3 !~ /1B$/' > $T/syms
  # The board of the ELF: the type of its ADC side (field of the main loop's state, a name in the
  # debug information) and the board that has this type in fpgamap/src/adc_side.rs. No HDS_BOARD of
  # the shell: it need not be the one the ELF was built with. None or two boards = FAIL.
  arm-none-eabi-readelf -p .debug_str "$ELF" 2> /dev/null | sed 's/^ *\[ *[0-9a-f]*\]  *//' | sort -u > $T/names
  BOARD=$(sed -nE -e 's/^impl BoardParts for Board<([A-Z0-9_]+)> \{$/\1/p' -e 's/^ *type Adc =.*[^A-Za-z0-9_]([A-Za-z0-9_]+)>?;$/\1/p' \
      "$MCU/fpgamap/src/adc_side.rs" | paste -d ' ' - - \
    | awk 'NR == FNR { of[$2] = of[$2] " " $1; next } $0 in of { printf "%s", of[$0] }' - $T/names | sed 's/^ //')
  case "$BOARD" in ''|*' '*) echo "the ELF names no single board (ADC side in its debug information: '$BOARD')" >> $V ;; esac
  # Cold patterns a board has no code for: <board> <pattern> <reason>, the only place for them. Any
  # other empty pattern is a FAIL, and so is one named here that has a symbol.
  awk -v B="$BOARD" '$1 == B { print $2 }' > $T/absent.re <<'ABSENT'
HDS2102_LS .*7fpgamap5phase.* its ADC sends its own clock: no phase stepper, no scan
HDS2202_LS .*7fpgamap5phase.* its ADC sends its own clock: no phase stepper, no scan
ABSENT
  awk -v Z=$HOT_END -v H=$HOT_HEX -v B="$BOARD" "$HEX"'
    FILENAME ~ /absent\.re$/ { absent[$0]; next }
    FILENAME ~ /cold\.re$/ { re[++n] = $0; next }
    { a = hex($1); m = 0; for (i = 1; i <= n; i++) if ($3 ~ re[i]) { c[i]++; if (!m++ && a < Z) print "cold symbol below " H ": " $1 " " substr($3, 1, 110) " (" re[i] ")" } }
    END { for (i = 1; i <= n; i++) {
            if (!c[i] && !(re[i] in absent)) print "cold .text glob matches no symbol: " re[i]
            if (c[i] && re[i] in absent) print "cold .text glob has a symbol, but " B " is said to have none: " re[i] } }' $T/absent.re $T/cold.re $T/syms >> $V   # MEMX-CSVIO-GLOB: a dead glob = FAIL
  # The `.rodata.*` globs of the cold block (named statics: the section is
  # `.rodata.<mangled symbol>`, so the glob matches the symbol name; they are OBJECT symbols in
  # readelf, nm types them `t` as the section is AX). Statement lines only (`*(...)`), so a glob
  # quoted in a multi-line comment is not a pattern. Each matched symbol lies at or above HOT_END; a
  # glob that matches no symbol is reported as a NOTE (an anonymous `.Lanon` literal has no name to
  # match, a renamed module shows up here).
  awk '/^[ \t]*\.text_fmt_slow/ { on = 1 } on && /^[ \t]*} > FLASH/ { exit } on' "$MEMX" | grep -E '^[ \t]*\*\(' \
    | grep -oE '\.rodata\.\*([A-Za-z0-9_*]|\[[^]]*\])+' | sed -e 's|^\.rodata\.||' -e 's|\*|.*|g' | sort -u > $T/cold_ro.re
  [ -s $T/cold_ro.re ] || echo "no .rodata cold pattern found in ${MEMX#$ROOT/} (.text_fmt_slow block)" >> $V
  arm-none-eabi-readelf -sW "$ELF" | awk '$4 == "OBJECT" && $2 ~ /^0*8/ { print $2, $8 }' > $T/objs
  awk -v Z=$HOT_END -v H=$HOT_HEX "$HEX"'
    NR == FNR { re[++n] = $0; next }
    { a = hex($1); for (i = 1; i <= n; i++) if ($2 ~ re[i]) { c[i]++; if (a < Z) print "cold rodata symbol below " H ": " $1 " " substr($2, 1, 110) " (" re[i] ")"; break } }
    END { for (i = 1; i <= n; i++) print (c[i] ? "info" : "note") " .rodata glob " re[i] ": " c[i] + 0 " symbols" > "/dev/stderr" }' $T/cold_ro.re $T/objs >> $V 2> $T/ro.info
  # tables that stay cold whatever the globs say (a rename would move one with only a NOTE)
  awk -v Z=$HOT_END -v H=$HOT_HEX -v TABLES='FLAT_HZ POW2_Q16 LIT GRAMMAR' "$HEX"'
    BEGIN { n = split(TABLES, t, " ") }
    { for (i = 1; i <= n; i++) if ($2 ~ (length(t[i]) t[i] "$")) {
        c[i]++; if (hex($1) < Z) print "must-be-cold table below " H ": " $1 " " $2 } }
    END { for (i = 1; i <= n; i++) if (!c[i]) print "must-be-cold table not in the ELF: " t[i] }' $T/objs >> $V
  awk -v Z=$HOT_END -v H=$HOT_HEX -v USB_COLD='10usb_device6device.*(14get_descriptor|11control_out)|10usb_device12control_pipe|10usb_device10descriptor|10usb_device3bus.*(5alloc|8alloc_ep)|8UsbClass.*(29get_configuration_descriptors|10control_in|11control_out)' "$HEX"'
    # USB enumeration / control-request code is cold by design (memory.x cold block): USB_COLD, not counted
    # Every name of the hot list is counted alone, 0 matches = FAIL (a rename, or a generic type
    # whose symbol the pattern misses, would leave the name unchecked). An inlined name
    # (draw_screen) is not on the list: its code is in pass_draw, which has its own row.
    function pass(s) {
      return (s ~ /^_RNv/ && s ~ /3app.*pass_|4pass.*pass_/) ||
             s ~ /^_RINvNtNtCs[0-9A-Za-z]*_10hds307s_fw4pass[0-9]+[a-z_]+[0-9]+pass_/ }
    BEGIN {
      name[1] = "pass_*"; name[2] = "TakeRunner::poll"; re[2] = "10TakeRunner4poll"
      # generic Sweep<.., E>::step: ..5sweepINt.._5SweepNt..E4stepINt..
      name[3] = "Sweep::step"; re[3] = "5Sweep(4step|N.*E4step)"
      name[4] = "usb_device"; re[4] = "10usb_device"
      name[5] = "main"; re[5] = "cortex_m_rt_main"
      name[6] = "fft SIN_Q"; re[6] = "10scope_core7fft_mcu5SIN_Q$"
      name[7] = "pass_draw (the code of draw_screen)"; re[7] = "4pass6screen9pass_draw$"
      n = 7 }
    { for (i = 1; i <= n; i++) if (i == 1 ? pass($3) : $3 ~ re[i]) {
        if ($3 ~ USB_COLD) continue     # cold by design: no hot symbol, no stand-in for the name
        h[i]++
        if (hex($1) >= Z)
          print "hot symbol at or above " H ": " $1 " " substr($3, 1, 110) } }
    END { for (i = 1; i <= n; i++) if (!h[i])
            print "hot list: no symbol matches " name[i] (re[i] == "" ? "" : " (" re[i] ")") }' $T/syms >> $V
fi
if [ "$NO_ELF" = 1 ]; then
  echo "CHECK 6 placement on the release ELF: SKIP (--no-elf; toolchain/flash/stack_frames.sh runs it on the fresh ELF)"
else report 6 "cold-module symbols below / hot-list symbols above $HOT_HEX (release ELF)" $V
  sed -e 's/^/    CHECK 6 /' $T/ro.info 2>/dev/null; fi
exit $fail
