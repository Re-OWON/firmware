"""Python bridge to the co-simulation model of this design's top (libcosim_s7top*.so from
fpga/verify/cosim/build.sh; used by fpga/verify/v3stim/replay.py). The top has no D13/D14 swap (the
board swap sits in the chip wrapper, docs/43): RawFpga passes MCU values straight to the bus (the
Fpga class of the build tools' cosim module swaps them for the stock netlists)."""
import ctypes
import os
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.join(HERE, "..", "..", "..")
sys.path.insert(0, os.path.join(ROOT, "toolchain", "cosim"))
import cosim_fpga as C  # noqa: E402  (no unicorn needed)


class RawFpga(C.Fpga):
    def write(self, reg, v):
        self.n_acc += 1
        if self.log is not None:
            self.log.append((self.now(), "w", reg, v & 0xFFFF))
        self.lib.cs_write(reg, v & 0xFFFF)

    def read(self, reg):
        self.n_acc += 1
        v = self.lib.cs_read(reg)
        if self.log is not None:
            self.log.append((self.now(), "r", reg, v))
        return v

    def write_n(self, reg, vals):
        for v in vals:
            self.write(reg, v)

    def read_n(self, reg, n):
        return [self.read(reg) for _ in range(n)]

    def poll(self, reg, mask, gap_ns=1000, max_ns=1e6):
        v = self.lib.cs_poll(reg, mask, float(gap_ns), float(max_ns))
        return None if v < 0 else v

    def adc_source(self, loop):
        """ADC source of cosim_top.v (adc_loop): False = the ramp (power-up), True = the DAC
        loopback (adc a = adc b = (DAC code >> 6) - 128, two's complement); a lib built before
        cs_adc_src existed has no loopback"""
        if not hasattr(self.lib, "cs_adc_src"):
            raise SystemExit("BAD A: the cosim lib has no cs_adc_src (no DAC loopback)")
        self.lib.cs_adc_src(1 if loop else 0)


def model(name):
    """a stock/recovered netlist -> C.Fpga (swap1314); this design's top ('s7...') speaks interface
    v3 only, so the stock-firmware scenarios do not apply to it: it is driven by fpga/verify/v3stim
    (RawFpga)"""
    # v3stim/run.sh points S7TOP_LIB at this tree's libcosim_s7top_<sha>.so (parallel jobs share the
    # model directory)
    if not name.startswith("s7"):
        return C.Fpga(name)
    raise SystemExit("stock-firmware scenarios do not run on the s7 top (interface v3 only): use fpga/verify/v3stim")


def lib_stamp(name):
    """the model library's path + build time, kept in every pickle: a stock lib rebuild moves the
    ADC path by a capture clock, so stock pickles from different lib builds are never compared"""
    lib = os.environ.get("S7TOP_LIB") if name.startswith("s7") else None
    lib = lib or os.path.join(ROOT, "toolchain", "ext", "cosim", "libcosim_%s.so" % name)
    if not os.path.exists(lib):
        return "%s missing" % os.path.basename(lib)
    return "%s %s" % (os.path.basename(lib), time.strftime("%Y-%m-%dT%H:%M", time.localtime(os.path.getmtime(lib))))

