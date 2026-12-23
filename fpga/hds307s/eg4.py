# Helpers for the Anlogic EG4X20 (EG4) FPGA: what the open EG4 flow maps well, as small
# Amaranth helpers used by every block (no vendor platform; pads and PLLs are instantiated in pads.py and clocks.py). Each helper
# states the synthesis fact it relies on. Adders and compares need no helper: write a + b and a < b, synthesis puts each
# two-operand sum, difference or compare on an EG4 carry chain.
from amaranth.hdl import *
from amaranth.utils import ceil_log2
from amaranth.lib.memory import Memory, ReadPort, WritePort

# block RAMs of the EG4X20: BRAM9K = 512 x 18 (simple dual port) or 8K x 1 .. 1K x 9 (true dual port), BRAM32K = 4K x 8 /
# 2K x 16; LUT RAM = 16 x 4 cells (asynchronous read)


def down_counter(cnt, load, load_value, reload=None):
    """next value of a down-counter `cnt` (an unsigned Signal, one bit wider than its start value): `load_value` while
    `load`, else cnt - 1 until its top bit is set (= negative: expired), then it holds (reload None) or takes `reload`.
    The expiry is the top bit, so no zero compare sits in front of the mux. Use: m.d.sync += cnt.eq(down_counter(cnt, ...))"""
    return Mux(load, load_value, Mux(cnt[-1], cnt if reload is None else reload, (cnt - 1)[:len(cnt)]))


def pwm(m, cnt, period, duties=(), end=None, domain="sync"):
    """a period counter 0 .. period - 1 on `domain` (wraps when `end`, default cnt == period - 1) and one compare
    cnt < duty per duty register (so the output is high while counter < register). Returns the compare bits, to be
    registered or gated by the caller"""
    if end is None:
        end = cnt == period - 1
    m.d[domain] += cnt.eq(Mux(end, 0, cnt + 1))
    return [cnt < duty for duty in duties]


def carry_split(m, name, a, b, width, lo=10, subtract=False, cin=None):
    """a + b (or a - b) as two registered adder stages, valid 2 clocks after the operands: the low `lo` bits with
    their carry / borrow, then the high bits (HYPOTHESIS: an 18-19 bit register-register carry takes ~10 ns, too slow
    for the 125 MHz capture clock; the Timebase carry of 40 bits and the burst period borrow of 33 bits meet 8 ns in one
    clock, so the split may cost registers and latency for nothing until the measured carry_split path shows the need). Operands are unsigned or `width`-bit two's complement; the result wraps at `width` bits; an
    int operand is a `width`-bit constant (a bare int has no slices). cin (add only): a 1-bit carry-in of the low stage
    (a + b + cin: one adder with a carry-in, as the high stage's)"""
    a, b = (Const(v, width) if isinstance(v, int) else v for v in (a, b))
    assert cin is None or not subtract
    s_lo = Signal(lo + 1, name=f"{name}_lo")
    a_hi, b_hi = Signal(width - lo, name=f"{name}_a_hi"), Signal(width - lo, name=f"{name}_b_hi")
    r = Signal(width, name=name)
    lo_sum = a[0:lo] - b[0:lo] if subtract else (a[0:lo] + b[0:lo] if cin is None else a[0:lo] + b[0:lo] + cin)
    m.d.sync += [s_lo.eq(lo_sum),
                 a_hi.eq(a[lo:]), b_hi.eq(b[lo:])]
    # a_hi - b_hi - borrow as a_hi + ~b_hi + ~borrow (same value mod 2^(width-lo)): one adder with a carry-in; a
    # three-operand difference is synthesized as a $macc without a carry chain
    hi = a_hi + ~b_hi + ~s_lo[lo] if subtract else a_hi + b_hi + s_lo[lo]
    m.d.sync += r.eq(Cat(s_lo[0:lo], hi))
    return r


def block_ram(width, depth, init=()):
    """a Memory that maps to block RAM without extra logic. no_rw_check: the design never reads the address it writes in
    the same clock (yosys otherwise adds a bypass: address compare + data register + mux, ~1 LUT + 2.5 FF per bit).
    init: power-up words (BRAM INIT, encoded as the vendor tool TD does; works on the device), default all 0"""
    return Memory(shape=width, depth=depth, init=list(init), attrs={"ram_style": "block", "no_rw_check": 1}, src_loc_at=1)


def bram32k_x8_outreg(m, name, waddr, wdata, we, raddr, domain="sync"):
    """one EG_PHY_BRAM32K as 4096 x 8 with its read data registered inside the RAM: write port A (wdata at waddr when we,
    at the clock), read port B with the output register (REGMODE_B OUTREG): the word at raddr appears two clocks of
    `domain` after raddr (clock 1 = the RAM's read latch, clock 2 = the output register, power-up 0, no enable, no
    reset). Returns the 8-bit read data. An Instance, not block_ram(): inference maps only the read latch (NOREG), so the
    second register would stay in the fabric at the end of a long BRAM -> logic route.
    Cell settings: an 8-bit port takes the word address on addr[11:1] and the byte select on addr[0]; both chip selects
    are forced on (CSxMUX 1); port A writes on wea, port B never writes (WEBMUX 0); OCEBMUX 1 loads the output register
    every clock. The pins cs, web, bytewe, rst, oce, dib and doa stay open. dia[15:8] are unused by an 8-bit port and
    tied to 1: an open dia pin reads 1 in the cell, so the constant needs no route"""
    rdata = Signal(16, name=name + "_dob")
    m.submodules[name] = Instance(
        "EG_PHY_BRAM32K",
        p_CSAMUX="1", p_CSBMUX="1", p_WEAMUX="SIG", p_WEBMUX="0", p_DATA_WIDTH_A="8", p_DATA_WIDTH_B="8",
        p_OCEAMUX="0", p_OCEBMUX="1", p_REGMODE_B="OUTREG", p_READBACK="OFF", p_RSTAMUX="0", p_RSTBMUX="0",
        p_SRMODE="SYNC", **{f"p_INIT_{k:02X}": Const(0, 256) for k in range(0x80)},
        i_clka=ClockSignal(domain), i_addra=waddr[1:12], i_bytea=waddr[0], i_wea=we, i_dia=Cat(wdata, Const(0xFF, 8)),
        i_clkb=ClockSignal(domain), i_addrb=raddr[1:12], i_byteb=raddr[0], o_dob=rdata)
    assert len(waddr) == len(raddr) == 12 and len(wdata) == 8
    return rdata[:8]


def lut_ram(width, depth, init=()):
    """a Memory in LUT RAM (by cost, yosys would put e.g. 64 x 14 into a BRAM9K); init: power-up words, default all 0"""
    return Memory(shape=width, depth=depth, init=list(init), attrs={"ram_style": "distributed"}, src_loc_at=1)


def write_port(memory, name, domain="sync"):
    """a write port of `memory` whose nets are <name>__addr, <name>__data and <name>__en. Memory.write_port() takes the
    name from the Python variable: two ports in a loop share it, and in a tuple assignment there is none. `path` is an
    undocumented argument of the Amaranth port classes: check it when the Amaranth version changes"""
    return WritePort(WritePort.Signature(addr_width=ceil_log2(memory.depth), shape=memory.shape), memory=memory,
                     domain=domain, path=(name,))


def read_port(memory, name, domain="sync"):
    """a read port of `memory` whose nets are <name>__addr, <name>__data and <name>__en (domain "comb": asynchronous,
    always enabled). A read at an address written in the same clock returns the old word (not transparent)"""
    return ReadPort(ReadPort.Signature(addr_width=ceil_log2(memory.depth), shape=memory.shape), memory=memory,
                    domain=domain, path=(name,))


def mult18(m, name, a, b, signed=False, domain="sync"):
    """EG_PHY_MULT18 with input and output registers inside the DSP block: p = a * b two clocks of `domain` after a / b (36 bit).
    An Instance, not `a * b`: inference leaves the operand and product registers in the fabric (60-72 FF).
    The control pins (cea, rstan, signeda, ..) are left open: a constant *MUX parameter replaces each of them, and an
    unused input of a multiplier must not be tied to 0 (an open input reads 1; net_terms_check.py fails a tie; PLL control inputs are the
    exception, they are driven)"""
    p = Signal(36, name=name + "_p")
    sg = "1" if signed else "0"
    assert len(a) <= 18 and len(b) <= 18 and (not signed or len(a) == len(b) == 18), "signed operands: sign-extend to 18"
    a, b = a.as_unsigned(), b.as_unsigned()            # unsigned operands: zero-extended to the port width
    m.submodules[name] = Instance(
        "EG_PHY_MULT18",
        p_CEAMUX="1", p_CEBMUX="1", p_CEPDMUX="1", p_INPUTREGA="ENABLE", p_INPUTREGB="ENABLE", p_MODE="MULT18X18C",
        p_OUTPUTREG="ENABLE", p_RSTANMUX="1", p_RSTBNMUX="1", p_RSTPDNMUX="1", p_SIGNEDAMUX=sg, p_SIGNEDBMUX=sg,
        p_SRMODE="SYNC",
        i_a=Cat(a, Const(0, 18 - len(a))), i_b=Cat(b, Const(0, 18 - len(b))), i_clk=ClockSignal(domain), o_p=p)
    return p


def kept_inverter(m, name, x):
    """one blackbox LUT4 inverter (INIT 0x5555 = not I0; I1..I3 open): a comb ~x is folded by Amaranth / yosys pairwise
    (keep keeps names only: with plain inverters the emitted ut_tdc_lut1 was the launch net)"""
    s = Signal(name=name, attrs={"keep": 1})
    m.submodules[name + "_lut"] = Instance("LUT4", p_INIT=Const(0x5555, 16), i_I0=x, o_F=s)
    return s


def keep_reg(m, name, d, domain="sync"):
    """a register of len(d) bits (power-up 0, no reset) that stays its own flip-flops: copies of one register, each
    driving a share of the loads, so that no copy has a slow high-fanout net. One kept DFF instance per bit, because
    synthesis merges equal registers into one; a keep attribute on the Signal keeps only the net name. DFF = the
    flip-flop cell clocked on the rising edge (CLKMUX CLK), power-up 0 (REGSET RESET), clock enable and reset open"""
    q = Signal(len(d), name=name)
    for k in range(len(d)):
        m.submodules[name if len(d) == 1 else f"{name}_{k}"] = Instance(
            "DFF", a_keep=1, p_CLKMUX="CLK", p_REGSET="RESET", i_CLK=ClockSignal(domain), i_D=d[k], o_Q=q[k])
    return q
