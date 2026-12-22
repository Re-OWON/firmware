# Clock-domain crossing helpers shared by the blocks (docs/31 section 6): toggle hand-over of a value (handover) or of
# 16-bit words (handover_words), one-clock event to another domain (event_to), a register chain in a domain (delayed).
from amaranth.hdl import *
from amaranth.lib import data
from amaranth.lib.cdc import FFSynchronizer


def handover(m, value, domain):
    """toggle hand-over (docs/31 §6) of the core value to `domain`: returns the copy there. The sender rewrites `hold`
    only when the last request is acknowledged (ack == req) and the value changed. The change detect is two registered
    stages (8-bit chunk compares, then their OR; a full-width compare was the critical path of the 125 MHz capture
    clock); its 2-clock
    lag is shorter than the req -> ack round trip (two 2-flop synchronizers), so a change is never missed"""
    w = len(value)
    hold = Signal(w, name="ho_hold")
    req, req_far, ack, ack_near = Signal(name="ho_req"), Signal(name="req_far"), Signal(name="ho_ack"), Signal(name="ack_near")
    copy = Signal(w, name="ho_" + domain)
    m.submodules += [FFSynchronizer(req, req_far, o_domain=domain), FFSynchronizer(ack, ack_near, o_domain="sync")]
    chunk_differs = Signal((w + 7) // 8, name="ho_chunk_differs")
    changed = Signal(name="ho_changed")
    m.d.sync += [chunk_differs[i // 8].eq(hold[i:i + 8] != value[i:i + 8]) for i in range(0, w, 8)]
    m.d.sync += changed.eq(chunk_differs.any())
    with m.If((ack_near == req) & changed):
        m.d.sync += [hold.eq(value), req.eq(~req)]
    with m.If(req_far != ack):
        m.d[domain] += [copy.eq(hold), ack.eq(~ack)]
    return copy


def handover_words(m, words, domain, change_pulse=False, change_mask=None, taps=None, start=None):
    """word-serial toggle hand-over (docs/31 §6) of 16-bit core words to `domain` (saves flip-flops: one 16-bit
    hold + index instead of a full-width hold and change detect).
    The sender sends every word in turn, without a change detect (an unchanged word is rewritten with its own value):
    at ack == req it loads word[ptr] (ptr is a register: the 16-bit mux select) and its index, then toggles req; the
    receiver writes that copy word and toggles ack. One full refresh = len(words) round trips (two 2-flop synchronizers
    each, ~0.5 us at the 6.49 MHz lcd clock); a change is visible within one refresh, the words of one setting up to one
    refresh apart.
    start: a core pulse; the sender then makes one pass over the words per pulse and rests until the next one, so the
    copy changes only during a pass (compose.py: once per frame in vertical blank). The next pulse comes after the pass.
    change_pulse: also return a `domain` pulse, high the clock after a write that changed its word (the copy holds the
    new word then); the mux and the compare are split over two dac clocks (timing)
    change_mask (change_pulse only): {word index: bit mask} of the bits that count for the change pulse (default all)
    taps (change_pulse only): a dict filled with "first" (core, comb: the sender loads word 0 into the hold this clock;
    a snapshot taken then sends a multi-word value atomically), "wrote" (`domain` register, high the clock after a
    copy write = the clock of the change pulse) and "wrote_index" (`domain` register: the index of that word)
    Returns the copy words as a data.View of ArrayLayout(16, n) (index `[i]` = the copy of words[i], 16 bits; a word
    shorter than 16 bits is sliced by the caller to its own width); with change_pulse: (that view, the change pulse)"""
    n = len(words)
    assert all(len(w) <= 16 for w in words)
    ptr = Signal(range(n), name="hw_ptr")
    hold_w, hold_i = Signal(16, name="hw_hold"), Signal(range(n), name="hw_index")
    req, req_far, ack, ack_near = Signal(name="hw_req"), Signal(name="hw_req_far"), Signal(name="hw_ack"), Signal(name="hw_ack_near")
    copy = [Signal(16, name=f"hw_{domain}_{i}") for i in range(n)]
    m.submodules += [FFSynchronizer(req, req_far, o_domain=domain), FFSynchronizer(ack, ack_near, o_domain="sync")]
    send = ack_near == req
    if start is not None:
        sending = Signal(name="hw_sending")
        send = send & sending
        with m.If(start):
            m.d.sync += sending.eq(1)
    with m.If(send):
        m.d.sync += [hold_w.eq(Array(words)[ptr]), hold_i.eq(ptr), req.eq(~req), ptr.eq(Mux(ptr == n - 1, 0, ptr + 1))]
        if start is not None:
            with m.If(ptr == n - 1):
                m.d.sync += sending.eq(0)
    if taps is not None:
        assert change_pulse
        taps["first"] = Signal(name="hw_first")
        m.d.comb += taps["first"].eq((ack_near == req) & (ptr == 0))
    written = Signal(name="hw_written")
    if not change_pulse:
        m.d.comb += written.eq(req_far != ack)
        with m.If(written):
            m.d[domain] += ack.eq(~ack)
            with m.Switch(hold_i):
                for i in range(n):
                    with m.Case(i):
                        m.d[domain] += copy[i].eq(hold_w)
        return data.View(data.ArrayLayout(16, n), Cat(*copy))
    # change_pulse (the 11:1 x 16-bit copy mux + 16-bit != in one dac clock failed timing in 4 of 7 place-and-route
    # seeds): two dac clocks per word. Clock 1 (`written`): the old copy word -> old_word (mux only). Clock 2 (`writing`):
    # copy write, ack toggle, changed = old_word != hold_w (compare only). hold_w/hold_i stay stable until the ack
    # returns (>= 2 sync clocks after clock 2). Cost: the word lands 1 dac clock later (no visible impact).
    writing = Signal(name="hw_writing")
    old_word = Signal(16, name="hw_old_word")
    changed = Signal(name="hw_changed")
    m.d.comb += written.eq((req_far != ack) & ~writing)
    # change_mask: a bit masked in some word gets a `domain` register (clock 1, from the stable hold_i: 1 = it counts),
    # so clock 2 stays a 16-bit compare with one extra AND input on those bits only
    mask = {i: (change_mask or {}).get(i, 0xFFFF) for i in range(n)}
    counts = []
    for b in range(16):
        if all(mask[i] >> b & 1 for i in range(n)):
            counts.append(C(1, 1))
        else:
            cb = Signal(name=f"hw_counts_{b}")
            with m.If(written):
                m.d[domain] += cb.eq(Array(C(mask[i] >> b & 1, 1) for i in range(n))[hold_i])
            counts.append(cb)
    differs = ((old_word ^ hold_w) & Cat(*counts)).any()
    m.d[domain] += [writing.eq(written), changed.eq(writing & differs)]
    if taps is not None:
        taps["wrote"], taps["wrote_index"] = Signal(name="hw_wrote"), Signal(range(n), name="hw_wrote_index")
        m.d[domain] += [taps["wrote"].eq(writing), taps["wrote_index"].eq(hold_i)]
    with m.If(written):
        m.d[domain] += old_word.eq(Array(copy)[hold_i])
    with m.If(writing):
        m.d[domain] += ack.eq(~ack)
        with m.Switch(hold_i):
            for i in range(n):
                with m.Case(i):
                    m.d[domain] += copy[i].eq(hold_w)
    return data.View(data.ArrayLayout(16, n), Cat(*copy)), changed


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


def event_to(m, name, event, domain):
    """1-clock core event -> 1-clock pulse in `domain` (toggle + 2 FF + edge); events >= 4 clocks apart"""
    tgl, far, far_d, pulse = Signal(name=name + "_tgl"), Signal(name="far"), Signal(name="far_d"), Signal(name=name + "_" + domain)
    with m.If(event):
        m.d.sync += tgl.eq(~tgl)
    m.submodules[name + "_sync"] = FFSynchronizer(tgl, far, o_domain=domain)
    m.d[domain] += far_d.eq(far)
    m.d.comb += pulse.eq(far != far_d)
    return pulse
