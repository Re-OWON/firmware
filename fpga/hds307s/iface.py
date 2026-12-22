# Shared interfaces of the FPGA blocks (spec: docs/31; a "§N" heading below = docs/31 section N).
# Contents: the clock domain names, the stream / port signatures between blocks (sample streams, trigger, record slots,
# sample store, write streams, read window, pad groups) and the register helpers that turn the register table into
# block records: settings_layout (what the facade hands a block), status_layout + pack_words (what a block reports and
# how the facade packs it into 16-bit read words). Used by every block module, top.py, facade.py and emit.py.
# Signatures are written from the SOURCE's view (Out = driven by the source); a sink takes `In(sig)` = the flipped
# signature. No logic of its own; verified through the block verifications (fpga/verify/<blk>/).
from amaranth.hdl import *
from amaranth.lib import data, wiring
from amaranth.lib.wiring import In, Out

from . import regmap_v3

# Block settings / status records and the commands come from the one register table (regmap_v3, interface v3, docs/46).

# domains (docs/31 header): core 125 MHz capture, dac 125 MHz, lcd 6.49 MHz
DOMAINS = ("core", "dac", "lcd")
TIME_BITS = 28                      # core timebase width (top.timebase; the unit test bank's clock row counters are as wide)

# XY plane geometry (xy.py writes, compose.py reads): 200 rows x 100 bit columns, a bit column = 2 screen columns (stock: column = x[7:1])
XY_SIZE = 200                       # plane rows / columns in pixels
XY_ROW_BITS = XY_SIZE // 2          # bits per plane row
XY_PLANE = XY_SIZE * XY_ROW_BITS    # plane bits

# ---- §1 sample streams -------------------------------------------------------------------------------------------
IDX_BITS = 17                       # element index, wraps mod 2^17; compared only by equality / sticky flags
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
    "lane": Out(1),                 # SINGLE: which sample of the pair crossed
    "forced": Out(1),               # auto timeout, no edge. No RTL reader (the recorder needs only event / idx / lane;
                                    # lane is 0 for a forced event; Trig/Auto on screen = status 0x0E [3:2]): a block
                                    # observable of the real / forced decision, checked per event by tb_trigger and
                                    # tb_trigger_ref (ref_model.py); synthesis drops it in the chip (IFACE-DEAD-BITS)
})

# ---- §3 record slots (source = reader) ----------------------------------------------------------------------------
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
                                    # (STOP-DEEP D2, v3 0x5C take_short); appended last: the fields above keep their bits
    "trig_lane": 1,                 # SINGLE: the pair sample of the trigger element that crossed (TriggerPort lane, latched
                                    # with the event; 0 for a forced event or no trigger); the readout's SINGLE window
                                    # start carries it in (NEXT-IMAGE D3b, readout.py first_raw); appended after short
})
SlotPort = wiring.Signature({
    "take": Out(1),                 # pulse; releases the reader's previous claim in the same step
    "kind": Out(2),                 # TAKE_*
    "release": Out(1),              # pulse
    "mark": Out(1),                 # pulse (host): a later TAKE_NEWER_THAN wants a record DONE after this mark
    "ack": In(1),                  # answer to take, 1+ clocks later
    "none": In(1),                  # with ack: nothing takeable
    "slot": In(SLOT_BITS),          # with ack
    "info": In(RecordInfo),         # one clock after ack (recorder answer stage, S4-6 D6), written by every answer (a none answer too; readers load it only at info_due)
    "done": In(1),                  # broadcast: a record became DONE
    "done_slot": In(SLOT_BITS),     # with done: the slot / record_no of the record that became DONE. No reader block
    "done_record_no": In(16),       # reads them (a reader learns both from its take answer): recorder observables
                                    # checked by tb_recorder (record numbering, no DONE in a held slot); synthesis
                                    # drops them in the chip (IFACE-DEAD-BITS)
    "single_hold": In(1),           # SINGLE sweep held after its record: no newer record comes until the re-arm (registered;
                                    # readout hold = ~run or single_hold, docs/46 §4 register 0x12); also a finished or
                                    # stopped segment sequence (S4-6)
    # segmented memory (S4-6 D3, docs/34): seg_sel = the segment a hold take (TAKE_DONE_ELSE_FILLING) wants in segment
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
    store, segment n >= 1 (seg_log2) the ring of 65536 >> n bytes at segment seg_idx (replaces store_word_addr,
    S4-6). Comb (a constant mux on the take's answer): the reader registers both at the take's ack (no shifter /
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
StoreRead = wiring.Signature({
    "valid": Out(1),
    "ready": In(1),
    "addr": Out(STORE_ADDR_BITS),   # word aligned (addr[1:0] ignored)
    "rvalid": In(1),
    "rdata": In(data.ArrayLayout(8, 4)),
})

# ---- §6 settings, commands, write streams (source = facade) -------------------------------------------------------
# Smallest distance of two bus writes at the write event, in core clocks: what a block starts on a write must be finished
# (or able to take the next one) this many clocks later. The firmware's writes take 16 HCLK = 133 ns = 16 clocks, the
# fastest write the console can select 12 HCLK = 100 ns = 12 clocks (docs/41 section 2; asserted by fpga/verify/facade).
WRITE_GAP_MIN = 10
# 1-clock events: one per interface v3 S row, named like the row (regmap_v3.COMMANDS, in address order): cmd_arm 0x10,
# cmd_run_hold 0x15, cmd_force 0x30 (one forced trigger per write outside auto mode, docs/33), cmd_take 0x58, cmd_release
# 0x59, cmd_rewindow 0x5B (the claimed record again through the current window, readout.py), cmd_span_swap 0x6A,
# shot_strobe 0xA0, cmd_cap_phase 0xE1 (start the PLL0 phase steps to cap_phase, clocks.py, docs/43), cmd_stats_snap 0xEF
# (stats latches its rows, docs/37); last field record_start (regmap_v3.APPLY_COMMAND, no S row of its own): one clock per
# record-start bus write = the facade's apply event registered (regmap_v3.APPLY_EVENTS: any 0x10 write, run 0 -> 1, stop
# release 1 -> 0); the recorder restarts on it
Commands = data.StructLayout({name: 1 for name in regmap_v3.COMMAND_FIELDS})
# write stream: the rows of regmap_v3.WSTREAM at their own v3 address (data words, pointers, gen_jump)
WStream = wiring.Signature({"valid": Out(1), "addr": Out(8), "data": Out(16)})


def stream_word(ws, row):
    """1 in the clock `ws` (a WStream) carries a word of the write-stream row `row` (regmap_v3 row name)"""
    return ws.valid & (ws.addr == regmap_v3.ADDR[row])


def struct_cat(layout, **fields):
    """the bits of a `layout` (StructLayout) value from one expression per field, by name: one Cat in the layout's bit
    order, each field exactly its width (no signal: View field assignments would emit one slice assign per field
    instead of one concatenation). Users: gen.py settings word 2, recorder.py segment table entry"""
    assert fields.keys() == {n for n, _ in layout}, f"fields {sorted(fields)} != layout {[n for n, _ in layout]}"
    members = sorted(layout, key=lambda nf: nf[1].offset)
    assert all(len(Value.cast(fields[n])) == f.width for n, f in members), "a field value is not its field's width"
    return Cat(*(fields[n] for n, _ in members))


def settings_layout(block):
    """settings record of a block = its native record (regmap_v3.NATIVE): one field per quantity, its width = the sum
    of the widths of the register rows that carry it (native_sources), signed where its row is (native_signed)"""
    rm = regmap_v3
    sg = rm.native_signed(block)
    return data.StructLayout({f: (signed if f in sg else unsigned)(sum(w for _, w in sl))
                              for f, sl in rm.native_sources(block).items()})


def row_fields(row):
    """layout of a packed W row (regmap_v3 row name with `fields=`): one field per sub-field at its lsb, the same table
    the MCU packers are generated from (regmap_v3.FIELDS), so the RTL slices no packed row by bit number"""
    rm = regmap_v3
    a = rm.ADDR[row]
    return data.FlexibleLayout(rm.ROW[a].width, {f: data.Field(unsigned(w), lsb) for f, lsb, w in rm.FIELDS[a]})


def unpack(value, row):
    """`value` (a packed W row's bits: its settings record field or a copy of it) viewed through row_fields(row).
    A view, no signal: settings_layout stays flat (a struct field of a record signal would add one named wire per
    sub-field to the emitted Verilog), the sub-fields are plain slices of `value`"""
    return data.View(row_fields(row), value)


def _status_fields(block):
    """(field, rows, lsb, width, signed) of a block in read order (first row, lsb)"""
    return sorted(((f, rows, lsb, w, sg) for f, (blk, rows, lsb, w, sg) in regmap_v3.STATUS_FIELDS.items()
                   if blk == block), key=lambda t: (min(t[1]), t[2]))


def event_fields(block):
    """1-bit event fields of a block's status record: its regmap_v3.EVENT_SOURCES signals that are no read value
    (one-clock pulses, e.g. recorder record_done); on no read row, pack_words skips them"""
    return tuple(sig for b, sig, edge in regmap_v3.EVENT_SOURCES.values()
                 if b == block and sig not in regmap_v3.STATUS_FIELDS)


def status_layout(block):
    """status record of a block: one plain typed field per value it reports (regmap_v3.STATUS_FIELDS): full width,
    signed where the value is signed, then one 1-bit field per event source (event_fields); register packing is the
    facade's (pack_words)"""
    fields = {f: (signed(w) if sg else unsigned(w)) for f, rows, lsb, w, sg in _status_fields(block)}
    fields.update({f: unsigned(1) for f in event_fields(block)})
    return data.StructLayout(fields)


def read_groups(block):
    """read rows of a block's status fields, grouped by the rows a value spans, in read order: [(rows low word first,
    words)]"""
    groups = []
    for f, rows, lsb, w, sg in _status_fields(block):
        if rows not in [g for g, n in groups]:
            groups.append((rows, len(rows)))
    return groups


def pack_words(block, status):
    """16-bit read words of a block's status record in MCU bit order: {v3 addr: Value}. Each group = its values
    at their lsb, the topmost value sign-/zero-extended to the group width, split into the rows low word first"""
    words = {}
    for rows, n in read_groups(block):
        vals = sorted((lsb, f, sg) for f, r, lsb, w, sg in _status_fields(block) if r == rows)
        parts, pos = [], 0
        for lsb, f, sg in vals:
            if lsb > pos:
                parts.append(C(0, lsb - pos))
            v = getattr(status, f)
            parts.append(v)
            pos = lsb + len(Value.cast(v))
        top = getattr(status, vals[-1][1])
        fill = 16 * n - pos
        if fill:
            parts.append(Value.cast(top)[-1].replicate(fill) if vals[-1][2] else C(0, fill))
        group = Cat(*parts)
        for k, a in enumerate(rows):
            words[a] = group[16 * k:16 * k + 16]
    return words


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
FeSerial = wiring.Signature({"clk": Out(1), "data": Out(1), "latch": Out(1)})
Board = wiring.Signature({          # front-end control (docs/40): bit 0 = CH1, bit 1 = CH2 (HYPOTHESIS bit order, docs/09)
    "coupling": Out(2), "atten": Out(2), "bw_limit": Out(2), "gain": Out(6),   # gain: CH1 bits 2:0, CH2 bits 5:3
    "aux_sw": Out(2), "ofs_pwm": Out(2), "backlight": Out(1), "buzzer": Out(1),
    # analog input switch (bit 0 = out38 CH1 -> both ADCs, bit 1 = out39) + adc_clk0 DDR inverted vs adc_clk1
    "adc_mux": Out(2), "adc_clk0_inv": Out(1),
    "toggle_1k": Out(1),    # out35, stock 1 kHz square (role open, HYPOTHESIS H-s7-fc-tog)
})
