# Front end + trigger bench build (cwd = fpga/; run by fpga/scope/verify/trig_align/verify.sh):
# one module `trig_align` that holds the emitted front end and the emitted trigger (small counters,
# as the trigger bench) connected by `raw`, as fpga/scope/top.py connects them, and
# trig_align_n.vh in OUTDIR with the timing numbers the bench takes from the package (never typed in
# the bench): FE_REC_D, FE_SETTLE_CLOCKS, TR_LATENCY, TRIG_AHEAD (Trigger.AHEAD, the contract's
# bound, docs/developer/47-record-contract.md, "Element stream and trigger"). The package hds307s is taken
# from the current
#   directory: cd fpga && "$AMARANTH_PY" scope/verify/trig_align/emit_tb.py OUTDIR
import os, sys
sys.path.insert(0, os.getcwd())
from amaranth.back import verilog
from amaranth.hdl import Module
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out, connect

from scope.iface import AdcIn, RecStream, RawStream, TriggerDebug, TriggerPort, Commands
from scope.frontend import FrontEnd, FrontendSettings, REC_D, SETTLE_CLOCKS
from scope.trigger import Trigger, TriggerSettings

MEAN_BITS = 8


class TrigAlign(wiring.Component):
    """front end -> raw -> trigger; the rec stream, the raw stream and the trigger ports are
    visible"""
    def __init__(self):
        super().__init__({
            "adc": In(AdcIn), "settings": In(FrontendSettings), "tset": In(TriggerSettings), "restart": In(1),
            "cmd": In(Commands), "timebase": In(MEAN_BITS),
            "trig": Out(TriggerPort), "debug": Out(TriggerDebug), "rec": Out(RecStream), "raw": Out(RawStream),
        })

    def elaborate(self, platform):
        m = Module()
        m.submodules.fe = fe = FrontEnd()
        m.submodules.tr = tr = Trigger(tick_bits=6, timeout_bits=9, mean_bits=MEAN_BITS)
        connect(m, fe.raw, tr.raw)
        m.d.comb += [
            fe.adc.a.eq(self.adc.a), fe.adc.b.eq(self.adc.b), fe.settings.eq(self.settings),
            tr.settings.eq(self.tset), tr.restart.eq(self.restart), tr.cmd.eq(self.cmd), tr.timebase.eq(self.timebase),
            tr.trig.arm.eq(self.trig.arm),
            self.trig.event.eq(tr.trig.event), self.trig.idx.eq(tr.trig.idx), self.trig.lane.eq(tr.trig.lane),
            self.debug.forced.eq(tr.debug.forced),
            self.rec.valid.eq(fe.rec.valid), self.rec.elem.eq(fe.rec.elem), self.raw.beat.eq(fe.raw.beat),
        ]
        return m


if len(sys.argv) != 2:
    sys.exit("usage: %s OUTDIR" % sys.argv[0])
out = sys.argv[1]
os.makedirs(out, exist_ok=True)
with open(os.path.join(out, "trig_align.v"), "w") as f:
    f.write(verilog.convert(TrigAlign(), name="trig_align", emit_src=False))
with open(os.path.join(out, "trig_align_n.vh"), "w") as f:
    f.write("`define FE_REC_D %d\n`define FE_SETTLE_CLOCKS %d\n`define TR_LATENCY %d\n`define TRIG_AHEAD %d\n" % (
        REC_D, SETTLE_CLOCKS, Trigger.LATENCY, Trigger.AHEAD))
print("wrote trig_align.v and trig_align_n.vh")
