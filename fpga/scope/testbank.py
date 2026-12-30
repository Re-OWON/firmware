# Unit test bank (spec docs/44): on-device self-tests packed into the image, read over the bus by a
# host tool; the row layout is in the docstring of UnitTestBank. Instantiated by chip.py
# (u_testbank) in the debug and unit images; the product image has no bank. No MCU firmware
# function reads or writes it (regmap_v3.check(): no TEST_ROWS address on a v3 register or a base
# row). Readable without any running clock, like the 0xBE image ID: a read of a row drives its
# entry through a mux on the address pads (no register on the read path, no write decode), so a
# device with a dead PLL still reads which clocks run. Verification: fpga/scope/verify/chip/ (chip
# testbench, -DTEST for the debug image, -DUT for the unit image).
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Instance, Module, Signal
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out

from . import regmap_v3
from .iface import TIME_BITS
from common.cdc import cross_flag
from common.eg4 import block_ram, kept_inverter, mult18, read_port, write_port

CNT_BITS = TIME_BITS                    # clock row counters = the core timebase width
REG_UT_REV = next(a for a, (name, _) in regmap_v3.TEST_ROWS.items() if name == "ut_rev")
# 0x91, first page-1 row
REG_UT_FIRST = min(a for a, (_, c) in regmap_v3.TEST_ROWS.items() if "debug" in c)
CNT_SHIFT = 12                          # entry = counter bits 27..12
PROBE_DEPTH = 512
WRITE_ADDR = 5
WRITE_DATA = 0xA5C3
# `armed` rises 2^24 ps clocks (134 ms) after power-up: the A2 carry ones and the A6 capture enables
ARM_SHIFT = 24
TDC_WIN_BITS = 15                       # 2^15 captures per window (262 us)
# A1 kept LUT stages (even: launch polarity); sized by the timing prediction
TDC_LUT_N = 8
# A2 carry bits (all ones + launch at bit 0 -> carry out); sized as A1
TDC_CARRY_N = 48
TDC_FAN_STAGES = 4                      # A3 kept LUT stages ...
# ... each net also on the D pin of 16 kept FFs (distinct CE bits: never merged)
TDC_FAN_LOAD = 16
# A5 kept LUT stages before the MULT18 (even): launch -> a[0] alone is predicted at -0.08 / +0.40
# ns vs ref = a TDC wrap at 0; LUT4 = A1 class
TDC_DSP_LUT_N = 4
TDC_DUTS = ("half", "lut", "carry", "fan", "bram", "dsp")
# A6 capture pairs ut_ocv_cap_<k> / _s, D = the launch net direct
TDC_OCV_N = 64
# A6 index +1 every 2^11 windows (537 ms; 2^4 = 4 ms would be < one 37 ms SCPI query: the host
# 0xD8, 3x hold, 0xD8 (~185 ms) needs an equal index); one shared counter
TDC_OCV_DWELL = 11


def init_word(a):
    """BRAM probe INIT pattern: low 9 bits = address, high 7 bits = inverted address bits 6..0
    (no two words equal)"""
    return (a & 0x1FF) | ((~a & 0x7F) << 9)


# the clock row of each counted domain (`ps` runs on the clock of the ADC and DAC pads too)
UT_CLOCKS = {"ut_10m": "ut_clk_10m", "ps": "ut_clk_pll0ref", "ut_lcd_out": "ut_clk_lcd_out", "lcd": "ut_clk_lcd_pix",
             "ut_pll0_fb": "ut_clk_pll0_fb", "core": "ut_clk_cap125"}
# the domains only the test bank uses; core, lcd and ps are the shared ones of chip.py
LOCAL_DOMAINS = {"ut_10m": "clk_10m", "ut_lcd_out": "clk_lcd_out", "ut_pll0_fb": "pll0_fb"}


class UnitTestBank(wiring.Component):
    """Rows of the bank (addresses of regmap_v3.TEST_ROWS). Page 1 0x91..0x9F is in the debug and
    unit images, the TDC rows 0xD8..0xDF with ut_rev 0x90 only in the unit image (HDS_IMAGE=unit).
    The exception to the clockless read is the `core` row: it reads the core's shared timebase
    (Top.timebase, counted in top.py, input core_count), which counts from the release of the core
    from reset and is 0 while it is held; a running core clock whose release never comes reads as
    stopped (row 0x4A tells the two apart).
    Page 1 (debug and unit images):
      0x91..0x97  (0x93 is no row) edge counter of each global clock (UT_CLOCKS), bits 27..12 of a
                  free-running 28-bit counter in that clock, Gray coded and registered in its own
                  clock (an asynchronous read sees at most one bit in flight); the host reads an
                  entry twice ~1 s apart: f = delta * 4096 / dt (16 bits wrap after 2.1 s at
                  125 MHz)
      0x99        bit 0 PLL3 extlock, bit 1 PLL0 extlock (raw PLL outputs; secondary evidence, the
                  counters decide; read twice)
      0x9A/0x9B   PLL0 psdone / psstep pulses since power-up (`ps` clock, Gray coded).
                  One psdone per psstep, measured on the unit: equal deltas over a phase sweep
                  (268 / 268); the totals differed by one psdone since power-up.
                  HYPOTHESIS: that one is the rise from the power-up value 0 of the registers to
                  psdone high at rest; 0x9A = 1 before the first step would prove it
      0x9C..0x9F  BRAM probe in `ut_10m` after power-up: 512 x 16 block RAM with an INIT pattern
                  read back at every address, then a write to one address and a read of it in the
                  next clock: 0x9C = bit 0 done, bit 1 init mismatch seen; 0x9D = init mismatch
                  count; 0x9E is no row (reads 0); 0x9F = the read after the write (WRITE_DATA if
                  the write took)
    TDC rows (unit image):
      0x90        layout revision UNIT_REV (the host refuses a decode against another layout; the
                  debug image reads 0)
      0xD8        bits 3..0 TDC window sequence (+1 per window), bit 4 armed (2^24 ps clocks after
                  power-up), bits 10..5 arm A6 index of 0xDF
      0xD9..0xDE  TDC holds of arms A0 half / A1 lut / A2 carry / A3 fan / A4 bram / A5 dsp (4 LUT4
                  + MULT18 input-register setup on the capture clock): ones of diff_k in the last
                  2^15 captures
      0xDF        arm A6 on-chip variation: hold of capture pair 0xD8[10:5]
    TDC (time-to-digital converter: measures path delays on silicon by sweeping the capture clock
    phase; arms A0..A6 = the paths under test): launch = toggle FF in `ps` (clk_125_pll0ref, never
    stepped), captures in `ut_core` = clk_cap125_ps (PLL0 C1, stepped by the host over cap_phase
    0xB0 / cmd_cap_phase 0xB1); diff_k = cap_k ^ cap_ref after a second FF: 1 while the capture
    phase is in [t_ref, t_k) mod 8 ns -> delay_k = 125 ps x sum over the 64 phases of hold_k /
    32768. Every DUT keeps the launch polarity (even inversions, BRAM INIT inverted), else hold
    reads 1 - delay / 8 ns."""
    def __init__(self, kind):
        # image kind (regmap_v3.IMAGE_KINDS): selects the TEST_ROWS built. Page 1 always
        self.kind = kind
        super().__init__({
            **{net: In(1) for net in LOCAL_DOMAINS.values()},      # global clocks (clocks.py)
            # the core's shared timebase (Top.timebase, `core` clocks since power-up): the `core`
            # row
            "core_count": In(CNT_BITS),
            "addr": In(8),              # EXMC address pads a16..a23
            "ncs": In(1, init=1), "noe": In(1, init=1),
            "pll_lock": In(2),          # bit 0 PLL3, bit 1 PLL0
            "psdone": In(1),            # PLL0
            "psstep": In(1),            # PLL0 (`ps` domain)
            "rd": Out(1),               # a read of the bank is on the bus (drive the pads)
            "d_out": Out(16),           # the entry read
        })

    def elaborate(self, platform):
        m = Module()
        self.entries = {}               # TEST_ROWS name -> 16-bit value read at its address
        for name, net in LOCAL_DOMAINS.items():
            m.domains += ClockDomain(name, reset_less=True)
            m.d.comb += ClockSignal(name).eq(getattr(self, net))
        # delay measurement captures: both edges of the capture clock
        if self.kind == "unit":
            for name, edge in (("ut_core", "pos"), ("ut_core_n", "neg")):
                m.domains += ClockDomain(name, clk_edge=edge, reset_less=True)
                m.d.comb += ClockSignal(name).eq(ClockSignal("core"))

        # page 1 (debug and unit images)
        m.d.comb += self.entry("ut_pll_lock").eq(self.pll_lock)
        self.clock_counters(m)
        if self.kind == "unit":         # the TDC rows
            armed = self.arm_delay(m)
            m.d.comb += self.entry("ut_rev").eq(regmap_v3.UNIT_REV)
            launch, dut = self.tdc_paths(m, armed)
            ref_s, win_end, take, seq = self.tdc_windows(m, launch, dut)
            idx_hold = self.tdc_ocv(m, armed, launch, ref_s, win_end, take)
            m.d.comb += self.entry("ut_tdc_status").eq(Cat(seq, armed, idx_hold))
        self.phase_step_counts(m)
        self.bram_check(m)
        self.read_mux(m)
        return m

    def entry(self, name):
        """the 16-bit value read at the address of TEST_ROWS entry `name`"""
        self.entries[name] = Signal(16, name=name)
        return self.entries[name]

    def clock_counters(self, m):
        """rows 0x91..0x97 without 0x93: one 28-bit edge counter per clock (Gray value registered,
        read asynchronously); the `core` row reads the core's timebase (core_count), no own
        counter"""
        for dom, row_name in UT_CLOCKS.items():
            row = self.entry(row_name)
            if dom == "core":
                cnt = self.core_count
            else:
                cnt = Signal(CNT_BITS, name="ut_cnt_%s" % dom)
                m.d[dom] += cnt.eq(cnt + 1)
            top = cnt[CNT_SHIFT:]
            m.d[dom] += row.eq(top ^ (top >> 1))

    def arm_delay(self, m):
        """`armed` rises once, 2^24 ps clocks after power-up. Its register output is not a
        constant, so the A2 carry ones and the A6 capture enables built from it are not folded by
        synthesis."""
        armed_cnt = Signal(ARM_SHIFT + 1, name="ut_arm_cnt")             # MSB = armed
        armed = armed_cnt[-1]
        with m.If(~armed):
            m.d.ps += armed_cnt.eq(armed_cnt + 1)
        return armed

    def tdc_paths(self, m, armed):
        """TDC launch and the paths under test A0..A5: -> (launch net, {name: net at the end of the
        path})"""
        launch = Signal(name="ut_tdc_launch", attrs={"keep": 1})
        m.d.ps += launch.eq(~launch)
        # A0: the launch net into a falling-edge FF
        dut = {"half": launch}
        # A1: kept inverters, one LUT each
        x = launch
        for i in range(TDC_LUT_N):
            x = kept_inverter(m, "ut_tdc_lut%d" % i, x)
        dut["lut"] = x
        # A2: all ones + launch at bit 0 on the carry chain; the ones = `armed` (not a constant the
        # synthesis folds; carry out = launch once armed)
        ones = Cat(*[armed] * TDC_CARRY_N)
        # fpga/common/flow/tdc_cells.py finds it by name
        tdc_carry = Signal(TDC_CARRY_N + 1, name="ut_tdc_carry")
        m.d.comb += tdc_carry.eq(ones + launch)
        dut["carry"] = tdc_carry[-1]
        # A3: one CE bit per load FF (rotating)
        fan_ce = Signal(TDC_FAN_LOAD, name="ut_tdc_fan_ce", init=1)
        m.d.ps += fan_ce.eq(fan_ce.rotate_left(1))
        x = launch
        for i in range(TDC_FAN_STAGES):
            s = kept_inverter(m, "ut_tdc_fan%d" % i, x)
            for j in range(TDC_FAN_LOAD):
                q = Signal(name="ut_tdc_fan%d_load%d" % (i, j), attrs={"keep": 1})
                with m.If(fan_ce[j]):
                    m.d.ps += q.eq(s)
            x = s
        dut["fan"] = x
        # A4: block RAM clk -> do in `ps`; address bit 0 = launch, INIT bit 0 = not (address bit 0)
        # -> do[0] = launch
        m.submodules.ut_tdc_mem = tmem = block_ram(16, PROBE_DEPTH, [0 if a & 1 else 0xFFFF for a in range(PROBE_DEPTH)])
        trp = read_port(tmem, "ut_tdc_mem_read", domain="ps")
        t_hi = Signal(8, name="ut_tdc_bram_addr_hi")
        with m.If(launch):
            m.d.ps += t_hi.eq(t_hi + 1)
        m.d.comb += [trp.addr.eq(Cat(launch, t_hi)), trp.en.eq(1)]
        dut["bram"] = trp.data[0]
        # A5: MULT18 setup (input register a, INPUTREGA as every image multiplier) clocked by the
        # capture clock: a[0] = launch behind TDC_DSP_LUT_N kept LUTs (own chain, A1 untouched), b =
        # 1 -> p[0] = a[0] two `ut_core` clocks later (even: polarity kept; no other capture moves)
        x = launch
        for i in range(TDC_DSP_LUT_N):
            x = kept_inverter(m, "ut_tdc_dsplut%d" % i, x)
        dut["dsp"] = mult18(m, "ut_tdc_dsp", x, Const(1, 1), domain="ut_core")[0]
        return launch, dut

    def capture(self, m, name, d, dom):
        """capture FF of `d` in `dom`, then a second FF in `ut_core`: -> the second FF's output"""
        c = Signal(name="ut_tdc_cap_%s" % name, attrs={"keep": 1})
        c_s = Signal(name="ut_tdc_cap_%s_s" % name)
        m.d[dom] += c.eq(d)
        m.d.ut_core += c_s.eq(c)
        return c_s

    def tdc_windows(self, m, launch, dut):
        """captures of A0..A5 against the reference, counted per window of 2^15 captures; rows
        0xD9..0xDE: -> (reference capture, first clock of a window, `take` strobe of a window end,
        window sequence)"""
        ref_s = self.capture(m, "ref", launch, "ut_core")
        win = Signal(TDC_WIN_BITS, name="ut_tdc_win")
        # = 1 in the first clock of a window
        win_end = Signal(name="ut_tdc_win_end")
        # The rows 0xD8..0xDF are binary words read without a clock, so they must not change during
        # a read: the results of a window are taken over only while no read of these rows is on the
        # bus. The bus decode is registered once (a decode of pads glitches), then crosses through
        # the library synchronizer: `read_s` follows the bus by 3 clocks (24 ns), far less than one
        # bus read; after the read it falls 3 clocks late. A window that ends during a read is
        # dropped as a whole (holds, sequence and index together), the next one follows 262 us
        # later.
        tdc_rows = [a for a in regmap_v3.TEST_ROWS if regmap_v3.in_window(a, "unit_tdc") or a == REG_UT_REV]
        read_q, read_s = Signal(name="ut_tdc_read_q"), Signal(name="ut_tdc_read_s")
        m.d.ut_core += read_q.eq(Cat(self.addr == a for a in tdc_rows).any() & ~self.ncs & ~self.noe)
        cross_flag(m, read_q, read_s, "ut_core", name="ut_tdc_read_sync")
        # this window's results go to the rows
        take = Signal(name="ut_tdc_take")
        m.d.comb += take.eq(win_end & ~read_s)
        m.d.ut_core += Cat(win, win_end).eq(win + 1)
        for name in TDC_DUTS:
            diff = Signal(name="ut_tdc_diff_%s" % name)
            ones_k = Signal(16, name="ut_tdc_ones_%s" % name)
            hold = Signal(16, name="ut_tdc_hold_%s" % name)
            m.d.comb += diff.eq(self.capture(m, name, dut[name], "ut_core_n" if name == "half" else "ut_core") ^ ref_s)
            # every capture counted in exactly one window
            with m.If(win_end):
                m.d.ut_core += ones_k.eq(diff)
            with m.Else():
                m.d.ut_core += ones_k.eq(ones_k + diff)
            with m.If(take):
                m.d.ut_core += hold.eq(ones_k)
            # 0xD9..0xDE ut_tdc_hold_<name>
            self.entries[hold.name] = hold
        seq = Signal(4, name="ut_tdc_seq")
        with m.If(take):
            m.d.ut_core += seq.eq(seq + 1)
        return ref_s, win_end, take, seq

    def tdc_ocv(self, m, armed, launch, ref_s, win_end, take):
        """A6 on-chip variation: the same launch net into TDC_OCV_N capture pairs placed freely;
        per pair delay_k - core_k (clock arrival) from the same sweep as A0..A5, read one pair at a
        time behind a 64:1 mux (row 0xDF): -> the index of the pair whose hold 0xDF shows (latched
        with it)"""
        # Own CE per capture = armed | ring[k] of a one-hot ring: 64 identical FFs (same D, same
        # clock) would be merged into one by synthesis; the 64 ring outputs are 64 different enables
        # that are not constants, so the captures stay apart (once armed every CE is 1; before, a
        # capture runs 1 clock in 64 and its result is not read). The pairs are spread by
        # connectivity only, no placement pins.
        # HYPOTHESIS: the ring enables pull the pairs apart; the spread of the 64 measured holds
        # (row 0xDF over the index) would prove it
        ring = Signal(TDC_OCV_N, name="ut_ocv_ring", init=1)
        m.d.ut_core += ring.eq(ring.rotate_left(1))
        ocv_diff = Signal(TDC_OCV_N, name="ut_ocv_diff")
        for k in range(TDC_OCV_N):
            c = Signal(name="ut_ocv_cap_%d" % k, attrs={"keep": 1})
            c_s = Signal(name="ut_ocv_cap_%d_s" % k)
            ce = Signal(name="ut_ocv_ce_%d" % k)
            m.d.comb += ce.eq(armed | ring[k])
            with m.If(ce):
                m.d.ut_core += c.eq(launch)
            m.d.ut_core += c_s.eq(c)
            m.d.comb += ocv_diff[k].eq(c_s ^ ref_s)
        idx = Signal(6, name="ut_ocv_idx")
        idx_hold = Signal(6, name="ut_ocv_idx_hold")
        dwell = Signal(TDC_OCV_DWELL, name="ut_ocv_dwell")
        # registered mux: the first capture of the window after an index step still belongs to the
        # previous pair
        sel = Signal(name="ut_ocv_sel")
        ocv_ones = Signal(16, name="ut_ocv_ones")
        ocv_hold = Signal(16, name="ut_tdc_hold_ocv")                   # (1 of 32768)
        m.d.ut_core += sel.eq(ocv_diff.bit_select(idx, 1))
        # index latched with its hold
        with m.If(take):
            m.d.ut_core += [ocv_hold.eq(ocv_ones), idx_hold.eq(idx)]
        with m.If(win_end):
            m.d.ut_core += [ocv_ones.eq(sel),
                            dwell.eq(dwell + 1)]
            with m.If(dwell == 2 ** TDC_OCV_DWELL - 1):
                m.d.ut_core += idx.eq(idx + 1)
        with m.Else():
            m.d.ut_core += ocv_ones.eq(ocv_ones + sel)
        self.entries[ocv_hold.name] = ocv_hold                          # 0xDF
        return idx_hold

    def phase_step_counts(self, m):
        """rows 0x9A / 0x9B: PLL0 dynamic phase shift, psdone / psstep pulse counts (rising edges
        in `ps`)"""
        # The PLL gives no timing of psdone against psclk (the `ps` clock), hence the synchronizer.
        # psstep is a register of `ps`
        psdone = Signal(name="ut_psdone_ps")
        cross_flag(m, self.psdone, psdone, "ps", name="ut_psdone_sync")
        for name, sig in (("psdone", psdone), ("psstep", self.psstep)):
            prev = Signal(name="ut_%s_q" % name)
            cnt = Signal(16, name="ut_n_%s" % name)
            m.d.ps += prev.eq(sig)
            with m.If(sig & ~prev):
                m.d.ps += cnt.eq(cnt + 1)
            m.d.ps += self.entry("ut_" + name).eq(cnt ^ (cnt >> 1))

    def bram_check(self, m):
        """rows 0x9C, 0x9D, 0x9F, BRAM probe (`ut_10m`): read all INIT words, then write
        WRITE_ADDR, then read it back"""
        m.submodules.ut_mem = mem = block_ram(16, PROBE_DEPTH, [init_word(a) for a in range(PROBE_DEPTH)])
        rp = read_port(mem, "ut_mem_read", domain="ut_10m")
        wp = write_port(mem, "ut_mem_write", domain="ut_10m")
        a = Signal(range(PROBE_DEPTH + 1), name="ut_probe_addr")      # read address of this clock
        # address of the word in rp.data
        a_q = Signal(9, name="ut_probe_addr_q")
        # rp.data is an INIT read to compare
        check = Signal(name="ut_probe_check")
        mism = Signal(16, name="ut_probe_mism")
        done = Signal(name="ut_probe_done")
        # the write uses the read address (WRITE_ADDR in that state): a constant write address would
        # tie block RAM address pins to 0, and an unused block RAM input must stay open
        # (net_terms_check.py fails a tie)
        m.d.comb += [rp.addr.eq(a), rp.en.eq(1), wp.addr.eq(a)]
        m.d.ut_10m += [a_q.eq(a), check.eq(0)]
        with m.If(check & (rp.data != Cat(a_q, ~a_q[:7]))):
            m.d.ut_10m += mism.eq(mism + 1)
        with m.FSM(domain="ut_10m", name="ut_probe"):
            with m.State("INIT"):
                m.d.ut_10m += check.eq(1)
                with m.If(a == PROBE_DEPTH - 1):
                    m.d.ut_10m += a.eq(WRITE_ADDR)
                    m.next = "DRAIN"
                with m.Else():
                    m.d.ut_10m += a.eq(a + 1)
            # last INIT word is compared in this clock
            with m.State("DRAIN"):
                m.next = "WRITE"
            # no read of the address in this clock (block_ram)
            with m.State("WRITE"):
                m.d.comb += [wp.data.eq(WRITE_DATA), wp.en.eq(1), rp.en.eq(0)]
                m.next = "READ"
            with m.State("READ"):
                m.next = "AFTER"
            # rp.data = the read issued in READ
            with m.State("AFTER"):
                m.d.ut_10m += [self.entry("ut_bram_after").eq(rp.data), done.eq(1)]
                m.next = "IDLE"
            with m.State("IDLE"):
                pass
        # read without a clock: these three rows are constant once `done` is set (about 60 us after
        # power-up)
        m.d.comb += [self.entry("ut_bram_status").eq(Cat(done, mism != 0)), self.entry("ut_bram_mismatch").eq(mism)]

    def read_mux(self, m):
        """asynchronous read mux on the address pads, one case per built TEST_ROWS address"""
        rows = {a: n for a, (n, _) in regmap_v3.TEST_ROWS.items() if regmap_v3.has_row(a, self.kind)}
        assert set(self.entries) == set(rows.values()), "unit test entries != TEST_ROWS of the %s image: %s" % (
            self.kind, sorted(set(self.entries) ^ set(rows.values())))
        m.d.comb += self.rd.eq(Cat(*[self.addr == a for a in rows]).any() & ~self.ncs & ~self.noe)
        with m.Switch(self.addr):
            for a, name in sorted(rows.items()):
                with m.Case(a):
                    m.d.comb += self.d_out.eq(self.entries[name])
