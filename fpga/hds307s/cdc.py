# Clock-domain crossing helpers shared by the blocks (docs/31 section 6): toggle hand-over of 16-bit words
# (handover_words), one-clock event to another domain (pulse_to), a register chain in a domain (delayed).
from amaranth.hdl import *
from amaranth.lib import data
from amaranth.lib.cdc import FFSynchronizer, PulseSynchronizer
from .clock_table import DOMAIN_MHZ
from .iface import WRITE_GAP_MIN

# pulse_to: core clocks from the clock edge that raises the event to the `domain` edge that uses the pulse, for a domain at
# the core rate (dac, ps) or faster, at any phase: 1 (toggle register) + 2 (first synchronizer flip-flop: up to one period
# to the next edge, one more when it just misses it) + 1 (second flip-flop) + 1 (the using register)
PULSE_LOGIC_CLOCKS = 5
# On the routed design a crossing path may use two `domain` periods (cross_bound.py allows 16 ns at the core rate), which
# adds two core clocks
ROUTED_CLOCKS = 2
PULSE_CLOCKS = PULSE_LOGIC_CLOCKS + ROUTED_CLOCKS      # worst case on the routed design


def pulse_to(m, name, event, domain, i_domain="sync"):
    """1-clock core event -> 1-clock pulse in `domain` (library PulseSynchronizer: toggle, two flip-flops, edge).
    Data beside the event crosses without a synchronizer: it is written before or together with the event and is not
    written again until the pulse is used, at most PULSE_CLOCKS later. It then had at least two `domain` periods to settle
    (the two flip-flops). Two events, and an event and the next change of its data, are therefore more than PULSE_CLOCKS
    apart: bus writes are (iface.WRITE_GAP_MIN).
    i_domain: the core clock under its name at the caller, "sync" in a block, "core" in the parts beside the core. In a
    `domain` slower than the core PULSE_CLOCKS would not hold, so that is an error."""
    if i_domain not in ("sync", "core"):
        raise ValueError("pulse_to %s: the event must be a core pulse, not one of `%s`" % (name, i_domain))
    if DOMAIN_MHZ[domain] < DOMAIN_MHZ["core"]:
        raise ValueError("pulse_to %s: `%s` runs slower than the core clock" % (name, domain))
    assert WRITE_GAP_MIN > PULSE_CLOCKS
    m.submodules[name + "_sync"] = sync = PulseSynchronizer(i_domain=i_domain, o_domain=domain)
    pulse = Signal(name=name + "_" + domain)
    m.d.comb += [sync.i.eq(event), pulse.eq(sync.o)]
    return pulse


def handover_words(m, words, domain, start):
    """word-serial toggle hand-over (docs/31 §6) of 16-bit core words to `domain` (saves flip-flops: one 16-bit
    hold + index instead of a full-width hold).
    start: a core pulse; the sender then makes one pass over the words per pulse and rests until the next one, so the
    copy changes only during a pass (compose.py: once per frame in vertical blank). A pulse during a pass, its last clock
    included, gives one more pass after it, so the last values always arrive; more pulses during the same pass count as one.
    The sender sends every word in turn, without a change detect (an unchanged word is rewritten with its own value):
    at ack == req it loads word[ptr] (ptr is a register: the 16-bit mux select) and its index, then toggles req; the
    receiver writes that copy word and toggles ack. One pass = len(words) round trips (two 2-flop synchronizers
    each, ~0.5 us at the 6.49 MHz lcd clock).
    Timing of the held bus (hw_hold, hw_index: no synchronizer): it changes in the same core clock as req. The receiver
    sees req_far after two flip-flops and uses the bus one `domain` clock later, so the bus may arrive up to 2 `domain`
    periods later than req arrives at its first flip-flop: 308 ns for lcd (6.49 MHz). verify/chip/cross_bound.py checks it
    on the routed design, without the credit for the delay of req; its bound for dac and ps (16 ns) covers the data beside a
    pulse_to.
    Returns the copy words as a data.View of ArrayLayout(16, n) (index `[i]` = the copy of words[i], 16 bits; a word
    shorter than 16 bits is sliced by the caller to its own width)"""
    n = len(words)
    assert all(len(w) <= 16 for w in words)
    ptr = Signal(range(n), name="hw_ptr")
    hold_w, hold_i = Signal(16, name="hw_hold"), Signal(range(n), name="hw_index")
    req, req_far, ack, ack_near = Signal(name="hw_req"), Signal(name="hw_req_far"), Signal(name="hw_ack"), Signal(name="hw_ack_near")
    copy = [Signal(16, name=f"hw_{domain}_{i}") for i in range(n)]
    m.submodules += [FFSynchronizer(req, req_far, o_domain=domain), FFSynchronizer(ack, ack_near, o_domain="sync")]
    send = ack_near == req
    sending = Signal(name="hw_sending")
    again = Signal(name="hw_again")                      # a start came during this pass
    send = send & sending
    with m.If(start):
        m.d.sync += [sending.eq(1), again.eq(sending)]
    with m.If(send):
        m.d.sync += [hold_w.eq(Array(words)[ptr]), hold_i.eq(ptr), req.eq(~req), ptr.eq(Mux(ptr == n - 1, 0, ptr + 1))]
        with m.If(ptr == n - 1):
            m.d.sync += [sending.eq(start | again), again.eq(0)]
    written = Signal(name="hw_written")
    m.d.comb += written.eq(req_far != ack)
    with m.If(written):
        m.d[domain] += ack.eq(~ack)
        with m.Switch(hold_i):
            for i in range(n):
                with m.Case(i):
                    m.d[domain] += copy[i].eq(hold_w)
    return data.View(data.ArrayLayout(16, n), Cat(*copy))


def delayed(m, value, n, domain, name=None, first=1):
    """`value` registered n times in `domain`. name: the registers are named after their pipeline stage,
    f"{name}_s{first}" .. f"{name}_s{first + n - 1}" (first = the stage of the first register), else Signal.like's"""
    for k in range(n):
        if name is None:
            d = Signal.like(value)          # the tracer names it `d` (the emitted name of the unnamed chains)
        else:
            d = Signal.like(value, name=f"{name}_s{first + k}")
        m.d[domain] += d.eq(value)
        value = d
    return value
