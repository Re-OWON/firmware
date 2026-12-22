# Unit test bank (spec docs/44): on-device self-tests packed into the image, read over the bus by a host tool.
# Instantiated by chip.py (u_testbank) in the test and unit images. Layout = regmap_v3.TEST_ROWS (the one source; revision regmap_v3.UNIT_REV):
# page 1 0x91..0x9F (caps page1: test-flag and unit images), the TDC rows 0xB0..0xB8 (caps unit_bank) and the pull probe
# rows 0xD0..0xD9 (caps pull_probe) only in on-device test images (HDS_REDUCED=1). The product image has no bank. OWN feature: no MCU firmware
# function reads or writes it
# (regmap_v3.check(): no TEST_ROWS address on a v3 register or a base row). Readable without any running clock, like
# the 0xBE image ID: a read of a row drives its entry through a mux on the address pads (no register on the read path,
# no write decode), so a device with a dead PLL still reads which clocks run. The `core` clock row reads the core's
# shared timebase (Top.timebase, counted in top.py, input core_count) instead of an own counter. Verification: fpga/verify/chip/ (chip testbench, -DUT for the test image).
# Page 1 (caps page1):
#   0x91..0x98  edge counter of each global clock (UT_CLOCKS order), bits 27..12 of a free-running 28-bit counter in
#               that clock, Gray coded and registered in its own clock (an asynchronous read sees at most one bit in
#               flight); the host reads an entry twice ~1 s apart: f = delta * 4096 / dt (16 bits wrap after 2.1 s at 125 MHz)
#   0x99        bit 0 PLL3 extlock, bit 1 PLL0 extlock (raw PLL outputs; secondary evidence, the counters decide; read twice)
#   0x9A/0x9B   PLL0 psdone / psstep pulses since power-up (`ps` clock, Gray coded; H-s7-top-ps: one psdone per psstep)
#   0x9C..0x9F  BRAM probe in `fe` after power-up: 512 x 16 block RAM with an INIT pattern read back at every address,
#               then a write and a read of the same address in the same clock (read-during-write) and a read after it:
#               0x9C = bit 0 done, bit 1 init mismatch seen; 0x9D = init mismatch count; 0x9E = read-during-write data
#               (old word INIT_WORD(RDW_ADDR) or RDW_DATA); 0x9F = the read after the write (RDW_DATA if the write took)
# TDC rows (caps unit_bank):
#   0xB0        layout revision UNIT_REV (the host refuses a decode against another layout; a full image reads 0)
#   0xB1        bits 3..0 TDC window sequence (+1 per window), bit 4 probe armed, bits 10..5 arm A6 index of 0xB8
#   0xB2..0xB7  TDC holds of arms A0 half / A1 lut / A2 carry / A3 fan / A4 bram / A5 dsp (4 LUT4 + MULT18
#               input-register setup on the capture clock): ones of diff_k in the last 2^15 captures
#   0xB8        arm A6 on-chip variation: hold of capture pair 0xB1[10:5]
# Pull probe rows (caps pull_probe):
#   0xD0..0xD4  levels: bit i of word w = ball PROBE_BALLS[16 w + i] (probe.py), 2-FF synchronised in `ps`
#   0xD5..0xD9  sticky 'changed' bits (word layout as 0xD0..0xD4), set from `armed` on
# TDC (time-to-digital converter: measures path delays on silicon by sweeping the capture clock phase; arms A0..A6 =
# the paths under test): launch = toggle FF in `ps` (clk_125_pll0ref, never stepped), captures in `ut_core` =
# clk_cap125_ps (PLL0 C1, stepped by the host over cap_phase 0xE0 / cmd_cap_phase 0xE1); diff_k = cap_k ^ cap_ref
# after a second FF: 1 while the capture phase is in [t_ref, t_k) mod 8 ns -> delay_k = 125 ps x sum over the 64 phases
# of hold_k / 32768. Every DUT keeps the launch polarity (even inversions, BRAM INIT inverted), else hold reads 1 - delay / 8 ns.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, Instance, Module, Signal
from amaranth.lib.memory import Memory

from . import regmap_v3
from .iface import TIME_BITS
from .eg4 import carry, mult18
from .probe import PROBE_BALLS

CNT_BITS = TIME_BITS                    # clock row counters = the core timebase width
REG_UT_FIRST = min(regmap_v3.TEST_ROWS)  # 0x91, first page-1 row (caps page1)
CNT_SHIFT = 12                          # entry = counter bits 27..12
PROBE_DEPTH = 512
RDW_ADDR = 5
RDW_DATA = 0xA5C3
PROBE_WORDS = (len(PROBE_BALLS) + 15) // 16
ARM_SHIFT = 24                          # probe 'changed' bits armed 2^24 ps clocks (134 ms) after power-up (pads settled)
TDC_WIN_BITS = 15                       # 2^15 captures per window (262 us)
TDC_LUT_N = 8                           # A1 kept LUT stages (even: launch polarity); sized by the timing prediction
TDC_CARRY_N = 48                        # A2 carry bits (all ones + launch at bit 0 -> carry out); sized as A1
TDC_FAN_STAGES = 4                      # A3 kept LUT stages ...
TDC_FAN_LOAD = 16                       # ... each net also on the D pin of 16 kept FFs (distinct CE bits: never merged)
TDC_DSP_LUT_N = 4                       # A5 kept LUT stages before the MULT18 (even): launch -> a[0] alone is predicted
                                        # at -0.08 / +0.40 ns vs ref = a TDC wrap at 0; LUT4 = A1 class
TDC_DUTS = ("half", "lut", "carry", "fan", "bram", "dsp")
TDC_OCV_N = 64                          # A6 capture pairs ut_ocv_cap_<k> / _s, D = the launch net direct (H-s7-clk-ocv)
TDC_OCV_DWELL = 11                      # A6 index +1 every 2^11 windows (537 ms; 2^4 = 4 ms would be < one 37 ms SCPI query:
                                        # the host 0xB1, 3x hold, 0xB1 (~185 ms) needs an equal index); one shared counter


def init_word(a):
    """BRAM probe INIT pattern: low 9 bits = address, high 7 bits = inverted address bits 6..0 (no two words equal)"""
    return (a & 0x1FF) | ((~a & 0x7F) << 9)


# rows 0x91..0x98: the domain that counts each global clock, in clock_table.GCLKS order
UT_CLOCKS = ("fe", "ps", "ut_adc125", "ut_lcd_out", "lcd", "ut_pll0_fb", "core", "dac")
LOCAL_DOMAINS = {"ps": "clk_125_pll0ref", "ut_adc125": "clk_adc125", "ut_lcd_out": "clk_lcd_out", "ut_pll0_fb": "pll0_fb"}


class UnitTestBank(Elaboratable):
    def __init__(self, clk, caps):
        self.clk = clk                  # global clocks by net name (clocks.Clocks.clk)
        # in: the core's shared timebase (Top.timebase, free-running `core` clock count since power-up): the `core` row
        self.core_count = Signal(CNT_BITS)
        # caps word of the image (regmap_v3.image_caps, docs/46 §3): its page1 / unit_bank / pull_probe bits select the TEST_ROWS built
        self.caps = {n for n, bit in regmap_v3.CAPS.items() if caps >> bit & 1}
        self.probe = Signal(len(PROBE_BALLS))   # in: probe ball pads (pull_probe image), bit i = PROBE_BALLS[i]
        self.addr = Signal(8)           # EXMC address pads a16..a23
        self.ncs = Signal(init=1)
        self.noe = Signal(init=1)
        self.pll_lock = Signal(2)       # bit 0 PLL3, bit 1 PLL0
        self.psdone = Signal()          # PLL0 (`ps` domain)
        self.psstep = Signal()          # PLL0 (`ps` domain)
        self.rd = Signal()              # out: a read of the bank is on the bus (drive the pads)
        self.d_out = Signal(16)         # out: the entry read

    def elaborate(self, platform):
        m = Module()
        tdc, pull, page1 = "unit_bank" in self.caps, "pull_probe" in self.caps, "page1" in self.caps
        for name, net in LOCAL_DOMAINS.items():
            m.domains += ClockDomain(name, local=True, reset_less=True)
            m.d.comb += ClockSignal(name).eq(self.clk[net])
        if tdc:                         # delay measurement captures: both edges of the capture clock
            for name, edge in (("ut_core", "pos"), ("ut_core_n", "neg")):
                m.domains += ClockDomain(name, clk_edge=edge, local=True, reset_less=True)
                m.d.comb += ClockSignal(name).eq(self.clk["clk_cap125_ps"])
        entries = {}                    # TEST_ROWS name -> 16-bit value read at its address

        def entry(name):
            entries[name] = Signal(16, name=name)
            return entries[name]

        if page1:
            m.d.comb += entry("ut_pll_lock").eq(self.pll_lock)

        # ---- clock edge counters (28-bit adder on carry()), page 1 only: one per clock and its row 0x91..0x98 (Gray
        # value registered, read asynchronously); the `core` row reads the core's timebase (core_count), no own counter
        for k, dom in enumerate(UT_CLOCKS if page1 else ()):
            if dom == "core":
                cnt = self.core_count
            else:
                cnt = Signal(CNT_BITS, name="ut_cnt_%s" % dom)
                m.d[dom] += cnt.eq(carry(m, "ut_cnt_%s_inc" % dom, cnt + 1, CNT_BITS))
            top = cnt[CNT_SHIFT:]
            m.d[dom] += entry(regmap_v3.TEST_ROWS[REG_UT_FIRST + k][0]).eq(top ^ (top >> 1))

        if tdc or pull:
            # ---- pull probe: levels 2-FF synchronised in `ps`; 'changed' = any edge after `armed` (sticky), so
            # activity faster than the host reads is seen too
            armed_cnt = Signal(ARM_SHIFT + 1, name="ut_arm_cnt")             # MSB = armed
            armed = armed_cnt[-1]
            with m.If(~armed):
                m.d.ps += armed_cnt.eq(carry(m, "ut_arm_inc", armed_cnt + 1, ARM_SHIFT + 1))
            pr_s = [Signal(len(PROBE_BALLS), name="ut_probe_s%d" % i) for i in range(3)]   # 2 FF + previous value
            m.d.ps += [pr_s[0].eq(self.probe), pr_s[1].eq(pr_s[0]), pr_s[2].eq(pr_s[1])]
            changed = Signal(len(PROBE_BALLS), name="ut_probe_changed")
            with m.If(armed):
                m.d.ps += changed.eq(changed | (pr_s[1] ^ pr_s[2]))
            if pull:                    # read without a clock: each bit is one ball of its own, no word can be torn
                for w in range(PROBE_WORDS):
                    m.d.comb += [entry("ut_probe_level_%d" % w).eq(pr_s[1][16 * w:16 * w + 16]),
                                 entry("ut_probe_changed_%d" % w).eq(changed[16 * w:16 * w + 16])]

        if tdc:
            m.d.comb += entry("ut_rev").eq(regmap_v3.UNIT_REV)

            # ---- TDC: launch, DUT paths, captures
            launch = Signal(name="ut_tdc_launch", attrs={"keep": 1})
            m.d.ps += launch.eq(~launch)
            dut = {"half": launch}                                          # A0: the launch net into a falling-edge FF

            def inv_lut(name, x):
                # one blackbox LUT4 inverter (INIT 0x5555 = not I0; I1..I3 open): a comb ~x is folded by Amaranth /
                # yosys pairwise (keep keeps names only: with plain inverters the emitted ut_tdc_lut1 was the launch net)
                s = Signal(name=name, attrs={"keep": 1})
                m.submodules[name + "_lut"] = Instance("LUT4", p_INIT=Const(0x5555, 16), i_I0=x, o_F=s)
                return s

            x = launch                                                      # A1: kept inverters, one LUT each
            for i in range(TDC_LUT_N):
                x = inv_lut("ut_tdc_lut%d" % i, x)
            dut["lut"] = x
            # A2: all ones + launch at bit 0 on the carry chain; the ones = `armed` (not a constant the synthesis folds;
            # carry out = launch once armed)
            ones = Cat(*[armed] * TDC_CARRY_N)
            dut["carry"] = carry(m, "ut_tdc_carry", ones + launch, TDC_CARRY_N + 1)[-1]
            fan_ce = Signal(TDC_FAN_LOAD, name="ut_tdc_fan_ce", init=1)     # A3: one CE bit per load FF (rotating)
            m.d.ps += fan_ce.eq(fan_ce.rotate_left(1))
            x = launch
            for i in range(TDC_FAN_STAGES):
                s = inv_lut("ut_tdc_fan%d" % i, x)
                for j in range(TDC_FAN_LOAD):
                    q = Signal(name="ut_tdc_fan%d_load%d" % (i, j), attrs={"keep": 1})
                    with m.If(fan_ce[j]):
                        m.d.ps += q.eq(s)
                x = s
            dut["fan"] = x
            # A4: block RAM clk -> do in `ps`; address bit 0 = launch, INIT bit 0 = not (address bit 0) -> do[0] = launch
            m.submodules.ut_tdc_mem = tmem = Memory(shape=16, depth=PROBE_DEPTH,
                                                    init=[0 if a & 1 else 0xFFFF for a in range(PROBE_DEPTH)],
                                                    attrs={"ram_style": "block"})
            trp = tmem.read_port(domain="ps", transparent_for=())
            t_hi = Signal(8, name="ut_tdc_bram_addr_hi")
            with m.If(launch):
                m.d.ps += t_hi.eq(t_hi + 1)
            m.d.comb += [trp.addr.eq(Cat(launch, t_hi)), trp.en.eq(1)]
            dut["bram"] = trp.data[0]
            # A5: MULT18 setup (input register a, INPUTREGA as every image multiplier) clocked by the capture clock:
            # a[0] = launch behind TDC_DSP_LUT_N kept LUTs (own chain, A1 untouched), b = 1 -> p[0] = a[0] two `ut_core`
            # clocks later (even: polarity kept; no other capture moves)
            x = launch
            for i in range(TDC_DSP_LUT_N):
                x = inv_lut("ut_tdc_dsplut%d" % i, x)
            dut["dsp"] = mult18(m, "ut_tdc_dsp", x, Const(1, 1), domain="ut_core")[0]

            def capture(name, d, dom):
                c = Signal(name="ut_tdc_cap_%s" % name, attrs={"keep": 1})
                c_s = Signal(name="ut_tdc_cap_%s_s" % name)
                m.d[dom] += c.eq(d)
                m.d.ut_core += c_s.eq(c)
                return c_s

            ref_s = capture("ref", launch, "ut_core")
            win = Signal(TDC_WIN_BITS, name="ut_tdc_win")
            win_end = Signal(name="ut_tdc_win_end")                         # = 1 in the first clock of a window
            # The rows 0xB1..0xB8 are binary words read without a clock, so they must not change during a read: the results of
            # a window are taken over only while no read of these rows is on the bus. `reading` follows the bus by 2 clocks
            # (16 ns), far less than one bus read; after the read it falls 2 clocks late. A window that ends during a read
            # is dropped as a whole (holds, sequence and index together), the next one follows 262 us later.
            tdc_rows = [a for a, (_, cap) in regmap_v3.TEST_ROWS.items() if cap == "unit_bank"]
            read_s = Signal(2, name="ut_tdc_read_s")
            m.d.ut_core += read_s.eq(Cat(Cat(self.addr == a for a in tdc_rows).any() & ~self.ncs & ~self.noe, read_s[0]))
            take = Signal(name="ut_tdc_take")                               # this window's results go to the rows
            m.d.comb += take.eq(win_end & ~read_s[1])
            nxt = carry(m, "ut_tdc_win_inc", win + 1, TDC_WIN_BITS + 1)
            m.d.ut_core += [win.eq(nxt[:TDC_WIN_BITS]), win_end.eq(nxt[-1])]
            for name in TDC_DUTS:
                diff = Signal(name="ut_tdc_diff_%s" % name)
                ones_k = Signal(16, name="ut_tdc_ones_%s" % name)
                hold = Signal(16, name="ut_tdc_hold_%s" % name)
                m.d.comb += diff.eq(capture(name, dut[name], "ut_core_n" if name == "half" else "ut_core") ^ ref_s)
                with m.If(win_end):                                         # every capture counted in exactly one window
                    m.d.ut_core += ones_k.eq(diff)
                with m.Else():
                    m.d.ut_core += ones_k.eq(carry(m, "ut_tdc_ones_%s_inc" % name, ones_k + diff, 16))
                with m.If(take):
                    m.d.ut_core += hold.eq(ones_k)
                entries[hold.name] = hold                                   # 0xB2..0xB7 ut_tdc_hold_<name>
            seq = Signal(4, name="ut_tdc_seq")
            with m.If(take):
                m.d.ut_core += seq.eq(seq + 1)
            # A6 on-chip variation (rev 9): the same launch net into TDC_OCV_N capture pairs placed freely; per pair delay_k - core_k
            # (clock arrival) from the same sweep as A0..A5, read one pair at a time behind a 64:1 mux. Own CE per
            # capture = armed | probe synchroniser of ball k * 73 / 64 (1 once armed, not a constant the synthesis folds):
            # 64 identical FFs would be merged into one; spread by connectivity only (no placement pins), HYPOTHESIS
            # that the pad-side CE pulls the pairs apart; the post-route class count gate decides
            ocv_diff = Signal(TDC_OCV_N, name="ut_ocv_diff")
            for k in range(TDC_OCV_N):
                c = Signal(name="ut_ocv_cap_%d" % k, attrs={"keep": 1})
                c_s = Signal(name="ut_ocv_cap_%d_s" % k)
                ce = Signal(name="ut_ocv_ce_%d" % k)
                m.d.comb += ce.eq(armed | pr_s[1][k * len(PROBE_BALLS) // TDC_OCV_N])
                with m.If(ce):
                    m.d.ut_core += c.eq(launch)
                m.d.ut_core += c_s.eq(c)
                m.d.comb += ocv_diff[k].eq(c_s ^ ref_s)
            idx = Signal(6, name="ut_ocv_idx")
            idx_hold = Signal(6, name="ut_ocv_idx_hold")
            dwell = Signal(TDC_OCV_DWELL, name="ut_ocv_dwell")
            sel = Signal(name="ut_ocv_sel")                                 # registered mux: the first capture of the
            ocv_ones = Signal(16, name="ut_ocv_ones")                       # window after an index step is the old pair's
            ocv_hold = Signal(16, name="ut_tdc_hold_ocv")                   # (1 of 32768)
            m.d.ut_core += sel.eq(ocv_diff.bit_select(idx, 1))
            with m.If(take):                                                # index latched with its hold
                m.d.ut_core += [ocv_hold.eq(ocv_ones), idx_hold.eq(idx)]
            with m.If(win_end):
                m.d.ut_core += [ocv_ones.eq(sel),
                                dwell.eq(carry(m, "ut_ocv_dwell_inc", dwell + 1, TDC_OCV_DWELL))]
                with m.If(dwell == 2 ** TDC_OCV_DWELL - 1):
                    m.d.ut_core += idx.eq(idx + 1)
            with m.Else():
                m.d.ut_core += ocv_ones.eq(carry(m, "ut_ocv_ones_inc", ocv_ones + sel, 16))
            entries[ocv_hold.name] = ocv_hold                               # 0xB8
            m.d.comb += entry("ut_tdc_status").eq(Cat(seq, armed, idx_hold))

        if page1:                       # page 1 rows 0x9A..0x9F
            # ---- PLL0 dynamic phase shift: psdone / psstep pulse counts (rising edges in `ps`)
            for name, sig in (("psdone", self.psdone), ("psstep", self.psstep)):                 # 0x9A, 0x9B
                prev = Signal(name="ut_%s_q" % name)
                cnt = Signal(16, name="ut_n_%s" % name)
                m.d.ps += prev.eq(sig)
                with m.If(sig & ~prev):
                    m.d.ps += cnt.eq(carry(m, "ut_n_%s_inc" % name, cnt + 1, 16))
                m.d.ps += entry("ut_" + name).eq(cnt ^ (cnt >> 1))

            # ---- BRAM probe (`fe`): read all INIT words, then read-during-write at RDW_ADDR, then read it back
            m.submodules.ut_mem = mem = Memory(shape=16, depth=PROBE_DEPTH, init=[init_word(a) for a in range(PROBE_DEPTH)],
                                               attrs={"ram_style": "block"})
            rp = mem.read_port(domain="fe", transparent_for=())
            wp = mem.write_port(domain="fe")
            a = Signal(range(PROBE_DEPTH + 1), name="ut_probe_addr")      # read address of this clock
            a_q = Signal(9, name="ut_probe_addr_q")                         # address of the word in rp.data
            check = Signal(name="ut_probe_check")                           # rp.data is an INIT read to compare
            mism = Signal(16, name="ut_probe_mism")
            done = Signal(name="ut_probe_done")
            m.d.comb += rp.addr.eq(a), rp.en.eq(1)
            m.d.fe += [a_q.eq(a), check.eq(0)]
            with m.If(check & (rp.data != Cat(a_q, ~a_q[:7]))):
                m.d.fe += mism.eq(mism + 1)
            with m.FSM(domain="fe", name="ut_probe"):
                with m.State("INIT"):
                    m.d.fe += check.eq(1)
                    with m.If(a == PROBE_DEPTH - 1):
                        m.d.fe += a.eq(RDW_ADDR)
                        m.next = "DRAIN"
                    with m.Else():
                        m.d.fe += a.eq(a + 1)
                with m.State("DRAIN"):                                      # last INIT word is compared in this clock
                    m.next = "RDW"
                with m.State("RDW"):                                        # write + read RDW_ADDR in the same clock
                    m.d.comb += [wp.addr.eq(RDW_ADDR), wp.data.eq(RDW_DATA), wp.en.eq(1)]
                    m.next = "RDW_Q"
                with m.State("RDW_Q"):                                      # rp.data = the read-during-write word
                    m.d.fe += entry("ut_bram_rdw").eq(rp.data)
                    m.next = "AFTER"
                with m.State("AFTER"):                                      # rp.data = the read issued in RDW_Q
                    m.d.fe += [entry("ut_bram_after").eq(rp.data), done.eq(1)]
                    m.next = "IDLE"
                with m.State("IDLE"):
                    pass
            # read without a clock: these four rows are constant once `done` is set (about 60 us after power-up)
            m.d.comb += [entry("ut_bram_status").eq(Cat(done, mism != 0)), entry("ut_bram_mismatch").eq(mism)]

        # ---- EXMC: asynchronous read mux on the address pads, one case per built TEST_ROWS address
        rows = {a: n for a, (n, c) in regmap_v3.TEST_ROWS.items() if c is None or c in self.caps}
        assert set(entries) == set(rows.values()), "unit test entries != TEST_ROWS of caps %s: %s" % (
            sorted(self.caps), sorted(set(entries) ^ set(rows.values())))
        m.d.comb += self.rd.eq(Cat(*[self.addr == a for a in rows]).any() & ~self.ncs & ~self.noe)
        with m.Switch(self.addr):
            for a, name in sorted(rows.items()):
                with m.Case(a):
                    m.d.comb += self.d_out.eq(entries[name])
        return m
