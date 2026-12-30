# Host read-out (docs/developer/47-record-contract.md): takes a record for the MCU, places the window in it
# and keeps the FIFO filled. The states and the window position are here; fetch, zip and FIFO are
# prefetch.py. A command (take, release, re-window, arm, run / hold) acts in every state and wins
# over everything else in its clock. The MCU interpolates; the read-out does not. Clock domain:
# core. Verification: fpga/scope/verify/readout/.
from amaranth.hdl import *
from amaranth.lib import data, enum, wiring
from amaranth.lib.wiring import In, Out, connect, flipped

from .iface import (FMT_DUAL, FMT_SINGLE, POS_BITS, STORE_ADDR_BITS, Commands, FifoRead, RecordDesc, StoreRead, TakeKind,
                    TakePort)
from .noreset import holds
from .prefetch import FIFO_DEPTH, FIFO_MARGIN, Prefetch

READY_WORDS = 1000                      # `ready` waits for no more FIFO words than this
# at this level the prefetch stops to ask for words: with a larger READY_WORDS a long window would
# never be ready
assert READY_WORDS <= FIFO_DEPTH - FIFO_MARGIN
# clocks from the grant to the first fetch: the record copied, trigger sample, first sample, start
# of the fetch
PLACE_CLOCKS = 3


# settings of the readout block, handed over by the facade. Each setting is declared here and
# nowhere else: the register table (rows_*.py) names the field and takes its width, sign and place
# from this struct
class ReadoutSettings(data.Struct):
    win_offset: signed(16)              # first window sample - trigger sample, two's complement
    zip_m1: 16
    win_words: 16
    roll: 1


# status of the readout block, read by the facade: the fields of the read rows, then the one-clock
# event pulses. The register table (rows_*.py) names the fields and takes width and sign from this
# struct
class ReadoutStatus(data.Struct):
    take_ready: 1
    take_start: 15
    take_len: 16
    take_ref: 15
    take_triggered: 1
    record_ready: 1


# regmap_scan.py reads the struct from the source text and takes plain numbers only. They have to be
# the widths of the record
status_layout = data.Layout.cast(ReadoutStatus)
assert status_layout["take_start"].width == status_layout["take_ref"].width == POS_BITS
assert status_layout["take_len"].width == POS_BITS + 1


class State(enum.Enum, shape=2):
    IDLE = 0                            # no record and no request
    ASK = 1                             # `want` is low for the one clock between two takes
    WAIT = 2                            # `want` is up, the record has not come yet
    OWNED = 3                           # the ring is the read-out's


class Readout(wiring.Component):
    def __init__(self):
        super().__init__({
            "take": Out(TakePort),
            "rd": Out(StoreRead),
            "fifo": Out(FifoRead),
            "settings": In(ReadoutSettings),
            "cmd": In(Commands),
            "status": Out(ReadoutStatus),
        })

    def elaborate(self, platform):
        m = Module()
        cmd = self.cmd
        state = Signal(State)
        want, kind = Signal(name="want"), Signal(TakeKind, reset_less=True, name="kind")
        # the record of the last grant: its values stay for the MCU to read
        record = Signal(RecordDesc)
        # the window rows of the last take or re-window
        settings = Signal(ReadoutSettings, reset_less=True)
        holds(kind, settings)
        # shifts in ones from the grant or re-window on; the top bit lets the fetch run
        settled = Signal(PLACE_CLOCKS)
        filled, ready = Signal(name="filled"), Signal(name="ready")

        end = cmd.cmd_release | cmd.cmd_arm | cmd.cmd_run_hold
        place_again = cmd.cmd_rewindow & (state == State.OWNED)
        with m.If(end | cmd.cmd_take | place_again):
            m.d.sync += [settled.eq(0), filled.eq(0), ready.eq(0)]
        with m.Else():
            m.d.sync += [settled.eq(Mux(state == State.OWNED, Cat(Const(1, 1), settled[:-1]), 0)), ready.eq(ready | filled)]
        with m.If(cmd.cmd_take | place_again):
            m.d.sync += settings.eq(self.settings)
        with m.If(end):
            m.d.sync += [state.eq(State.IDLE), want.eq(0)]
        with m.Elif(cmd.cmd_take):
            m.d.sync += [state.eq(State.ASK), want.eq(0)]
        with m.Elif(state == State.ASK):
            m.d.sync += [state.eq(State.WAIT), want.eq(1), kind.eq(Mux(self.settings.roll, TakeKind.LIVE, TakeKind.NEXT))]
        with m.Elif((state == State.WAIT) & self.take.done):
            m.d.sync += [state.eq(State.OWNED), record.eq(self.take.record)]
        m.d.comb += [self.take.want.eq(want), self.take.kind.eq(kind)]

        # ---- window ------------------------------------------------------------------------------
        # first sample = trigger sample + win_offset, modulo the ring (WordFetch masks it)
        extent = record.extent
        trigger_sample, first = Signal(STORE_ADDR_BITS, name="trigger_sample"), Signal(STORE_ADDR_BITS, name="first")
        m.d.sync += [
            trigger_sample.eq(Mux(extent.fmt == FMT_DUAL, extent.ref, Cat(extent.lane & (extent.fmt == FMT_SINGLE), extent.ref))),
            first.eq(trigger_sample + settings.win_offset),
        ]
        m.submodules.prefetch = prefetch = Prefetch()
        run = settled[-1]
        m.d.comb += [
            prefetch.run.eq(run), prefetch.n.eq(record.n), prefetch.ring.eq(record.ring), prefetch.fmt.eq(extent.fmt),
            prefetch.first.eq(first), prefetch.zip_m1.eq(settings.zip_m1),
        ]
        connect(m, prefetch.rd, flipped(self.rd))
        connect(m, prefetch.fifo, flipped(self.fifo))

        # ---- ready: the FIFO holds the window, or READY_WORDS words of it ------------------------
        # The FIFO is empty while `run` is 0, so the level of the window before is gone when `run`
        # rises.
        wanted = Signal(range(READY_WORDS + 1))
        m.d.sync += wanted.eq(Mux(settings.win_words > READY_WORDS, READY_WORDS, settings.win_words))
        with m.If(run & ~(end | cmd.cmd_take | place_again)):
            m.d.sync += filled.eq(prefetch.level >= wanted)

        m.d.comb += [
            self.status.take_ready.eq(ready), self.status.record_ready.eq(filled & ~ready),
            self.status.take_start.eq(extent.start), self.status.take_len.eq(extent.length),
            self.status.take_ref.eq(extent.ref), self.status.take_triggered.eq(extent.triggered),
        ]
        return m
