# Clock-domain crossing helpers shared by the blocks (docs/developer/31-interfaces.md, "Settings, commands,
# write streams"): toggle hand-over of a 16-bit word (handover_words), one-clock event to another
# domain (pulse_to), a level to another domain (cross_flag), a register chain in a domain (delayed).
# Every synchroniser of the design is made here.
from amaranth.hdl import *
from amaranth.lib import data
from amaranth.lib.cdc import FFSynchronizer, PulseSynchronizer
from .clock_table import DOMAIN_MHZ

# pulse_to: core clocks from the clock edge that raises the event to the `domain` edge that uses the
# pulse, for a domain at the core rate (ps) or faster, at any phase: 1 (toggle register) + 2 (first
# synchronizer flip-flop: up to one period to the next edge, one more when it just misses it) + 1
# (second flip-flop) + 1 (the using register)
PULSE_LOGIC_CLOCKS = 5
# On the routed design a crossing path may use two `domain` periods (cross_bound.py allows 16 ns at
# the core rate), which adds two core clocks
ROUTED_CLOCKS = 2
PULSE_CLOCKS = PULSE_LOGIC_CLOCKS + ROUTED_CLOCKS      # worst case on the routed design


def cross_flag(m, source, copy, domain, name=None, init=0):
    """A level that changes rarely or is only sampled (a lock, a sleep line, a frame flag) to
    `domain`: two flip-flops (library FFSynchronizer) from `source` to `copy`, which is `init` at
    power-up. `name` is the submodule name."""
    sync = FFSynchronizer(source, copy, o_domain=domain, init=init)
    if name is None:
        m.submodules += sync
    else:
        m.submodules[name] = sync


def pulse_to(m, name, event, domain, i_domain="sync"):
    """1-clock core event -> 1-clock pulse in `domain` (library PulseSynchronizer: toggle, two
    flip-flops, edge).
    Data beside the event crosses without a synchronizer: it is written before or together with
    the event and is not written again until the pulse is used, at most PULSE_CLOCKS later. It
    then had at least two `domain` periods to settle (the two flip-flops). Two events, and an
    event and the next change of its data, are therefore more than PULSE_CLOCKS apart: bus writes
    are (iface.WRITE_GAP_MIN, asserted there).
    i_domain: the core clock under its name at the caller, "sync" in a block, "core" in the parts
    beside the core. In a `domain` slower than the core PULSE_CLOCKS would not hold, so that is an
    error."""
    if i_domain not in ("sync", "core"):
        raise ValueError("pulse_to %s: the event must be a core pulse, not one of `%s`" % (name, i_domain))
    if DOMAIN_MHZ[domain] < DOMAIN_MHZ["core"]:
        raise ValueError("pulse_to %s: `%s` runs slower than the core clock" % (name, domain))
    m.submodules[name + "_sync"] = sync = PulseSynchronizer(i_domain=i_domain, o_domain=domain)
    pulse = Signal(name=name + "_" + domain)
    m.d.comb += [sync.i.eq(event), pulse.eq(sync.o)]
    return pulse


def handover_words(m, word, domain, start):
    """toggle hand-over (docs/developer/31-interfaces.md, "Settings, commands, write streams") of one core
    word of up to 16 bits to `domain`. start: a core pulse; the sender then sends the word once per
    pulse and rests until the next one, so the copy changes only during a pass (compose.py: once per
    frame in vertical blank). A pulse during a pass, its last clock included, gives one more pass
    after it, so the last value always arrives; more pulses during the same pass count as one.
    The sender sends the word without a change detect (an unchanged word is rewritten with its own
    value): at ack == req it loads the word into the hold register, then toggles req; the receiver
    writes the copy and toggles ack (two 2-flop synchronizers per pass, ~0.5 us at the 6.49 MHz lcd
    clock).
    Timing of the held bus (hw_hold: no synchronizer): it changes in the same core clock as req.
    The receiver sees req_far after two flip-flops and uses the bus one `domain` clock later, so
    the bus may arrive up to 2 `domain` periods later than req arrives at its first flip-flop:
    308 ns for lcd (6.49 MHz). common/flow/cross_bound.py checks it on the routed design, without
    the credit for the delay of req; its bound for ps (16 ns) covers the data beside a pulse_to.
    Returns the copy (16 bits; a word shorter than 16 bits is sliced by the caller to its own
    width)"""
    assert len(word) <= 16
    hold_w = Signal(16, name="hw_hold")
    req, req_far, ack, ack_near = Signal(name="hw_req"), Signal(name="hw_req_far"), Signal(name="hw_ack"), Signal(name="hw_ack_near")
    copy = Signal(16, name=f"hw_{domain}_0")
    m.submodules += [FFSynchronizer(req, req_far, o_domain=domain), FFSynchronizer(ack, ack_near, o_domain="sync")]
    send = ack_near == req
    sending = Signal(name="hw_sending")
    again = Signal(name="hw_again")                      # a start came during this pass
    send = send & sending
    with m.If(start):
        m.d.sync += [sending.eq(1), again.eq(sending)]
    with m.If(send):
        m.d.sync += [hold_w.eq(word), req.eq(~req), sending.eq(start | again), again.eq(0)]
    written = Signal(name="hw_written")
    m.d.comb += written.eq(req_far != ack)
    with m.If(written):
        m.d[domain] += [ack.eq(~ack), copy.eq(hold_w)]
    return copy


def delayed(m, value, n, domain, name=None, first=1):
    """`value` registered n times in `domain`. name: the registers are named after their pipeline
    stage, f"{name}_s{first}" .. f"{name}_s{first + n - 1}" (first = the stage of the first
    register), else Signal.like's"""
    for k in range(n):
        if name is None:
            # the tracer names it `d` (the emitted name of the unnamed chains)
            d = Signal.like(value)
        else:
            d = Signal.like(value, name=f"{name}_s{first + k}")
        m.d[domain] += d.eq(value)
        value = d
    return value


def cross_count(m, name, count_next, step_domain, domain):
    """A counter of `step_domain` that only ever steps by one, to `domain`. count_next is the value
    the counter takes at the next clock edge. It crosses in Gray code, where one bit changes per
    step: the two flip-flops of each bit then give the old or the new count, never another one.
    That holds while the bits of a step arrive less than one `step_domain` period apart, which is
    the bound of these paths on the routed design. Neither side needs a reset: the copy follows from
    the first step on. Returns the count in `domain`, COUNT_CLOCKS clocks old"""
    gray, gray_far = Signal(len(count_next), name=name + "_gray"), Signal(len(count_next), name=name + "_gray_far")
    count_far = Signal(len(count_next), name=name + "_far")
    m.d[step_domain] += gray.eq(count_next ^ (count_next >> 1))
    m.submodules[name + "_sync"] = FFSynchronizer(gray, gray_far, o_domain=domain)
    m.d[domain] += count_far.eq(Cat(gray_far[k:].xor() for k in range(len(gray_far))))
    return count_far


# cross_count: two flip-flops and the register of the decoded count
COUNT_CLOCKS = 3
