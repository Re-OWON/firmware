#!/bin/bash
# facade (host register interface) verification (build host, cwd = hds307s/; spec docs/41 §4, register map docs/46):
# tb_v3.py runs Facade() under amaranth.sim (clock-step rows + the ns-timed bus sweep, EXMC-FACADE D3/D4),
# source damages that must FAIL, quick synth of the emitted facade.
# Last line: VERDICT facade PASS|FAIL v3=ok/bad f1=ok/bad v3dmg=<id><+|-|?>... (format: fpga/verify/README.md).
# f1 = the F1 checks of the timed tb (FIFO valid rising inside a read: underrun event + element kept; the D6 window
# sweep: every push offset either returned+popped or underrun+kept), judged apart from v3 (EXMC-FACADE D6 valid_q,
# review process/reviews/2026-12-12-exmc-facade-fable.md); both must be bad=0 for PASS.
#   toolchain/gf.sh run -j -n NAME -i fpga -- bash fpga/verify/facade/verify.sh
#   (local: AMARANTH_PY=<venv>/bin/python bash fpga/verify/facade/verify.sh; the quick synth needs the gf yosys)
set -e
B=facade; O=fpga/build/verify_$B; V=fpga/verify/$B; mkdir -p $O/full; ABS=$PWD
. fpga/verify/lib.sh   # PY, run_tb, synth, verdict
(cd fpga && $PY -m hds307s.emit $B $ABS/$O/full)
# Facade() under amaranth.sim (tb_v3.py); damages on a copied source tree. Prints "v3ok v3bad f1ok f1bad"
# GF_PREFLIGHT=1 (toolchain/gf_preflight.sh, PACE-5b): tb_v3.py is only byte-compiled, no amaranth.sim run; the damages
# still apply their source edits (anchor check), the counts are placeholders and the VERDICT is not judged
v3run() { if [ -n "${GF_PREFLIGHT:-}" ]; then $PY -m py_compile $ABS/$V/tb_v3.py || echo "PREFLIGHT-FAIL tb_v3.py does not compile" >&2
            echo 1 0 1 0; return; fi
          (cd fpga && $PY $ABS/$V/tb_v3.py "$1" 2>&1) | tee $O/tb_v3_$2.log | grep BAD | head -5 >&2 || true
          echo $(sed -n 's/^RESULT v3 ok=\([0-9]*\) bad=\([0-9]*\)$/\1 \2/p' $O/tb_v3_$2.log) \
               $(sed -n 's/^RESULT f1 ok=\([0-9]*\) bad=\([0-9]*\) .*$/\1 \2/p' $O/tb_v3_$2.log); }
read V3OK V3BAD F1OK F1BAD <<< "$(v3run $ABS/fpga good)"; echo "v3 sim: ok=$V3OK bad=$V3BAD; F1 case: ok=$F1OK bad=$F1BAD"
grep '^SWEEP ' $O/tb_v3_good.log || true
. fpga/verify/damage.sh   # srcdmg (EMIT=none: tb_v3.py runs the damaged copy's source); v3dmg= = DMARKS
# v3dmg_run TREE [f1]: "ok bad" of the v3 checks (f1: of the F1 checks; they count only for the FIFO-valid damages)
v3dmg_run() { local ok bad fok fbad; read ok bad fok fbad <<< "$(v3run $1 dmg_$DCLASS 2>/dev/null)"
              if [ "$2" = f1 ]; then echo $fok $fbad; else echo $ok $bad; fi; }
EMIT=none RUNNER=v3dmg_run
srcdmg E "events not cleared by W1C" 'events.eq((events & ~clear) | event_set)' 'events.eq(events | event_set)'
srcdmg K "commit error never raised" 'commit_error.eq(Cat(*errors).any())' 'commit_error.eq(0)'
srcdmg W "gen_jump (W event row) not on the write stream" 'Cat(*(waddr == a for a in rm.WSTREAM)).any()' 'Cat(*(waddr == a for a in rm.WSTREAM if rm.V3[a][1] != "W")).any()'
srcdmg A "APPLY rows applied at every clock (no pending hold)" 'with m.If(apply_ev):' 'with m.If(1):'
srcdmg Q "record_start dead (the recorder never restarts on run 0 -> 1 / stop release / ARM)" 'm.d.sync += self.cmd.record_start.eq(apply_ev)' 'm.d.sync += self.cmd.record_start.eq(0)'
srcdmg U "valid drop during a read not an underrun" '| (port.pop & ~port.valid))' ')'
srcdmg R "take_len row reads 0" 'rwords = {a: w for a, w in rwords.items() if a in self.present}' 'rwords = {a: (Const(0, 16) if rm.V3.get(a, ("",))[0] == "take_len" else w) for a, w in rwords.items() if a in self.present}'
srcdmg T "take_short row reads take_len (STOP-DEEP D5)" 'rwords = {a: w for a, w in rwords.items() if a in self.present}' 'rwords = {a: (rwords[a - 2] if rm.V3.get(a, ("",))[0] == "take_short" else w) for a, w in rwords.items() if a in self.present}'
srcdmg S "cmd_stats_snap strobe dead" 'getattr(self.cmd, field).eq(wr & (waddr == a))' 'getattr(self.cmd, field).eq(0)'
srcdmg C "caps gating off (product caps build the debug rows)" 'self.present = {a for a in rm.V3 if rm.has_row(a, caps)}' 'self.present = set(rm.V3)'
# timing damages (EXMC-FACADE D5)
srcdmg X "write taken 5 clocks after the NWE start (after NE0 rose at DSET 6)" 'WR_SAMPLE = 2 ' 'WR_SAMPLE = 5 '
srcdmg P "FIFO pop at the read start (read k = element k breaks)" 'port.pop.eq(rd_end & at_fifo & valid_q)' 'port.pop.eq(rd_start & at_fifo & valid_q)'
# D6 reverted = the live FIFO valid judged at rd_end (pre-D6 RTL: pop & valid in readout, underrun on ~valid at rd_end)
srcdmg F "D6 reverted: FIFO valid judged at rd_end (F1 silent slip)" 'port.pop.eq(rd_end & at_fifo & valid_q)' 'port.pop.eq(rd_end & at_fifo & port.valid)' f1
# D8 (review B1): wr one clock after the sample; damaged = wr in the sample clock (the users see the previous write's
# address / data)
srcdmg B "wr in the sample clock (previous write's address / data)" 'wr.eq(sample_at[-1])]' 'wr.eq(sample_at[-2])]'
dmg_done; EMIT= RUNNER=
synth $O/full $B
simok "$V3OK" "$V3BAD" && [ -n "$F1OK" ] && [ "$F1BAD" = 0 ] && [ "$DMG_OK" = 1 ] && R=PASS || R=FAIL
verdict $R "v3=$V3OK/$V3BAD f1=$F1OK/$F1BAD v3dmg=$DMARKS"
