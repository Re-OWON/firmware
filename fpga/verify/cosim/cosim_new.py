"""Python bridge to the co-simulation model of this design's top (libcosim_s7top*.so, built in
fpga/verify/cosim, used by the register replay of fpga/verify/v3stim). On the board the data bits
13 and 14 of the bus are swapped between MCU and FPGA; the chip wrapper undoes that
(docs/43-top.md), and the model is the top without that wrapper. So RawFpga passes the MCU's values
to the bus unchanged, while its base class Fpga (the ctypes bridge of the build tools, which are not
in this tree) swaps the two bits."""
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
        loopback (adc a = adc b = (DAC code >> 6) - 128, two's complement). Exits when the library
        has no cs_adc_src."""
        if not hasattr(self.lib, "cs_adc_src"):
            raise SystemExit("BAD A: the cosim lib has no cs_adc_src (no DAC loopback)")
        self.lib.cs_adc_src(1 if loop else 0)


def model(name):
    """The model of another netlist, by library name: C.Fpga, which swaps the data bits 13 and
    14. A name that starts with s7 is this design's top; it is refused here, because the register
    replay of fpga/verify/v3stim drives it through RawFpga."""
    if not name.startswith("s7"):
        return C.Fpga(name)
    raise SystemExit("stock-firmware scenarios do not run on the s7 top (interface v3 only): use fpga/verify/v3stim")


def lib_stamp(name):
    """File name and build time of the model library, kept with every recorded run: runs made with
    different builds are not comparable sample by sample. S7TOP_LIB names the library of this tree
    (parallel jobs share the model directory)."""
    lib = os.environ.get("S7TOP_LIB") if name.startswith("s7") else None
    lib = lib or os.path.join(ROOT, "toolchain", "ext", "cosim", "libcosim_%s.so" % name)
    if not os.path.exists(lib):
        return "%s missing" % os.path.basename(lib)
    return "%s %s" % (os.path.basename(lib), time.strftime("%Y-%m-%dT%H:%M", time.localtime(os.path.getmtime(lib))))

