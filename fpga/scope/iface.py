# Shared interfaces of the FPGA blocks (spec: docs/developer/31-interfaces.md).
# Contents: the clock domain names, the stream / port signatures between blocks (sample streams,
# trigger, record slots, sample store, recorder parts, write streams, read window, pad groups) and
# the packed register rows PeakRow and FeRow. No register table here: a block's settings and status
# records are typed structs in the block's own module; regrecords.py packs the status into read
# words and checks every struct against the table. Signatures are written from the SOURCE's view
# (Out = driven by the source); a sink takes `In(sig)` = the flipped signature. The only logic is
# in the helpers ring_geometry and stream_word; verified through fpga/*/verify/<blk>/.
from amaranth.hdl import *
from amaranth.lib import data, enum, wiring
from amaranth.lib.wiring import In, Out

from boards import BOARD
from common.cdc import PULSE_CLOCKS


# domains (docs/31 header): core 125 MHz capture and generator, lcd 6.49 MHz
DOMAINS = ("core", "lcd")
# core timebase width (top.timebase; the unit test bank's clock row counters are as wide)
TIME_BITS = 28

# XY plane geometry (xy.py writes, compose.py reads): 200 rows x 100 bit columns, a bit column = 2
# screen columns
XY_SIZE = 200                       # plane rows / columns in pixels
XY_ROW_BITS = XY_SIZE // 2          # bits per plane row
XY_PLANE = XY_SIZE * XY_ROW_BITS    # plane bits

# ---- sample streams ---------------------------------------------------------------------------
# element index, wraps mod 2^17. Compared by equality or by the difference mod 2^17: `a` is at or
# past `b` if (a - b) mod 2^17 < 2^16; never by a plain < or >
IDX_BITS = 17
FMT_DUAL, FMT_SINGLE, FMT_PEAK = 0, 1, 2

RecElement = data.StructLayout({
    "idx": IDX_BITS,                # running element number
    # DUAL: CH1, CH2 / SINGLE: CH1 n, n+1 / PEAK: CH1 min, max, CH2 min, max
    "lane": data.ArrayLayout(8, 4),
    "fmt": 2,
})
RecStream = wiring.Signature({"valid": Out(1), "elem": Out(RecElement)})

RawBeat = data.StructLayout({
    # index of the rec element that covers this beat (the one being formed)
    "idx": IDX_BITS,
    "lane": data.ArrayLayout(8, 2), # DUAL: CH1, CH2 / SINGLE: CH1 n, n+1
    "single": 1,
    "packed": 1,                    # SINGLE with an element = two intervals of group a
    "second": 1,                    # packed: beat in the second interval of its element
})
RawStream = wiring.Signature({"beat": Out(RawBeat)})   # valid every clock

# ---- trigger (source = trigger) ---------------------------------------------------------------
TriggerPort = wiring.Signature({
    "arm": In(1),                   # level from the recorder
    "event": Out(1),                # 1-clock pulse, at most one per arm rise
    "idx": Out(IDX_BITS),
    "lane": Out(1),                 # SINGLE: which sample of the pair; 0 for a forced event
})
# for the testbenches only, connected nowhere in the design (synthesis removes it)
TriggerDebug = wiring.Signature({
    "forced": Out(1),               # with event: no edge, the auto timeout or the force command
})

# ---- readers of the store and the take port ---------------------------------------------------
# READERS = the reader ports of the slot manager and the store, in the order of their priority.
# These two only: the choice of the reader in slot_manager.py is written for two (assert there), so
# a third one needs a new choice, too, not only a name here
READERS = ("xy", "host")            # xy: the XY block (xy.py); host: the read-out (readout.py)
N_READERS = len(READERS)

SEG_LOG2_MAX = 4                    # at most 2^4 = 16 segments (segment table depth)

# ---- sample store (source = recorder / reader) ------------------------------------------------
STORE_ADDR_BITS = 16                # byte address over the 64K store


def ring_geometry(n, ring, bits):
    """where a ring lies in the store, the one definition: 2^n rings, n = 0 .. SEG_LOG2_MAX, split
    a store of 2^bits units (bytes, words) into equal parts. Returns (mask, base), both `bits`
    wide: unit p of the ring is at (p & mask) | base. Users: record_writer.py in bytes, reader.py
    in words"""
    mask, base = Const((1 << bits) - 1, bits), Const(0, bits)
    for k in range(1, SEG_LOG2_MAX + 1):
        mask = Mux(n == k, Const((1 << (bits - k)) - 1, bits), mask)
        base = Mux(n == k, Cat(Const(0, bits - k), ring[:k]), base)
    return mask, base


# clocks from an accepted request to rvalid (docs/developer/47-record-contract.md, "Store read port": address
# register, RAM, RAM output register, row mux register)
STORE_READ_LAT = 4
StoreWrite = wiring.Signature({
    "we": Out(1),
    # byte address of lane 0, a multiple of the 2 or 4 bytes that `wide` names
    "addr": Out(STORE_ADDR_BITS),
    "data": Out(data.ArrayLayout(8, 4)),
    "wide": Out(1),                 # 0: 2 bytes (DUAL/SINGLE), 1: 4 bytes (PEAK)
})
# one port per reader (docs/developer/47-record-contract.md, "Store read port"). The turn goes round the
# readers whether they ask or not
StoreRead = wiring.Signature({
    "valid": Out(1),                # level; may fall without having been accepted
    "ready": In(1),                 # this reader's turn: valid & ready = accepted
    "addr": Out(STORE_ADDR_BITS),   # word aligned (addr[1:0] ignored)
    "rvalid": In(1),                # STORE_READ_LAT clocks after the accept; cannot be held back
    "rdata": In(data.ArrayLayout(8, 4)),   # in the clock of rvalid only
})

# ---- recorder parts and take port (docs/developer/47-record-contract.md) ----------------------------------
# connections: "Parts and their ports" there, clock by clock: "Timing"
# The recorder is three blocks: the slot manager decides (which ring, who owns it), the record
# writer writes one record into one ring, the segment table keeps what is known about each finished
# ring. The store is split into 2^n rings, n = 0 .. SEG_LOG2_MAX. Commands reach the writer and the
# manager's state one clock later; only the choice of a START or FINISH looks at the inputs run,
# stop_req and restart themselves (docs/developer/47-record-contract.md, "Parts and their ports"). Every
# output is a register or logic behind registers of its own block, with one exception:
# TableAccess.rd_extent, a table read in the clock of its address.
RING_BITS = SEG_LOG2_MAX            # ring number 0 .. 15
# element position in a ring: the largest ring has 32768 elements
POS_BITS = STORE_ADDR_BITS - 1
SEG_TIME_BITS = 40                  # segment time in core clocks: 2.4 hours

# where a record lies in its ring; a snapshot while the record is being written
RecordExtent = data.StructLayout({
    "start": POS_BITS,              # position of the oldest element
    "length": POS_BITS + 1,         # elements, 1 .. 32768
    # triggered: position of the trigger element, else the position after the newest one
    "ref": POS_BITS,
    "triggered": 1,                 # the event has come and the trigger element is written
    # SINGLE: the sample of the trigger element that crossed; 0 without a trigger
    "lane": 1,
    "fmt": 2,                       # FMT_*
})
# all a reader gets to know about its record. Ring base in bytes = ring * (65536 >> n)
RecordDesc = data.StructLayout({"extent": RecordExtent, "n": range(SEG_LOG2_MAX + 1), "ring": RING_BITS})
# store layout and mode of a record
RecordMode = data.StructLayout({
    "n": range(SEG_LOG2_MAX + 1),   # 2^n rings: 0 deep, 1 two slots in turn, 1 .. 4 with `sequence`
    "sequence": 1,                  # fill the rings once, then hold
    "roll": 1,                      # one endless record without a trigger
})
# exact lengths in elements; a record of pre + 1 + post elements that does not fit its ring loses
# its oldest elements
RecordLengths = data.StructLayout({
    "pre": POS_BITS,                # wanted before the trigger element
    # wanted after it, Trigger.LATENCY .. ring elements - 1. The writer takes a smaller value,
    # too: the record then ends up to Trigger.LATENCY - post elements late
    "post": POS_BITS,
})


class TakeKind(enum.Enum, shape=2):
    # a finished record this reader has not had; while none can finish: the newest / ring seg_sel
    NEXT = 0
    NEWEST = 1                      # the newest finished record, also a second time
    LIVE = 2                        # a snapshot of the record in flight


# one per reader (source = reader). The reader raises `want` and keeps it up for as long as it
# reads: `want` is request and ownership in one, and its fall is the release. The recorder never
# takes a ring back
TakePort = wiring.Signature({
    "want": Out(1),                 # level; low for at least one clock between two takes
    "kind": Out(TakeKind),          # stable while want = 1
    # one clock per take: the take is complete and the ring is the reader's from this clock on.
    # Void if want = 0 in the same clock
    "done": In(1),
    # valid in the clock of done only (one register for all readers): copy it there
    "record": In(RecordDesc),
})

# source = slot manager. start, drop and finish are one-clock strobes and never meet. drop and stop
# win over an element and over an event of the same clock
WriterControl = wiring.Signature({
    # begin a record; only while progress.busy = 0. RecordLengths are copied in this clock
    "start": Out(1),
    # the clock after a restart, or after run 1 -> 0 without a stop request: end the record in
    # flight, if there is one, without a result and let the front end settle again
    "drop": Out(1),
    "finish": Out(1),               # the ended record goes into the table: go idle
    # stop_req one clock later, level. The writer applies the stop rule of the record's mode
    "stop": Out(1),
    # ring and mode of the record in flight: they change in the clock after `start` and
    "ring": Out(RING_BITS),
    "mode": Out(RecordMode),        # stay until the clock after the next one
})

# source = record writer; all members change together, one clock after the element, event or control
# signal that causes it
RecordProgress = wiring.Signature({
    # a record is in flight: from the clock after `start` to the clock of finish / drop, that clock
    # included, or until the writer gives it up by itself (stop rule, change of fmt)
    "busy": Out(1),
    # it has an element and has not ended: a LIVE take can be answered (frozen roll, too)
    "live": Out(1),
    # its last element is written; still 1 in the clock of finish / drop
    "ended": Out(1),
    "extent": Out(RecordExtent),    # valid while live or ended; final while ended
    "event": Out(1),                # one clock: the trigger event of this record was accepted
})

# source = slot manager: the read port of the segment table. The write needs no signal here: it is
# WriterControl.finish
TableAccess = wiring.Signature({
    "rd_ring": Out(RING_BITS),
    "rd_extent": In(RecordExtent),  # entry rd_ring, in the same clock
})

# for test benches only: nothing in the design reads it, synthesis drops it
TraceIndex = data.StructLayout({
    # idx of the newest element written; in a clock with store_wr.we the one being written
    "last": IDX_BITS,
    "trig": IDX_BITS,               # trig.idx of the accepted event
})
RecordTrace = wiring.Signature({
    # a record has finished: `record` and `index` describe it in this clock
    "finish": Out(1),
    "record": Out(RecordDesc),
    "index": Out(TraceIndex),
})

SlotManagerPorts = wiring.Signature({
    "run": In(1), "stop_req": In(1),            # levels
    # Commands.record_start: arm, run 0 -> 1 or stop request 1 -> 0. The settings are new one clock
    # later at the latest
    "restart": In(1),
    # copied, as single_sweep, when a start is chosen: the clock before writer.start
    "mode": In(RecordMode),
    "single_sweep": In(1),          # hold after one record
    "seg_sel": In(RING_BITS),       # looked at in every clock
    **{f"take_{n}": In(TakePort) for n in READERS},
    "writer": Out(WriterControl),
    "progress": In(RecordProgress),
    "table": Out(TableAccess),
    # hold or stop request, and no record that can still finish (a roll record never does): final
    # until the next restart. A register: 1 one clock after done_any and seg_count show the record
    # of the stop, or later
    "stopped": Out(1),
    "done_any": Out(1),             # a finished record exists
    "seg_count": Out(range(2 ** SEG_LOG2_MAX + 1)),     # finished rings of the sequence
    # the clock after writer.finish: done_any and seg_count show the record
    "record_done": Out(1),
})
RecordWriterPorts = wiring.Signature({
    "rec": In(RecStream), "trig": In(TriggerPort), "lengths": In(RecordLengths),
    "control": In(WriterControl), "progress": Out(RecordProgress),
    "store_wr": Out(StoreWrite), "trace": Out(TraceIndex),
})
SegmentTablePorts = wiring.Signature({
    "access": In(TableAccess), "progress": In(RecordProgress),
    # WriterControl.finish: store progress.extent as entry `ring`; readable one clock later
    "finish": In(1),
    # WriterControl.ring; the event of ring 0 is the zero of the segment time
    "ring": In(RING_BITS),
    "seg_sel": In(RING_BITS),
    "seg_count": In(range(2 ** SEG_LOG2_MAX + 1)),      # SlotManagerPorts.seg_count
    # one clock after seg_sel: trigger of ring 0 -> trigger of ring seg_sel; 0 if seg_sel >=
    # seg_count
    "seg_time": Out(SEG_TIME_BITS),
})
# the three blocks connected (record_capture.py). A setting, command or status signal is the port of
# the part that has it: same name, width and rule
RecordCapturePorts = wiring.Signature({
    **{n: SlotManagerPorts.members[n] for n in ("run", "stop_req", "restart", "mode", "single_sweep", "seg_sel")},
    "lengths": RecordWriterPorts.members["lengths"],
    "rec": In(RecStream), "trig": In(TriggerPort), "store_wr": Out(StoreWrite),
    **{f"take_{n}": In(TakePort) for n in READERS},
    **{n: SlotManagerPorts.members[n] for n in ("stopped", "done_any", "seg_count", "record_done")},
    "seg_time": SegmentTablePorts.members["seg_time"],
    "trace": Out(RecordTrace),
})

# ---- settings, commands, write streams (source = facade) --------------------------------------
# Smallest distance of two bus writes at the write event, in core clocks: what a block starts on a
# write must be finished (or able to take the next one) this many clocks later. The firmware's
# writes take 16 HCLK = 133 ns = 16 clocks, the fastest of the facade bench (data setup 6 HCLK)
# 12 HCLK = 100 ns = 12 clocks (docs/developer/41-facade.md, "Bus timing"; asserted by fpga/scope/verify/facade).
WRITE_GAP_MIN = 10
# Clocks from the pad register to the corrected sample of the front end (FrontEnd.sample_path). The
# rows of that path (offset, clamp, gain, GND) apply at their write and are not in the settle count
# of a record start (frontend.SETTLE_CLOCKS): the start is a later bus write, at least
# WRITE_GAP_MIN clocks after the row write, so the row has reached the sample by then
SAMPLE_PATH_CLOCKS = 6
assert WRITE_GAP_MIN >= SAMPLE_PATH_CLOCKS
# two events of cdc.pulse_to that bus writes start
assert WRITE_GAP_MIN > PULSE_CLOCKS


# settings of the "top" block (clocks and pad layer), handed over by the facade. Each setting is
# declared here and nowhere else: the register table (rows_*.py) names the field and takes its
# width, sign and place from this struct. The capture phase and its command exist only on a board
# with a phase stepper (an `if` in a struct: regmap_scan.read_structs)
class TopSettings(data.Struct):
    if BOARD.clock_params.PHASE_STEP_PLL:
        cap_phase: 9
    sleep: 2


# one-clock events: one per command row of the register table, named like the row and in the order
# of the table. What a command does stands in its row (rows_*.py). The last field has no row of its
# own: `record_start` is one clock for each bus write that starts the record again, which is every
# write of `cmd_arm`, `run` 0 -> 1 and `stop_req` 1 -> 0; the recorder restarts on it. The register
# table (regmap_v3.check) refuses the emit when these fields are not its commands, in the same order
class Commands(data.Struct):
    cmd_arm: 1
    cmd_run_hold: 1
    cmd_force: 1
    cmd_take: 1
    cmd_release: 1
    cmd_rewindow: 1
    cmd_span_swap: 1
    cmd_gen_restart: 1
    cmd_gen_apply: 1
    cmd_gen_burst: 1
    shot_strobe: 1
    if BOARD.clock_params.PHASE_STEP_PLL:
        cmd_cap_phase: 1
    cmd_stats_snap: 1
    record_start: 1


# write stream: the write-stream rows (data words, pointers, gen_jump) at their own v3 address.
# `data` is the word of the last bus write to any row and stands still until the next write (>=
# WRITE_GAP_MIN clocks): in the clock of a command it is the command's word (gen.py: the restart bit
# of cmd_gen_apply)
WStream = wiring.Signature({"valid": Out(1), "addr": Out(8), "data": Out(16)})


def stream_word(ws, addr):
    """1 in the clock `ws` (a WStream) carries a word of the write-stream row at v3 address
    `addr`"""
    return ws.valid & (ws.addr == addr)


# packed W rows declared here (the other packed rows are in their block's module): the row is a
# settings field of the record, flat; a block views it as data.View(PeakRow, st.peak). Sub-fields
# from bit 0 up; the register table takes their names and places from these structs (Row.packed).
# Row `peak`: read by the front end alone. The recorder needs no peak flag, it takes the format of
# a record from the stream
class PeakRow(data.Struct):
    peak: 1
    hires_log2: 4
    acq_lp: 3


# rows `fe_ch1` and `fe_ch2`: the front-end setting of one channel, read by fectl (board pins) and
# frontend (ground select)
class FeRow(data.Struct):
    coupling: 2
    atten: 1
    bw_limit: 1
    gain: 3


# ---- read window (source = block) -------------------------------------------------------------
FifoRead = wiring.Signature({"data": Out(16), "valid": Out(1), "pop": In(1)})

# ---- block-pair and pad interfaces ---------------------------------------------------------------
# span {top, bottom} = -128 < 127: nothing drawn (compose span RAM power-up content)
EMPTY_SPAN = 0x807F
# XY block (xy.py, core) -> compose's two XY planes (core write, lcd read)
XyPlane = wiring.Signature({
    "frame": In(1),                 # toggle from compose: LCD frame start
    "xy": Out(1),                   # compose shows plane `front`: xy_on taken at the frame, once a
                                    # picture is complete
    "front": Out(1),                # the plane that is shown, changes at a frame toggle
                                    # only; every write goes to the other one
    # XY plane bit write (200 rows x 100, addr = row x 100 + column / 2)
    "xy_we": Out(1),
    "xy_addr": Out(16),
    "xy_bit": Out(1),
})
# generator (docs/42): out28/29, out30. gen_off = 1 disconnects the output; it powers up 1 because
# the core clock, and with it the first settings, comes only after the PLL lock
GenPins = wiring.Signature({"band_pwm": Out(2), "gen_off": Out(1, init=1)})
AdcIn = wiring.Signature({"a": Out(8), "b": Out(8)})                  # pins -> front end
Exmc = wiring.Signature({                                             # pins -> facade
    "ncs": Out(1), "nwe": Out(1), "noe": Out(1), "addr": Out(8), "d_in": Out(16),
    "d_out": In(16), "d_oe": In(1),
})
Lcd = wiring.Signature({"rgb": Out(16), "hsync": Out(1), "vsync": Out(1), "de": Out(1)})
# front-end control (docs/developer/40-fectl.md): bit 0 = CH1, bit 1 = CH2 in every 2-bit field.
# HYPOTHESIS: the balls drive the relays of these channels (docs/reverse-engineering/09-fpga-pinout.md); one signal
# on both inputs with a different V/div and bandwidth limit per channel, each record following
# its own setting, would prove it. Coupling is measured: AC on CH1 centres the CH1 trace
Board = wiring.Signature({
    # gain: CH1 bits 2:0, CH2 bits 5:3
    "coupling": Out(2), "atten": Out(2), "bw_limit": Out(2), "gain": Out(6),
    "aux_sw": Out(2), "ofs_pwm": Out(2), "backlight": Out(1), "buzzer": Out(1),
    # analog input switch (bit 0 = out38 CH1 -> both ADCs, bit 1 = out39) + adc_clk0 DDR inverted
    # vs adc_clk1
    "adc_mux": Out(2), "adc_clk0_inv": Out(1),
    # serial bus of the display controller: bit 0 clock, 1 data, 2 select; all 1 at rest
    "display_bus": Out(3, init=0b111),
    "toggle_1k": Out(1),    # out35, 1 kHz square wave
    # HYPOTHESIS: the board needs nothing but this free 1 kHz square on out35; tracing the ball
    # to its load on the board would prove it
})
