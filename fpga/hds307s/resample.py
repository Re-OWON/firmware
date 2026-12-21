# Resampler (spec docs/35 §2, interface docs/31 §5), used by readout.py: one sample stream in, one out.
# Clock domain: the user's (core). Verified through fpga/verify/readout/.
# PASS: as is. ZIP: per group of `ratio` inputs the max then the min (stock order, ../docs/14). Any other mode value
# accepts nothing (i_ready 0). No interpolation here: the MCU interpolates (docs/35).
from amaranth.hdl import *
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from .eg4 import carry, less_than

MODE_PASS, MODE_ZIP = 0, 1



class Resampler(wiring.Component):
    def __init__(self):
        super().__init__({
            "mode": In(2), "ratio": In(16),
            "restart": In(1),                       # pulse: forget the group
            "i_valid": In(1), "i_data": In(signed(8)), "i_ready": Out(1),
            "space": In(1),                         # downstream has >= 3 free entries
            "o_valid": Out(1), "o_data": Out(signed(8)),
        })

    def elaborate(self, platform):
        m = Module()
        mode, ratio = self.mode, self.ratio
        # mode decodes registered (reader mode -> 2-bit compare -> i_ready -> reader CE had almost no timing margin);
        # mode is quasi-static per window, load point = mode + 1 clock, first use after the
        # restart, which comes >= 2 clocks after the readers set mode (readout CALC)
        is_pass, is_zip = Signal(name="is_pass"), Signal(name="is_zip")
        m.d.sync += [is_pass.eq(mode == MODE_PASS), is_zip.eq(mode == MODE_ZIP)]
        take = Signal()                           # an input sample is accepted this clock
        m.d.comb += take.eq(self.i_valid & self.i_ready)
        m.d.sync += self.o_valid.eq(0)

        # ---- ZIP: max / min over `ratio` inputs, then two outputs -----------------------------------------------------
        zcnt = Signal(16)
        zmax, zmin = Signal(signed(8), name="zmax"), Signal(signed(8), name="zmin")
        zpend = Signal(2)                           # 2: emit max, 1: emit min
        # zip input registered (input sample mux -> compare with zmax -> CE took 9.2 ns): min/max follow one clock
        # after the take; no take while the group's last sample is in that stage
        z_in, z_v, z_first, z_last = Signal(signed(8), name="z_in"), Signal(name="z_v"), Signal(name="z_first"), Signal(name="z_last")
        # ratio - 1 registered for the zip group end (mode mux -> ratio -> carry ->
        # compare took 10.3 ns); ratio is quasi-static per window, the readers restart >= 2 clocks after setting it
        # ratio itself registered first (the ratio net from the reader routed 2.5 ns before the 18-bit ratio - 1
        # carry and missed timing); ratio_m1 settles 2 clocks after ratio
        ratio_q = Signal(16, name="ratio_q")
        m.d.sync += ratio_q.eq(ratio)
        ratio_m1 = Signal(16, name="ratio_m1")
        m.d.sync += ratio_m1.eq(carry(m, "ratio_m1_next", ratio_q - 1, 17)[0:16])

        with m.If(self.restart):
            m.d.sync += [zcnt.eq(0), zpend.eq(0), z_v.eq(0)]
        with m.Elif(is_pass):
            m.d.comb += self.i_ready.eq(self.space)
            with m.If(take):
                m.d.sync += [self.o_valid.eq(1), self.o_data.eq(self.i_data)]
        with m.Elif(is_zip):
            m.d.comb += self.i_ready.eq((zpend == 0) & ~(z_v & z_last))
            m.d.sync += [z_v.eq(take), z_in.eq(self.i_data), z_first.eq(zcnt == 0), z_last.eq(zcnt == ratio_m1)]
            with m.If(take):
                with m.If(zcnt == ratio_m1):
                    m.d.sync += zcnt.eq(0)
                with m.Else():
                    m.d.sync += zcnt.eq(carry(m, "zcnt_next", zcnt + 1, 16))   # 16-bit on the carry chain
            with m.If(z_v):
                # compares on the carry chain (z_in > zmax as a LUT ripple into the zmax CE took 10.1 ns):
                # borrow of zmax - z_in = z_in > zmax, borrow of z_in - zmin = z_in < zmin (9-bit signed differences)
                in_above = less_than(m, "zmax_minus_in", zmax, z_in, 8)
                in_below = less_than(m, "in_minus_zmin", z_in, zmin, 8)
                nmax = Mux(z_first | in_above, z_in, zmax)
                nmin = Mux(z_first | in_below, z_in, zmin)
                m.d.sync += [zmax.eq(nmax), zmin.eq(nmin)]
                with m.If(z_last):
                    m.d.sync += zpend.eq(2)
            with m.Elif((zpend != 0) & self.space):
                m.d.sync += [self.o_valid.eq(1), self.o_data.eq(Mux(zpend == 2, zmax, zmin)), zpend.eq(zpend - 1)]
        return m
