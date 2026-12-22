# Helpers for the Anlogic EG4X20 (EG4) FPGA: what the open EG4 flow (toolchain/nextpnr_eg4/) maps well, as small
# Amaranth helpers used by every block (no vendor platform; pads and PLLs are instantiated in clk_io.py). Each helper
# states the synthesis fact it relies on; carry() / carry_split() / keep_reg() are the timing tools the block comments
# refer to ("on the carry chain", "registered", "kept copy").
import os

from amaranth.hdl import *
from amaranth.lib.memory import Memory

# block RAMs of the EG4X20: BRAM9K = 512 x 18 (simple dual port) or 8K x 1 .. 1K x 9 (true dual port), BRAM32K = 4K x 8 /
# 2K x 16; LUT RAM = 16 x 4 cells (asynchronous read)


_probe = Module()
_probe._MustUse__silence = True      # a probe, never elaborated
assert hasattr(_probe, "_ctrl_stack"), "amaranth Module has no _ctrl_stack: carry() needs another way to see an open m.If / m.Switch"


def carry(m, name, value, width):
    """`value` as a named Signal of `width` bits (truncated / extended), assigned unconditionally; the flow
    (fpga/verify/chip/pnr.sh, yosys Anlogic mapping) puts every adder on an EG4 carry chain"""
    value = Value.cast(value)
    if m._ctrl_stack:
        # called inside m.If/m.Switch: a comb assign there is conditional (outside the condition the wire would be 0);
        # own submodule = unconditional, the wire always holds the sum
        m.submodules[name + "_carry"] = m = Module()
    s = Signal(width, name=name)
    m.d.comb += s.eq(value)
    return s


COMPARE_VARIANT = os.environ.get("EG4_COMPARE") or "A"     # synthesis variant (toolchain/nextpnr_eg4/eg4_synthopt.sh)
if COMPARE_VARIANT not in ("A", "B", "C", "D"):
    raise ValueError(f"unknown EG4_COMPARE={COMPARE_VARIANT} (A, B, C or D)")


def less_than(m, name, a, b, width):
    """a < b of two operands of at most `width` bits (both unsigned or both signed) as the borrow of a - b on a carry chain: bit
    `width` of the (width + 1)-bit difference. Synthesis fact: a LUT compare takes 6-10 LUT levels into a mux select
    / CE at 125 MHz, the carry borrow one chain (the 125 MHz design rule 'compare >= 8 bit as a subtract borrow').
    EG4_COMPARE=B, C or D: a plain a < b, the mapping is left to the synthesis script (`name` is then unused)"""
    if COMPARE_VARIANT != "A":
        return Value.cast(a) < b
    return carry(m, name, a - b, width + 1)[width]


def down_counter(m, name, cnt, load, load_value, reload=None):
    """next value of a down-counter `cnt` (an unsigned Signal, one bit wider than its start value): `load_value` while
    `load`, else cnt - 1 (carry(), named `name`) until its top bit is set (= negative: expired), then it holds
    (reload None) or takes `reload`. The expiry is the top bit, so no zero compare sits in front of the mux. Use:
    m.d.sync += cnt.eq(down_counter(...)). Synthesis fact: as carry()"""
    return Mux(load, load_value, Mux(cnt[-1], cnt if reload is None else reload, carry(m, name, cnt - 1, len(cnt))))


def pwm(m, cnt, period, next_name=None, duties=(), end=None, domain="sync", width=16):
    """a period counter 0 .. period - 1 on `domain` (wraps when `end`, default cnt == period - 1) and one compare per
    duty entry (name, register): cnt < register as less_than() of `width` bits (so the output is high while counter < register).
    next_name: the +1 as carry() of that name, None = a plain +1. Returns the compare bits, to be
    registered or gated by the caller. Synthesis fact: as carry() / less_than()"""
    if end is None:
        end = cnt == period - 1
    step = cnt + 1 if next_name is None else carry(m, next_name, cnt + 1, len(cnt))
    high = [less_than(m, name, cnt, reg, width) for name, reg in duties]     # before the counter statement: an open
    m.d[domain] += cnt.eq(Mux(end, 0, step))     # m.If of the caller still sits in m._ctrl_stack for carry() (emit-identical)
    return high


def carry_split(m, name, a, b, width, lo=10, subtract=False, cin=None):
    """a + b (or a - b) as two registered carry() stages, valid 2 clocks after the operands: the low `lo` bits with
    their carry / borrow, then the high bits (an 18-19 bit register-register carry takes ~10 ns, too slow for the
    125 MHz capture clock). Operands are unsigned or `width`-bit two's complement; the result wraps at `width` bits; an
    int operand is a `width`-bit constant (a bare int has no slices). cin (add only): a 1-bit carry-in of the low stage
    (a + b + cin: one adder with a carry-in, as the high stage's)"""
    a, b = (Const(v, width) if isinstance(v, int) else v for v in (a, b))
    assert cin is None or not subtract
    s_lo = Signal(lo + 1, name=f"{name}_lo")
    a_hi, b_hi = Signal(width - lo, name=f"{name}_a_hi"), Signal(width - lo, name=f"{name}_b_hi")
    r = Signal(width, name=name)
    lo_sum = a[0:lo] - b[0:lo] if subtract else (a[0:lo] + b[0:lo] if cin is None else a[0:lo] + b[0:lo] + cin)
    m.d.sync += [s_lo.eq(carry(m, f"{name}_lo_next", lo_sum, lo + 1)),
                 a_hi.eq(a[lo:]), b_hi.eq(b[lo:])]
    # a_hi - b_hi - borrow as a_hi + ~b_hi + ~borrow (same value mod 2^(width-lo)): one adder with a carry-in; a
    # three-operand difference is synthesized as a $macc without a carry chain
    hi = a_hi + ~b_hi + ~s_lo[lo] if subtract else a_hi + b_hi + s_lo[lo]
    m.d.sync += r.eq(Cat(s_lo[0:lo], carry(m, f"{name}_hi_next", hi, width - lo)))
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
    second register would stay in the fabric at the end of a long BRAM -> logic route (review ni10-pnr4 F1).
    Settings and pins are the ones toolchain/nextpnr_eg4/brams_eg4_map.v ($__EG4_BRAM32K_) writes for an inferred
    4096 x 8 write + read RAM, plus REGMODE_B OUTREG and OCEBMUX 1 (oceb open: the register loads every clock), as TD's
    own OUTREG mapping (toolchain/ext/simtest/t_bram32k_oreg, tools/sim/tests/t_bram32k_oreg_ce.v): 8-bit port = word
    address addr[11:1] + byte select addr[0]; cs forced on (CSxMUX 1), port A writes on wea, port B never writes
    (WEBMUX 0); cs / web / bytewe / rst / oce / dib / doa open. dia[15:8] (unused by an 8-bit port) are tied 1: the
    open-reads-1 rule leaves a constant-1 BRAM32K dia pin unrouted (eg4_chipfacts.OPEN1 = the fork's open1_pins.txt), i.e. open as in the inferred
    form (a 16-bit connection, as the port, keeps fpga/verify/ivl.sh's width check quiet). Sim model:
    toolchain/sim/eg4_prims.v EG_PHY_BRAM32K (output register: silicon tests si5 / si8 / si10)"""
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


def lut_ram(width, depth):
    """a Memory in LUT RAM (by cost, yosys would put e.g. 64 x 14 into a BRAM9K)"""
    return Memory(shape=width, depth=depth, init=[], attrs={"ram_style": "distributed"}, src_loc_at=1)


def mult18(m, name, a, b, signed=False, domain="sync"):
    """EG_PHY_MULT18 with input and output registers inside the DSP block: p = a * b two clocks of `domain` after a / b (36 bit).
    An Instance, not `a * b`: inference leaves the operand and product registers in the fabric (60-72 FF)"""
    p = Signal(36, name=name + "_p")
    sg = "1" if signed else "0"
    assert len(a) <= 18 and len(b) <= 18 and (not signed or len(a) == len(b) == 18), "signed operands: sign-extend to 18"
    a, b = a.as_unsigned(), b.as_unsigned()            # unsigned operands: zero-extended to the port width
    m.submodules[name] = Instance(
        "EG_PHY_MULT18",
        p_CEAMUX="1", p_CEBMUX="1", p_CEPDMUX="1", p_INPUTREGA="ENABLE", p_INPUTREGB="ENABLE", p_MODE="MULT18X18C",
        p_OUTPUTREG="ENABLE", p_RSTANMUX="1", p_RSTBNMUX="1", p_RSTPDNMUX="1", p_SIGNEDAMUX=sg, p_SIGNEDBMUX=sg,
        p_SRMODE="SYNC",
        i_a=Cat(a, Const(0, 18 - len(a))), i_b=Cat(b, Const(0, 18 - len(b))), i_clk=ClockSignal(domain), o_p=p,
        i_cea=0, i_ceb=0, i_cepd=0, i_rstan=0, i_rstbn=0, i_rstpdn=0, i_signeda=0, i_signedb=0)
    return p


def keep_reg(m, name, d, domain="sync"):
    """a register of len(d) bits (power-up 0, no reset) that yosys keeps as its own cells: copies of one register for fanout
    (each copy drives a share of the loads). A Signal attrs keep keeps the name only: opt_merge folds equal FFs (a test
    design with two keep-wire FFs synthesized to 17 sequential cells, with two kept FF instances to 18). DFF = the open flow's
    generic FF exactly as toolchain/nextpnr_eg4/cells_map.v writes a plain $_DFF_P_ (CLKMUX CLK, REGSET RESET, CE / SR open);
    sim model: toolchain/sim/eg4_prims.v DFF"""
    q = Signal(len(d), name=name)
    for k in range(len(d)):
        m.submodules[name if len(d) == 1 else f"{name}_{k}"] = Instance(
            "DFF", a_keep=1, p_CLKMUX="CLK", p_REGSET="RESET", i_CLK=ClockSignal(domain), i_D=d[k], o_Q=q[k])
    return q
