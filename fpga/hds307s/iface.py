# Shared interfaces of the FPGA blocks (spec: docs/31; a "§N" heading below = docs/31 section N).
# Contents: the clock domain names, the stream / port signatures between blocks (sample streams, trigger, record slots,
# sample store, recorder parts, write streams, read window, pad groups) and the packed register rows two blocks both read. No register
# table here: a block's settings and status records are typed structs in the block's own module; regrecords.py packs
# the status into read words and checks every struct against the table. Used by every block module, top.py, facade.py and emit.py.
# Signatures are written from the SOURCE's view (Out = driven by the source); a sink takes `In(sig)` = the flipped
# signature. No logic of its own; verified through the block verifications (fpga/verify/<blk>/).
from amaranth.hdl import *
from amaranth.lib import data, enum, wiring
from amaranth.lib.wiring import In, Out


# domains (docs/31 header): core 125 MHz capture, dac 125 MHz, lcd 6.49 MHz
DOMAINS = ("core", "dac", "lcd")
TIME_BITS = 28                      # core timebase width (top.timebase; the unit test bank's clock row counters are as wide)

# XY plane geometry (xy.py writes, compose.py reads): 200 rows x 100 bit columns, a bit column = 2 screen columns (stock: column = x[7:1])
XY_SIZE = 200                       # plane rows / columns in pixels
XY_ROW_BITS = XY_SIZE // 2          # bits per plane row
XY_PLANE = XY_SIZE * XY_ROW_BITS    # plane bits

# ---- §1 sample streams -------------------------------------------------------------------------------------------
IDX_BITS = 17                       # element index, wraps mod 2^17. Compared by equality or by the difference mod 2^17:
                                    # `a` is at or past `b` if (a - b) mod 2^17 < 2^16; never by a plain < or >
ELEM_BITS = 16                      # element position inside one slot (<= 32K elements)
FMT_DUAL, FMT_SINGLE, FMT_PEAK = 0, 1, 2

RecElement = data.StructLayout({
    "idx": IDX_BITS,                # running element number
    "lane": data.ArrayLayout(8, 4), # DUAL: CH1, CH2 / SINGLE: CH1 n, n+1 / PEAK: CH1 min, max, CH2 min, max
    "fmt": 2,
})
RecStream = wiring.Signature({"valid": Out(1), "elem": Out(RecElement)})

RawBeat = data.StructLayout({
    "idx": IDX_BITS,                # index of the rec element that covers this beat (the one being formed)
    "lane": data.ArrayLayout(8, 2), # DUAL: CH1, CH2 / SINGLE: CH1 n, n+1
    "single": 1,
})
RawStream = wiring.Signature({"beat": Out(RawBeat)})   # valid every clock

# ---- §2 trigger (source = trigger) --------------------------------------------------------------------------------
ARM_MARGIN = 8                      # recorder arms only with >= pre + ARM_MARGIN elements in the ring
TRIG_LATENCY_MAX = 32               # recorder's store write delay line (elements); assert trigger.LATENCY <= this
TriggerPort = wiring.Signature({
    "arm": In(1),                   # level from the recorder
    "event": Out(1),                # 1-clock pulse, at most one per arm rise
    "idx": Out(IDX_BITS),
    "lane": Out(1),                 # SINGLE: which sample of the pair crossed; 0 for a forced event
})
# for the testbenches only, connected nowhere in the design (synthesis removes it)
TriggerDebug = wiring.Signature({
    "forced": Out(1),               # with event: no edge, the auto timeout or the force command
})

# ---- §3 record slots (source = reader) ----------------------------------------------------------------------------
# recorder.py, readout.py, xy.py and reader.py use this section. The section "recorder parts and take port" below holds
# the ports of the design that replaces them (docs/47); then TAKE_*, RecordInfo, SlotPort, SLOTS_MAX, SLOT_BITS and
# record_words go.
# package parameters: SLOTS_MAX = most slots a Recorder may be built with (power of two; 1 = deep mode, docs/34),
# READERS = slot/store reader ports in order (a new reader, e.g. a decoder, = one more name here + its top wiring)
SLOTS_MAX = 2
SLOT_BITS = max(1, (SLOTS_MAX - 1).bit_length())
# TAKE_DONE_ELSE_FILLING: the newest DONE record, else the FILLING one with live info (host read in hold before the first
# record is done: stock simulation shows the stock design reading the live record; HYPOTHESIS H-s7-ro-live)
TAKE_NEWEST_DONE, TAKE_NEWER_THAN, TAKE_FILLING, TAKE_DONE_ELSE_FILLING = 0, 1, 2, 3
READERS = ("xy", "host")            # xy: the XY block (xy.py); host: the read-out (readout.py)
READER_HOST = READERS.index("host")
N_READERS = len(READERS)

RecordInfo = data.StructLayout({
    "record_no": 16,
    "trig_elem": ELEM_BITS,         # slot-relative element positions
    "start_elem": ELEM_BITS,
    "length": ELEM_BITS + 1,        # elements
    "fmt": 2,
    "write_pos": ELEM_BITS,         # FILLING only (roll)
    "deep": 1,                      # one record over the whole store (slot 0, docs/34 §2)
    "short": 16,                    # elements between the last written one and the nominal end (trigger + post) of a
                                    # deep record cut by a stop request with its trigger got, else 0; saturated at 0xFFFF
                                    # (v3 0x5C take_short); appended last: the fields above keep their bits
    "trig_lane": 1,                 # SINGLE: the pair sample of the trigger element that crossed (TriggerPort lane, latched
                                    # with the event; 0 for a forced event or no trigger); the readout's SINGLE window
                                    # start carries it in (readout.py first_raw); appended after short
})
SlotPort = wiring.Signature({
    "take": Out(1),                 # pulse; releases the reader's previous claim in the same step
    "kind": Out(2),                 # TAKE_*
    "release": Out(1),              # pulse
    "mark": Out(1),                 # pulse (host): a later TAKE_NEWER_THAN wants a record DONE after this mark
    "ack": In(1),                  # answer to take, 1+ clocks later
    "none": In(1),                  # with ack: nothing takeable
    "slot": In(SLOT_BITS),          # with ack
    "info": In(RecordInfo),         # one clock after ack (recorder answer stage), written by every answer (a none answer too; readers load it only at info_due)
    "done": In(1),                  # broadcast: a record became DONE
    "done_slot": In(SLOT_BITS),     # with done: the slot / record_no of the record that became DONE. No reader block
    "done_record_no": In(16),       # reads them (a reader learns both from its take answer): recorder observables
                                    # checked by tb_recorder (record numbering, no DONE in a held slot); synthesis
                                    # drops them in the chip
    "single_hold": In(1),           # SINGLE sweep held after its record: no newer record comes until the re-arm (registered;
                                    # readout hold = ~run or single_hold, docs/46 §4 row `run`); also a finished or
                                    # stopped segment sequence
    # segmented memory (docs/34): seg_sel = the segment a hold take (TAKE_DONE_ELSE_FILLING) wants in segment
    # mode (host: v3 0x53; xy: 0); one clock after ack (as info): seg_log2 = the taken record's segment layout n (0 = a slot / deep record),
    # seg_idx = its segment (store byte base seg_idx x (65536 >> n), size 65536 >> n; info positions segment relative);
    # seg_time = core clocks from segment 0's trigger to segment seg_sel's trigger (0 while seg_sel >= seg_count),
    # registered, no take needed (v3 0x54-0x56)
    "seg_sel": Out(4),
    "seg_log2": In(3),
    "seg_idx": In(4),
    "seg_time": In(40),
})
SEG_LOG2_MAX = 4                    # at most 2^4 = 16 segments (recorder LUT RAM table depth)

# ---- §4 sample store (source = recorder / reader) -----------------------------------------------------------------
STORE_ADDR_BITS = 16                # byte address over the 64K store


def segment_ring(seg_log2, seg_idx, bits, mask, base):
    """Segment geometry, the one definition: segment layout n >= 1 (seg_log2) splits a ring of `bits` address bits
    into 2^n rings of bits - n bits each; segment seg_idx = the top n bits. Returns (mask, base) as constant muxes over
    n = 1 .. SEG_LOG2_MAX, `mask` / `base` (the non-segment geometry) for n = 0: mask = (1 << (bits - n)) - 1,
    base = seg_idx[:n] << (bits - n). Users: record_words (store words, reader side), the recorder's byte bits 15:12
    (bits = 4: wm_hi at a start, seg_base of the segment in flight)"""
    for n in range(1, SEG_LOG2_MAX + 1):
        sel = seg_log2 == n
        mask = Mux(sel, (1 << (bits - n)) - 1, mask)
        base = Mux(sel, Cat(Const(0, bits - n), seg_idx[:n]), base)
    return mask, base


def record_words(slot, deep, seg_log2, seg_idx, slots):
    """(mask, base) of a taken record's store words (STORE_ADDR_BITS - 2 bits each): word address = (record word
    pointer & mask) | base; mask + 1 = the record's ring in words (DUAL elements = 2 x (mask + 1), PEAK = mask + 1).
    A slot record = its slot's words (the pointer wraps inside the slot), a deep record (RecordInfo.deep) the whole
    store, segment n >= 1 (seg_log2) the ring of 65536 >> n bytes at segment seg_idx (replaces store_word_addr).
    Comb (a constant mux on the take's answer): the reader registers both at the take's ack (no shifter /
    adder on the read path)"""
    WB = STORE_ADDR_BITS - 2
    full = (1 << WB) - 1
    if slots == 1:
        return Const(full, WB), Const(0, WB)
    ws = WB - (slots - 1).bit_length()                         # word bits inside one slot
    mask = Mux(deep, full, (1 << ws) - 1)
    base = Mux(deep, 0, Cat(Const(0, ws), slot))
    return segment_ring(seg_log2, seg_idx, WB, mask, base)


STORE_READ_LAT = 4                  # clocks from an accepted request to rvalid (docs/34: RAM output + row mux registered)
StoreWrite = wiring.Signature({
    "we": Out(1),
    "addr": Out(STORE_ADDR_BITS),   # byte address of lane 0
    "data": Out(data.ArrayLayout(8, 4)),
    "wide": Out(1),                 # 0: 2 bytes (DUAL/SINGLE), 1: 4 bytes (PEAK)
})
# one port per reader (docs/47 section 2.1). The turn goes round the readers whether they ask or not
StoreRead = wiring.Signature({
    "valid": Out(1),                # level; may fall without having been accepted
    "ready": In(1),                 # this reader's turn: valid & ready = accepted
    "addr": Out(STORE_ADDR_BITS),   # word aligned (addr[1:0] ignored)
    "rvalid": In(1),                # STORE_READ_LAT clocks after the accept; cannot be held back
    "rdata": In(data.ArrayLayout(8, 4)),   # in the clock of rvalid only
})

# ---- recorder parts and take port (docs/47 section 4.2 = connections, section 5.1 = timing) --------------------------
# The recorder is three blocks: the slot manager decides (which ring, who owns it), the record writer writes one record
# into one ring, the segment table keeps what is known about each finished ring. The store is split into 2^n rings,
# n = 0 .. SEG_LOG2_MAX. Commands reach the writer and the manager's state one clock later; only the choice of a START or
# FINISH looks at the inputs run, stop_req and restart themselves (docs/47 section 4.2). Every output is a register or
# logic behind registers of its own block, with one exception: TableAccess.rd_extent, a table read in the clock of its
# address.
RING_BITS = SEG_LOG2_MAX            # ring number 0 .. 15
POS_BITS = STORE_ADDR_BITS - 1      # element position in a ring: the largest ring has 32768 elements
SEG_TIME_BITS = 40                  # segment time in core clocks: 2.4 hours

# where a record lies in its ring; a snapshot while the record is being written
RecordExtent = data.StructLayout({
    "start": POS_BITS,              # position of the oldest element
    "length": POS_BITS + 1,         # elements, 1 .. 32768
    "ref": POS_BITS,                # triggered: position of the trigger element, else the position after the newest one
    "triggered": 1,                 # the event has come and the trigger element is written
    "lane": 1,                      # SINGLE: the sample of the trigger element that crossed; 0 without a trigger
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
# exact lengths in elements; a record of pre + 1 + post elements that does not fit its ring is cut at the old end
RecordLengths = data.StructLayout({
    "pre": POS_BITS,                # wanted before the trigger element
    "post": POS_BITS,               # wanted after it, Trigger.LATENCY .. ring elements - 1. The writer takes a smaller value,
                                    # too: the record then ends up to Trigger.LATENCY - post elements late
})


class TakeKind(enum.Enum, shape=2):
    NEXT = 0                        # a finished record this reader has not had; while none can finish: the newest / ring seg_sel
    NEWEST = 1                      # the newest finished record, also a second time
    LIVE = 2                        # a snapshot of the record in flight


# one per reader (source = reader). The reader raises `want` and keeps it up for as long as it reads: `want` is request
# and ownership in one, and its fall is the release. The recorder never takes a ring back
TakePort = wiring.Signature({
    "want": Out(1),                 # level; low for at least one clock between two takes
    "kind": Out(TakeKind),          # stable while want = 1
    "done": In(1),                  # one clock per take: the take is complete and the ring is the reader's from this
                                    # clock on. Void if want = 0 in the same clock
    "record": In(RecordDesc),       # valid in the clock of done only (one register for all readers): copy it there
})

# source = slot manager. start, drop and finish are one-clock strobes and never meet. drop and stop win over an element and
# over an event of the same clock
WriterControl = wiring.Signature({
    "start": Out(1),                # begin a record; only while progress.busy = 0. RecordLengths are copied in this clock
    "drop": Out(1),                 # the clock after a restart, or after run 1 -> 0 without a stop request: end the record
                                    # in flight, if there is one, without a result and let the front end settle again
    "finish": Out(1),               # the ended record goes into the table: go idle
    "stop": Out(1),                 # stop_req one clock later, level. The writer applies the stop rule of the record's mode
    "ring": Out(RING_BITS),         # ring and mode of the record in flight: they change in the clock after `start` and
    "mode": Out(RecordMode),        # stay until the clock after the next one
})

# source = record writer; all members change together, one clock after the element, event or control signal that causes it
RecordProgress = wiring.Signature({
    "busy": Out(1),                 # a record is in flight: from the clock after `start` to the clock of finish / drop, that
                                    # clock included, or until the writer gives it up by itself (stop rule, change of fmt)
    "live": Out(1),                 # it has an element and has not ended: a LIVE take can be answered (frozen roll, too)
    "ended": Out(1),                # its last element is written; still 1 in the clock of finish / drop
    "extent": Out(RecordExtent),    # valid while live or ended; final while ended
    "event": Out(1),                # one clock: the trigger event of this record was accepted
})

# source = slot manager: the read port of the segment table. The write needs no signal here: it is WriterControl.finish
TableAccess = wiring.Signature({
    "rd_ring": Out(RING_BITS),
    "rd_extent": In(RecordExtent),  # entry rd_ring, in the same clock
})

# for test benches only: nothing in the design reads it, synthesis drops it
TraceIndex = data.StructLayout({
    "last": IDX_BITS,               # idx of the newest element written; in a clock with store_wr.we the one being written
    "trig": IDX_BITS,               # trig.idx of the accepted event
})
RecordTrace = wiring.Signature({
    "finish": Out(1),               # a record has finished: `record` and `index` describe it in this clock
    "record": Out(RecordDesc),
    "index": Out(TraceIndex),
})

SlotManagerPorts = wiring.Signature({
    "run": In(1), "stop_req": In(1),            # levels
    "restart": In(1),               # Commands.record_start: arm, run 0 -> 1 or stop request 1 -> 0. The settings are new
                                    # one clock later at the latest
    "mode": In(RecordMode),         # copied, as single_sweep, when a start is chosen: the clock before writer.start
    "single_sweep": In(1),          # hold after one record
    "seg_sel": In(RING_BITS),       # looked at in every clock
    **{f"take_{n}": In(TakePort) for n in READERS},
    "writer": Out(WriterControl),
    "progress": In(RecordProgress),
    "table": Out(TableAccess),
    "stopped": Out(1),              # hold or stop request, and no record that can still finish (a roll record never does):
                                    # final until the next restart. A register: 1 one clock after done_any and seg_count
                                    # show the record of the stop, or later
    "done_any": Out(1),             # a finished record exists
    "seg_count": Out(range(2 ** SEG_LOG2_MAX + 1)),     # finished rings of the sequence
    "record_done": Out(1),          # the clock after writer.finish: done_any and seg_count show the record
})
RecordWriterPorts = wiring.Signature({
    "rec": In(RecStream), "trig": In(TriggerPort), "lengths": In(RecordLengths),
    "control": In(WriterControl), "progress": Out(RecordProgress),
    "store_wr": Out(StoreWrite), "trace": Out(TraceIndex),
})
SegmentTablePorts = wiring.Signature({
    "access": In(TableAccess), "progress": In(RecordProgress),
    "finish": In(1),                # WriterControl.finish: store progress.extent as entry `ring`; readable one clock later
    "ring": In(RING_BITS),          # WriterControl.ring; the event of ring 0 is the zero of the segment time
    "seg_sel": In(RING_BITS),
    "seg_count": In(range(2 ** SEG_LOG2_MAX + 1)),      # SlotManagerPorts.seg_count
    "seg_time": Out(SEG_TIME_BITS),             # one clock after seg_sel: trigger of ring 0 -> trigger of ring seg_sel;
                                                # 0 if seg_sel >= seg_count
})
# the three blocks connected (record_capture.py). A setting, command or status signal is the port of the part that has it:
# same name, width and rule
RecordCapturePorts = wiring.Signature({
    **{n: SlotManagerPorts.members[n] for n in ("run", "stop_req", "restart", "mode", "single_sweep", "seg_sel")},
    "lengths": RecordWriterPorts.members["lengths"],
    "rec": In(RecStream), "trig": In(TriggerPort), "store_wr": Out(StoreWrite),
    **{f"take_{n}": In(TakePort) for n in READERS},
    **{n: SlotManagerPorts.members[n] for n in ("stopped", "done_any", "seg_count", "record_done")},
    "seg_time": SegmentTablePorts.members["seg_time"],
    "trace": Out(RecordTrace),
})

# ---- §6 settings, commands, write streams (source = facade) -------------------------------------------------------
# Smallest distance of two bus writes at the write event, in core clocks: what a block starts on a write must be finished
# (or able to take the next one) this many clocks later. The firmware's writes take 16 HCLK = 133 ns = 16 clocks, the
# fastest write the console can select 12 HCLK = 100 ns = 12 clocks (docs/41 section 2; asserted by fpga/verify/facade).
WRITE_GAP_MIN = 10


# settings of the "top" block (clocks and pad layer), handed over by the facade. Each setting is declared here and nowhere
# else: the register table (rows_*.py) names the field and takes its width, sign and place from this struct
class TopSettings(data.Struct):
    cap_phase: 9
    sleep: 2


# 1-clock events, one per interface v3 S row, named like the row, in address order: cmd_arm 0x10,
# cmd_run_hold 0x15, cmd_force 0x30 (one forced trigger per write outside auto mode, docs/33), cmd_take 0x58, cmd_release
# 0x59, cmd_rewindow 0x5B (the claimed record again through the current window, readout.py), cmd_span_swap 0x6A,
# shot_strobe 0x60, cmd_gen_restart 0x8D (point 0 of the table next), cmd_gen_apply 0xA8 (load the generator settings), cmd_gen_burst 0xA9 (start one burst, docs/42), cmd_cap_phase 0xB1 (start the PLL0 phase steps to cap_phase, clocks.py, docs/43), cmd_stats_snap 0xF0
# (stats latches its rows, docs/37); last field record_start (no S row of its own): one clock per record-start bus write =
# the facade's apply event registered (any 0x10 write, run 0 -> 1, stop release 1 -> 0); the recorder restarts on it.
# The register table (regmap_v3.check) refuses the emit when these fields are not its commands, in the same order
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
    cmd_cap_phase: 1
    cmd_stats_snap: 1
    record_start: 1


# write stream: the write-stream rows (data words, pointers, gen_jump) at their own v3 address. `data` is the word of the
# last bus write to any row and stands still until the next write (>= WRITE_GAP_MIN clocks): in the clock of a command it
# is the command's word (gen.py: the restart bit of cmd_gen_apply)
WStream = wiring.Signature({"valid": Out(1), "addr": Out(8), "data": Out(16)})


def stream_word(ws, addr):
    """1 in the clock `ws` (a WStream) carries a word of the write-stream row at v3 address `addr`"""
    return ws.valid & (ws.addr == addr)


def struct_cat(layout, **fields):
    """the bits of a `layout` (StructLayout) value from one expression per field, by name: one Cat in the layout's bit
    order, each field exactly its width (no signal: View field assignments would emit one slice assign per field
    instead of one concatenation). User: recorder.py segment table entry"""
    assert fields.keys() == {n for n, _ in layout}, f"fields {sorted(fields)} != layout {[n for n, _ in layout]}"
    members = sorted(layout, key=lambda nf: nf[1].offset)
    assert all(len(Value.cast(fields[n])) == f.width for n, f in members), "a field value is not its field's width"
    return Cat(*(fields[n] for n, _ in members))


# packed W rows two blocks read (the other packed rows are in their block's module): the row is a settings field of the
# record, flat; a block views it as data.View(PeakRow, st.peak). Sub-fields from bit 0 up; the register table takes their
# names and places from these structs (Row.packed)
# peak row 0x23: the recorder reads the peak flag, the frontend all three
class PeakRow(data.Struct):
    peak: 1
    hires_log2: 4
    acq_lp: 3


# fe_ch1 / fe_ch2 (0xA1, 0xA2): the front-end setting of one channel, read by fectl (board pins) and frontend (ground select)
class FeRow(data.Struct):
    coupling: 2
    atten: 1
    bw_limit: 1
    gain: 3


# ---- §7 read window (source = block) ------------------------------------------------------------------------------
FifoRead = wiring.Signature({"data": Out(16), "valid": Out(1), "pop": In(1)})

# ---- block-pair and pad interfaces --------------------------------------------------------------------------------
EMPTY_SPAN = 0x807F                 # span {top, bottom} = -128 < 127: nothing drawn (compose span RAM power-up content)
XyPlane = wiring.Signature({        # XY block (xy.py, core) -> compose's XY plane RAM (core write, lcd read), single buffer
    "frame": In(1),                 # toggle from compose: LCD frame start
    "xy": Out(1),                   # xy_on taken at the frame: compose shows the XY plane instead of the live spans (docs/38 xy)
    "xy_we": Out(1),                # XY plane bit write (200 rows x 100, addr = row x 100 + column / 2)
    "xy_addr": Out(16),
    "xy_bit": Out(1),
})
# generator (docs/42): out28/29, out30. gen_off = 1 disconnects the output; it powers up 1 because the core clock, and with
# it the first settings, comes only after the PLL lock
GenPins = wiring.Signature({"band_pwm": Out(2), "gen_off": Out(1, init=1)})
AdcIn = wiring.Signature({"a": Out(8), "b": Out(8)})                  # pins -> front end
Exmc = wiring.Signature({                                             # pins -> facade
    "ncs": Out(1), "nwe": Out(1), "noe": Out(1), "addr": Out(8), "d_in": Out(16),
    "d_out": In(16), "d_oe": In(1),
})
Lcd = wiring.Signature({"rgb": Out(16), "hsync": Out(1), "vsync": Out(1), "de": Out(1)})
Board = wiring.Signature({          # front-end control (docs/40): bit 0 = CH1, bit 1 = CH2 (HYPOTHESIS bit order, docs/09)
    "coupling": Out(2), "atten": Out(2), "bw_limit": Out(2), "gain": Out(6),   # gain: CH1 bits 2:0, CH2 bits 5:3
    "aux_sw": Out(2), "ofs_pwm": Out(2), "backlight": Out(1), "buzzer": Out(1),
    # analog input switch (bit 0 = out38 CH1 -> both ADCs, bit 1 = out39) + adc_clk0 DDR inverted vs adc_clk1
    "adc_mux": Out(2), "adc_clk0_inv": Out(1),
    "toggle_1k": Out(1),    # out35, stock 1 kHz square (role open, HYPOTHESIS H-s7-fc-tog)
})
