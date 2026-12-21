# LCD compositor (spec docs/39): the MCU overlay (0x01, 4 bit per pixel) through the palette (0xC0..0xCD), and where
# the overlay pixel is the colour key the FPGA layers below it: live trace spans (CH1 above CH2), REF spans (0x70-0x7B),
# graticule (solid grid 0x7C), the XY plane; progress bar (0x7D) on top. LCD scan in the lcd domain; the screenshot
# (0xA0-0xA5) captures 1920 composed pixels from a pixel address as the scan passes them.
# Clock domains: core (writes, settings) and lcd (scan, pins). Ports: xy_plane (iface.XyPlane, xy.py), wstream
# (overlay, REF, span and pointer words), lcd (Lcd) pins, shot (FifoRead, screenshot) to the facade; status record:
# shot_ready (0xA4), span_pending (interface v3 status [6]) and the event pulses span_swap / stream_overrun (events
# [2] / [4]) to the facade.
# Settings = the native compose record (regmap_v3 NATIVE, register window 0x68-0x7F, docs/46 §4). The overlay, span and
# REF data words and their pointers (docs/46 rows 0x01, 0x03, 0x68, 0x69, 0x70, 0x72) arrive as write-stream words at
# their v3 address (regmap_v3.WSTREAM); the span swap (0x6A) and the screenshot strobe (0xA0) are commands
# (regmap_v3.COMMANDS). Verification: fpga/verify/compose/.
from amaranth.hdl import *
from amaranth.lib import wiring, data
from amaranth.lib.cdc import FFSynchronizer
from amaranth.lib.wiring import In, Out

from .iface import *
from .cdc import handover_words, delayed
from .eg4 import carry, block_ram

# write-stream words (regmap_v3.WSTREAM, iface.stream_word): overlay_data / overlay_ptr, span_data / span_ptr, ref_data / ref_ptr
REF_SLOTS, REF_COLS = 4, 300                    # ref_ptr = slot x 300 + column, 0..1199

# LCD scan (HYPOTHESIS H-s7-cp-lcd, ../docs/14 'LCD': 375 pixel clocks per line, 4-clock hsync; vertical from lcd_timing)
# evidence: unit 0824: 65.53 swaps/s vs 65.59 Hz computed from 6.4935 MHz / (375 x 264); hsync details stay HYPOTHESIS
H_TOTAL, H_SYNC_END, H_START = 375, 5, 52       # hsync = hpos 1..4, picture columns = hpos 52..371
V_TOTAL, V_SYNC_END, V_START = 264, 5, 17       # vsync = line 1..4, picture rows = line 17..256, line 0 = front porch (stock: 375 x 264)
WIDTH, HEIGHT = 320, 240
PIXELS = WIDTH * HEIGHT                          # 76800 overlay pixels = 19200 words of 0x01
# graticule (stock simulation, LCD frame): solid frame cols 10 / 311 x rows 19 / 220; 5-pixel ticks
# 2 pixels deep inside the frame on cols 15..305 (rows 20/21, 218/219) and rows 24..214 (cols 11/12, 309/310); grid
# lines x = 35..285 / y = 44..194 every 25 (dots on the 5-pixel ticks); centre axes 3 pixels wide on col 159..161 /
# row 118..120, dots on the ticks; frame + ticks win over axes and dots
GRID_COL0, GRID_ROW0 = 10, 19                    # grid / tick phase origin = the frame's top-left corner
FRAME_COLS, FRAME_ROWS = (10, 311), (19, 220)
TICK_COLS, TICK_ROWS = (15, 305), (24, 214)
LINE_COLS, LINE_ROWS = (35, 285), (44, 194)
CENTRE_COL, CENTRE_ROW = 160, 119                # row 119 = trace y 0, +y up
# trace columns (stock simulation: trace on cols 11..310, inside the frame 10/311): plot column c = screen column 11 + c
PLOT_COL0, PLOT_COLS = 11, 300
PLOT_ROWS = (19, 219)
REF_ROW_BIAS = CENTRE_ROW + 128                  # REF byte b = trace y b - 128: compare b with REF_ROW_BIAS - row
# progress bar (stock RTL disp_pixel.v geometry; colours OWN)
BAR_COLS, BAR_ROWS = (106, 210), (111, 127)
BAR_AREA_COLS, BAR_AREA_ROWS = (108, 208), (112, 125)
BAR_FILL_COL0, BAR_FILL_ROWS = 109, (114, 124)
# fixed colours (RGB565)
WHITE, BLACK = 0xFFFF, 0x0000
FRAME_COLOUR, GRID_COLOUR = 0x4A69, 0x2124       # stock simulation (not palette values)
REF_COLOUR = 0xB9F7                              # stock simulation (hardwired)
BAR_FILL, BAR_AREA, BAR_EDGE = 0x42F0, 0x0001, 0x1904
# XY plane (stock 0x2C, docs/38 xy): 200 rows x 100 bit columns, a bit column = 2 screen columns (stock: column = x[7:1]);
# box = screen cols 61..260, rows 19..218 (stock simulation); dot colour as stock (disp_pix_comp)
XY_COLS, XY_ROWS = (61, 260), (19, 218)
assert XY_ROWS[1] - XY_ROWS[0] + 1 == XY_COLS[1] - XY_COLS[0] + 1 == XY_SIZE   # the box shows the whole plane (iface.XY_PLANE)
XY_COLOUR = 0xA3DF
SHOT_WORDS = 1920                                # pixels per screenshot request (the stock firmware reads 40 x 1920)
# native record: 25 words to the lcd domain, one per field (<= 16 bits each)
LCD_SETTINGS = ["palette_%d" % i for i in range(14)] + ["grid_solid", "ref_show"] \
    + ["ref_%s_%d" % (e, n) for n in range(4) for e in ("first", "last")] + ["progress"]
PROGRESS_FIELDS = data.StructLayout({"show": 1, "percent": 7})      # progress row: bar on, fill percent (0..100)
# per-pixel attributes riding the lcd pipeline: stage 0 -> 2 (PIXEL_ATTRS), stage 2 -> 3 (OUT_ATTRS); one register
# chain each, fields read by name (a view, no signal: the emitted wires stay the plain chain registers)
PIXEL_ATTRS = data.StructLayout({"de": 1, "hsync": 1, "vsync": 1, "in_plot": 1, "trace_y": signed(9),
                                 "ref_row_msb": 1, "ref_on": 4, "grat": 2, "bar": 2, "shot_hit": 1, "xy_box": 1})
OUT_ATTRS = data.StructLayout({n: PIXEL_ATTRS[n].shape for n in ("de", "hsync", "vsync", "grat", "bar", "shot_hit")})


def within(x, bounds):
    return (x >= bounds[0]) & (x <= bounds[1])


class Compose(wiring.Component):
    def __init__(self, shotbuf=True, span3=True):
        """span3: build the third trace span lane (caps span3, span_ptr lane 2: drawn under CH2, over REF, in palette_10;
        without it lane 2 / 3 in span_ptr is an overrun and lane 1 wraps to lane 0, the two-lane port of map_rev 10).
        shotbuf: build the screenshot buffer and its request / capture path (rows 0xA0-0xA5 present, caps shotbuf;
        top.py). Without it the shot port and shot_ready read 0 (the product image, regmap_v3 ROW_CAPS)."""
        self.shotbuf = shotbuf
        self.span3 = span3
        super().__init__({
            "xy_plane": In(XyPlane),
            "wstream": In(WStream),
            "shot": Out(FifoRead),
            "lcd": Out(Lcd),
            "settings": In(settings_layout("compose")),
            "cmd": In(Commands),
            "status": Out(status_layout("compose")),
        })

    def elaborate(self, platform):
        m = Module()
        st = self.settings

        # ---- memories: write port core (sync), read port lcd (docs/31 §8) ---------------------------------------------
        m.submodules.overlay = overlay = block_ram(4, PIXELS)
        # power-up content empty (stock simulation shows no trace before its first record; all-0 spans would be y 0)
        m.submodules.span1 = span1 = block_ram(16, 2 * 512, [EMPTY_SPAN] * (2 * 512))   # {buffer, column}
        m.submodules.span2 = span2 = block_ram(16, 2 * 512, [EMPTY_SPAN] * (2 * 512))
        spans = [span1, span2]
        if self.span3:                                           # lane 2: the same {buffer, column} layout (map_rev 11)
            m.submodules.span3 = span3 = block_ram(16, 2 * 512, [EMPTY_SPAN] * (2 * 512))
            spans.append(span3)
        refs = []
        for n in range(4):
            m.submodules["ref%d" % n] = r = block_ram(16, 512)    # word c = {top, bottom} of column c
            refs.append(r)
        # write lcd, read core; two 1024 x 16 banks (address bit 10): one 2048 x 16 maps to a BRAM32K, the chip has 16
        # and the store takes all of them -> 2 x 2 BRAM9K
        # (caps shotbuf only)
        shotbuf = [block_ram(16, 1024) for k in range(2)] if self.shotbuf else []
        m.submodules.xy_plane = xy_plane = block_ram(1, XY_PLANE)       # single buffer, xy.py clears it
        for k, b in enumerate(shotbuf):
            m.submodules["shotbuf%d" % k] = b

        # ---- overlay writer (core): one 0x01 word = 4 pixels, pixel 4w + k = nibble k (natural order) ------------------
        ovl_w = overlay.write_port(domain="sync")
        ovl_addr = Signal(range(PIXELS))
        ovl_word = Signal(16)
        ovl_nibble = Signal(2)
        ovl_busy = Signal()
        ovl_next = carry(m, "ovl_next", ovl_addr + 1, 17)
        m.d.comb += [ovl_w.en.eq(ovl_busy), ovl_w.addr.eq(ovl_addr), ovl_w.data.eq(ovl_word.word_select(ovl_nibble, 4))]   # nibble k
        with m.If(ovl_busy):
            m.d.sync += [ovl_addr.eq(Mux(ovl_addr == PIXELS - 1, 0, ovl_next)), ovl_nibble.eq(ovl_nibble + 1)]
            with m.If(ovl_nibble == 3):
                m.d.sync += ovl_busy.eq(0)
        with m.If(stream_word(self.wstream, "overlay_data")):
            m.d.sync += [ovl_word.eq(self.wstream.data), ovl_nibble.eq(0), ovl_busy.eq(1)]
        # overlay_ptr (0x03): word address 0..19199 -> pixel 4 x word; the next 0x01 word lands there, then + 1 word
        # (wrap 19199 -> 0 = pixel 76799 -> 0 above). A pointer > 19199 is outside the contract: event [4] (below).
        # Bus writes are >= 10 clocks apart (NWE low ~83 ns), so a pointer never cuts a word's 4 nibble writes.
        with m.Elif(stream_word(self.wstream, "overlay_ptr")):
            m.d.sync += [ovl_addr.eq(Cat(C(0, 2), self.wstream.data[:15])), ovl_busy.eq(0)]
        ovl_ptr_new = Signal(name="ovl_ptr_new")                 # the clock after an overlay_ptr word
        m.d.sync += ovl_ptr_new.eq(stream_word(self.wstream, "overlay_ptr"))

        # ---- live spans (core write, docs/46 rows 0x68-0x6A): span_ptr = {lane [10:9], column [8:0]} (columns 0..299,
        # lane 0..2); each span_data word {top, bottom} goes to the back buffer (the one the lcd does not show, ~front_core)
        # of that lane at the column, then column + 1, column 299 -> column 0 of the next lane (lane 0 -> 1 -> 2 -> 0; without
        # span3 lane 0 -> 1 -> 0). A lane that does not exist (3, or 2 without span3) drops its words (no BRAM selects it)
        # and wraps to lane 0. One front_core serves all lanes: cmd_span_swap swaps every lane at one frame start.
        front_core = Signal()                                    # lcd `front`, synchronised
        span_lane, span_col = Signal(2, name="span_lane"), Signal(9, name="span_col")
        # column == 299, a register derived after each pointer change: load point = the pointer update (0x68 word or a
        # data word), used at the next span_data word >= 10 clocks later (bus writes are >= 10 clocks apart)
        span_col_last = Signal(name="span_col_last")
        m.d.sync += span_col_last.eq(span_col == PLOT_COLS - 1)
        span_ptr_new = Signal(name="span_ptr_new")               # the clock after a span_ptr word
        span_word = stream_word(self.wstream, "span_data")
        m.d.sync += span_ptr_new.eq(stream_word(self.wstream, "span_ptr"))
        with m.If(stream_word(self.wstream, "span_ptr")):
            m.d.sync += [span_lane.eq(self.wstream.data[9:11]), span_col.eq(self.wstream.data[:9])]
        with m.Elif(span_word):
            with m.If(span_col_last):
                if self.span3:
                    next_lane = Mux(span_lane[1], 0, span_lane + 1)      # 0 -> 1 -> 2 -> 0, 3 -> 0
                else:
                    next_lane = Mux(span_lane == 0, 1, 0)                # 0 -> 1 -> 0, 2 and 3 -> 0
                m.d.sync += [span_col.eq(0), span_lane.eq(next_lane)]
            with m.Else():
                m.d.sync += span_col.eq(span_col + 1)
        # span write registered before the BRAM (an unregistered compare -> BRAM write port took 11.3 ns)
        span_we_q, span_addr_q, span_data_q = Signal(name="span_we_q"), Signal(11, name="span_addr_q"), Signal(16, name="span_data_q")
        m.d.sync += [span_we_q.eq(span_word), span_addr_q.eq(Cat(span_col, span_lane)), span_data_q.eq(self.wstream.data)]
        for ch, mem in enumerate(spans):
            wp = mem.write_port(domain="sync")
            m.d.comb += [wp.en.eq(span_we_q & (span_addr_q[9:11] == ch)),
                         wp.addr.eq(Cat(span_addr_q[:9], ~front_core)), wp.data.eq(span_data_q)]
        # swap request (0x6A cmd_span_swap): `filled` toggles only while no swap is pending (a strobe while pending is
        # ignored); pending = filled != front_core (registered) until the lcd took the swap at a frame start; span_swap =
        # one clock on each front_core change. The strobe is a bus write >= 10 clocks after the last data word (whose
        # registered BRAM write lands 1 clock after the word), so a swap never cuts a word.
        filled = Signal(name="span_filled")
        front_core_d = Signal(name="front_core_d")
        m.d.sync += [self.status.span_pending.eq(filled ^ front_core), front_core_d.eq(front_core),
                     self.status.span_swap.eq(front_core ^ front_core_d)]
        with m.If(self.cmd.cmd_span_swap & ~self.status.span_pending):
            m.d.sync += filled.eq(~filled)

        # stream overrun (docs/46 §3 event [4]): a pointer row written with a value beyond its stream (overlay_ptr >
        # 19199, ref_ptr > 1199, span_ptr column > 299 or a lane that does not exist); wraps by data words never set it. Each range compare is
        # registered one clock after the pointer word (load point = the pointer word; the pointer registers hold until
        # the next bus write >= 10 clocks later), the 1-bit AND / OR one clock after that.
        span_lane_absent = span_lane[1] & span_lane[0] if self.span3 else span_lane[1]   # lane 3 / lanes 2 and 3
        ovl_beyond, ref_beyond, span_beyond = Signal(name="ovl_ptr_beyond"), Signal(name="ref_ptr_beyond"), Signal(name="span_ptr_beyond")
        ovl_new_d, ref_new_d, span_new_d = Signal(name="ovl_ptr_new_d"), Signal(name="ref_ptr_new_d"), Signal(name="span_ptr_new_d")
        m.d.sync += [ovl_beyond.eq(ovl_addr > PIXELS - 1), span_beyond.eq((span_col > PLOT_COLS - 1) | span_lane_absent),
                     ovl_new_d.eq(ovl_ptr_new), span_new_d.eq(span_ptr_new)]
        # ref_beyond / ref_new_d: with the REF pointer below
        m.d.sync += self.status.stream_overrun.eq((ovl_beyond & ovl_new_d) | (ref_beyond & ref_new_d) | (span_beyond & span_new_d))

        # ---- XY plane (core write): registered before the BRAM like the spans -------------------------------------------
        xy_we_q, xy_addr_q, xy_bit_q = Signal(name="xy_we_q"), Signal(range(XY_PLANE), name="xy_addr_q"), Signal(name="xy_bit_q")
        m.d.sync += [xy_we_q.eq(self.xy_plane.xy_we), xy_addr_q.eq(self.xy_plane.xy_addr), xy_bit_q.eq(self.xy_plane.xy_bit)]
        xy_wp = xy_plane.write_port(domain="sync")
        m.d.comb += [xy_wp.en.eq(xy_we_q), xy_wp.addr.eq(xy_addr_q), xy_wp.data.eq(xy_bit_q)]

        # ---- REF upload (core), ref_ptr (0x70) = slot x 300 + column (0..1199): each REF stream word -> REF slot,
        # column, then column + 1 (299 -> next slot's column 0, 1199 -> 0). The pointer is split in two registered steps
        # (an 11-bit compare feeds the column subtract's mux): load at the 0x70 stream word, compares 1 clock
        # later, slot/column 2 clocks later; the next bus write (the first data word) comes >= 10 clocks after it.
        ref_lin, ref_lin_new = Signal(11, name="ref_lin"), Signal(name="ref_lin_new")
        ref_ge, ref_ge_new = Signal(3, name="ref_ge"), Signal(name="ref_ge_new")      # ref_lin >= 300 / 600 / 900
        ref_slot, ref_col = Signal(2, name="ref_slot"), Signal(9, name="ref_col")
        m.d.sync += [ref_lin_new.eq(0), ref_ge_new.eq(ref_lin_new)]
        with m.If(stream_word(self.wstream, "ref_ptr")):
            m.d.sync += [ref_lin.eq(self.wstream.data[:11]), ref_lin_new.eq(1)]
        with m.If(ref_lin_new):
            m.d.sync += ref_ge.eq(Cat(*(ref_lin >= REF_COLS * k for k in range(1, REF_SLOTS))))
        m.d.sync += [ref_beyond.eq(ref_lin > REF_SLOTS * REF_COLS - 1), ref_new_d.eq(ref_lin_new)]   # stream overrun (above)
        ref_write = stream_word(self.wstream, "ref_data")
        for n, r in enumerate(refs):
            wp = r.write_port(domain="sync")
            m.d.comb += [wp.en.eq(ref_write & (ref_slot == n)), wp.addr.eq(ref_col), wp.data.eq(self.wstream.data)]
        with m.If(ref_ge_new):
            m.d.sync += [ref_slot.eq(Mux(ref_ge[2], 3, Mux(ref_ge[1], 2, Mux(ref_ge[0], 1, 0)))),
                         ref_col.eq(ref_lin - Mux(ref_ge[2], 900, Mux(ref_ge[1], 600, Mux(ref_ge[0], 300, 0))))]
        with m.Elif(ref_write):
            with m.If(ref_col == REF_COLS - 1):
                m.d.sync += [ref_col.eq(0), ref_slot.eq(ref_slot + 1)]      # slot 3 + 1 = 0 (2 bits): 1199 -> 0
            with m.Else():
                m.d.sync += ref_col.eq(ref_col + 1)

        # ---- screenshot request (core): 0xA0 with 0xA5 = 1 -> capture 1920 pixels from pixel 0xA1 ----------------------
        # (caps shotbuf only; the lcd side below shares shot_req / shot_ack / shot_start / shot_hit)
        shot_req, shot_ack, shot_ack_core = Signal(name="shot_req"), Signal(name="shot_ack"), Signal(name="shot_ack_core")
        shot_start = Signal(17)
        if self.shotbuf:
            shot_ready = Signal()
            m.submodules += FFSynchronizer(shot_ack, shot_ack_core, o_domain="sync")
            with m.If(self.cmd.shot_strobe & st.shot_enable[0]):
                m.d.sync += [shot_req.eq(~shot_req), shot_start.eq(st.shot_start[:17])]
            m.d.comb += shot_ready.eq((shot_ack_core == shot_req) & ~(self.cmd.shot_strobe & st.shot_enable[0]))
            # read side: element k prefetched at address rd_ptr, `pop` moves on (docs/31 §7 FifoRead)
            shot_rd = [b.read_port(domain="sync", transparent_for=()) for b in shotbuf]
            rd_ptr = Signal(11)
            shot_data = Signal(16)
            with m.If(self.cmd.shot_strobe & st.shot_enable[0]):
                m.d.sync += rd_ptr.eq(0)
            with m.Elif(self.shot.pop):
                m.d.sync += rd_ptr.eq(rd_ptr + 1)
            shot_bank = Signal()                                      # bank of the word on the RAM outputs
            m.d.sync += [shot_bank.eq(rd_ptr[10]), shot_data.eq(Mux(shot_bank, shot_rd[1].data, shot_rd[0].data))]  # registered
            m.d.comb += [shot_rd[0].addr.eq(rd_ptr[:10]), shot_rd[1].addr.eq(rd_ptr[:10]), self.shot.data.eq(shot_data), self.shot.valid.eq(shot_ready),
                         self.status.shot_ready.eq(shot_ready)]

        # ---- settings to the lcd domain ---------------------------------------------------------------------------------
        lcd_set = handover_words(m, [getattr(st, n) for n in LCD_SETTINGS], "lcd")   # word-serial (saves flip-flops)
        lcd_word = {n: lcd_set[i][:len(getattr(st, n))] for i, n in enumerate(LCD_SETTINGS)}   # setting -> its copy
        palette = [lcd_word["palette_%d" % i] for i in range(14)]
        grid_solid, ref_mask = lcd_word["grid_solid"], lcd_word["ref_show"]
        ref_win = [(lcd_word["ref_first_%d" % n], lcd_word["ref_last_%d" % n]) for n in range(4)]
        progress = PROGRESS_FIELDS(lcd_word["progress"])
        bar_show, bar_percent = progress.show, progress.percent
        ch1_colour, ch2_colour, grid_dot_colour = palette[2], palette[3], palette[13]
        span3_colour = palette[10]                               # lane 2 colour: palette_10 (0xCA, frame code 13), regmap_v3 palette_10 doc

        # ---- lcd scan ---------------------------------------------------------------------------------------------------
        hpos = Signal(range(H_TOTAL))
        line = Signal(range(V_TOTAL))
        frame_start = (hpos == 0) & (line == 0)
        with m.If(hpos == H_TOTAL - 1):
            m.d.lcd += [hpos.eq(0), line.eq(Mux(line == V_TOTAL - 1, 0, line + 1))]
        with m.Else():
            m.d.lcd += hpos.eq(hpos + 1)
        col = Signal(9)
        row = Signal(8)
        m.d.comb += [col.eq(hpos - H_START), row.eq(line - V_START)]
        de = within(hpos, (H_START, H_START + WIDTH - 1)) & within(line, (V_START, V_START + HEIGHT - 1))
        hsync = within(hpos, (1, H_SYNC_END - 1))
        vsync = within(line, (1, V_SYNC_END - 1))
        pixel = Signal(range(PIXELS))                            # overlay pixel index of this scan position
        with m.If(frame_start):
            m.d.lcd += pixel.eq(0)
        with m.Elif(de):
            m.d.lcd += pixel.eq(carry(m, "pixel_next", pixel + 1, 17))

        # span buffer swap at the frame start while a swap is requested (filled != front: 0x6A toggled `filled`), so
        # `front` follows `filled`; the frame toggle (to xy.py) follows one clock later (docs/39 §2)
        front = Signal()
        filled_lcd = Signal(name="filled_lcd")
        frame_lcd, frame_next = Signal(name="frame_lcd"), Signal(name="frame_next")
        m.submodules += [FFSynchronizer(filled, filled_lcd, o_domain="lcd"),
                         FFSynchronizer(front, front_core, o_domain="sync"),
                         FFSynchronizer(frame_lcd, self.xy_plane.frame, o_domain="sync")]
        m.d.lcd += frame_next.eq(frame_start)
        with m.If(frame_start & (filled_lcd != front)):
            m.d.lcd += front.eq(~front)
        with m.If(frame_next):
            m.d.lcd += frame_lcd.eq(~frame_lcd)

        # ---- stage 0: addresses + per-pixel attributes --------------------------------------------------------------
        plot_col = Signal(9)
        m.d.comb += plot_col.eq(col - PLOT_COL0)
        in_plot = within(col, (PLOT_COL0, PLOT_COL0 + PLOT_COLS - 1)) & within(row, PLOT_ROWS)
        ovl_r = overlay.read_port(domain="lcd", transparent_for=())
        span_r = [mem.read_port(domain="lcd", transparent_for=()) for mem in spans]
        ref_r = [r.read_port(domain="lcd", transparent_for=()) for r in refs]
        xy_r = xy_plane.read_port(domain="lcd", transparent_for=())
        m.d.comb += ovl_r.addr.eq(pixel)
        for p in span_r:
            m.d.comb += p.addr.eq(Cat(plot_col, front))
        for p in ref_r:
            m.d.comb += p.addr.eq(plot_col)
        # XY plane read address = counter: line base 0 at the frame start, +1 bit row after each box row; within the line
        # the base at column 0, +1 after every second box column (box column offset odd)
        xy_lcd = Signal()
        m.submodules += FFSynchronizer(self.xy_plane.xy, xy_lcd, o_domain="lcd")
        xy_base, xy_rd = Signal(range(XY_PLANE + 1), name="xy_base"), Signal(range(XY_PLANE + 1), name="xy_rd")
        box_col = Signal(9)
        m.d.comb += box_col.eq(col - XY_COLS[0])
        in_box = within(col, XY_COLS) & within(row, XY_ROWS)
        with m.If(frame_start):
            m.d.lcd += xy_base.eq(0)
        with m.Elif((hpos == H_TOTAL - 1) & within(row, XY_ROWS)):
            m.d.lcd += xy_base.eq(xy_base + XY_ROW_BITS)
        with m.If(hpos == H_START - 1):
            m.d.lcd += xy_rd.eq(xy_base)
        with m.Elif(in_box & box_col[0]):
            m.d.lcd += xy_rd.eq(xy_rd + 1)
        m.d.comb += xy_r.addr.eq(xy_rd)
        trace_y = Signal(signed(9))                              # +y up from the centre row
        ref_row = Signal(8)                                      # REF_ROW_BIAS - row = trace_y + 128 (mod 256): bit 7 flipped,
        assert REF_ROW_BIAS - CENTRE_ROW == 128                  # no own subtractor; only bit 7 rides the attrs pipeline
        m.d.comb += [trace_y.eq(CENTRE_ROW - row), ref_row.eq(Cat(trace_y[0:7], ~trace_y[7]))]
        ref_on = Signal(4)
        for n in range(4):
            m.d.comb += ref_on[n].eq(ref_mask[n] & (plot_col >= ref_win[n][0]) & (plot_col <= ref_win[n][1]))

        # graticule: phase counters of the 25-pixel grid and the 5-pixel ticks (0 = on a line / tick)
        gx25, gx5 = Signal(range(25), init=(-GRID_COL0) % 25, name="gx25"), Signal(range(5), init=(-GRID_COL0) % 5, name="gx5")
        gy25, gy5 = Signal(range(25), init=(-GRID_ROW0) % 25, name="gy25"), Signal(range(5), init=(-GRID_ROW0) % 5, name="gy5")
        with m.If(hpos == H_START - 1):                          # column 0 of the next line
            m.d.lcd += [gx25.eq((-GRID_COL0) % 25), gx5.eq((-GRID_COL0) % 5)]
        with m.Elif(de):
            m.d.lcd += [gx25.eq(Mux(gx25 == 24, 0, gx25 + 1)), gx5.eq(Mux(gx5 == 4, 0, gx5 + 1))]
        with m.If(frame_start):
            m.d.lcd += [gy25.eq((-(GRID_ROW0 + V_START)) % 25), gy5.eq((-(GRID_ROW0 + V_START)) % 5)]
        with m.Elif(hpos == H_TOTAL - 1):
            m.d.lcd += [gy25.eq(Mux(gy25 == 24, 0, gy25 + 1)), gy5.eq(Mux(gy5 == 4, 0, gy5 + 1))]
        x_tick, y_tick = within(col, TICK_COLS) & (gx5 == 0), within(row, TICK_ROWS) & (gy5 == 0)
        on_frame = ((col == FRAME_COLS[0]) | (col == FRAME_COLS[1])) & within(row, FRAME_ROWS) \
            | ((row == FRAME_ROWS[0]) | (row == FRAME_ROWS[1])) & within(col, FRAME_COLS)
        frame_tick = x_tick & (within(row, (FRAME_ROWS[0] + 1, FRAME_ROWS[0] + 2)) | within(row, (FRAME_ROWS[1] - 2, FRAME_ROWS[1] - 1))) \
            | y_tick & (within(col, (FRAME_COLS[0] + 1, FRAME_COLS[0] + 2)) | within(col, (FRAME_COLS[1] - 2, FRAME_COLS[1] - 1)))
        v_line = within(col, LINE_COLS) & (gx25 == 0) & within(row, (FRAME_ROWS[0] + 1, FRAME_ROWS[1] - 1))
        h_line = within(row, LINE_ROWS) & (gy25 == 0) & within(col, (FRAME_COLS[0] + 1, FRAME_COLS[1] - 1))
        axis_tick = x_tick & within(row, (CENTRE_ROW - 1, CENTRE_ROW + 1)) | y_tick & within(col, (CENTRE_COL - 1, CENTRE_COL + 1))
        grid_dot = v_line & y_tick | h_line & x_tick
        grat = Signal(2)                                         # 0 none, 1 frame, 2 grid line, 3 dot (0xCD)
        with m.If(on_frame | frame_tick):
            m.d.comb += grat.eq(1)
        with m.Elif(axis_tick | ~grid_solid & grid_dot):
            m.d.comb += grat.eq(3)
        with m.Elif(grid_solid & (v_line | h_line)):
            m.d.comb += grat.eq(2)
        bar = Signal(2)                                          # 0 none, 1 edge, 2 area, 3 fill
        bar_fill_end = Signal(9)
        m.d.comb += bar_fill_end.eq(BAR_FILL_COL0 - 1 + Mux(bar_percent > 100, 100, bar_percent))
        with m.If(~bar_show | ~within(col, BAR_COLS) | ~within(row, BAR_ROWS)):
            m.d.comb += bar.eq(0)
        with m.Elif(within(row, BAR_FILL_ROWS) & (col >= BAR_FILL_COL0) & (col <= bar_fill_end)):
            m.d.comb += bar.eq(3)
        with m.Elif(within(col, BAR_AREA_COLS) & within(row, BAR_AREA_ROWS)):
            m.d.comb += bar.eq(2)
        with m.Else():
            m.d.comb += bar.eq(1)
        # request in the lcd domain: active from the request until the last pixel is written; waiting until the scan
        # reaches the start pixel (shot_start is held by the core while the request is open: the FW writes 0xA0 only
        # after 0xA4 went ready: the stock firmware's busy contract, ../docs/10)
        shot_req_lcd, shot_active, shot_waiting = Signal(name="shot_req_lcd"), Signal(name="shot_active"), Signal(name="shot_waiting")
        shot_hit = Signal(name="shot_hit")                       # 0 without the screenshot buffer
        shot_done = Signal()
        if self.shotbuf:
            m.submodules += FFSynchronizer(shot_req, shot_req_lcd, o_domain="lcd")
            m.d.comb += shot_hit.eq(shot_waiting & de & (pixel == shot_start))
            with m.If(shot_done):
                m.d.lcd += [shot_active.eq(0), shot_ack.eq(shot_req_lcd)]
            with m.Elif((shot_req_lcd != shot_ack) & ~shot_active):
                m.d.lcd += [shot_active.eq(1), shot_waiting.eq(1)]
            with m.If(shot_hit):
                m.d.lcd += shot_waiting.eq(0)
        attrs0 = struct_cat(PIXEL_ATTRS, de=de, hsync=hsync, vsync=vsync, in_plot=in_plot, trace_y=trace_y, ref_row_msb=ref_row[7],
                      ref_on=ref_on, grat=grat, bar=bar, shot_hit=shot_hit, xy_box=xy_lcd & in_box)

        # ---- stage 1 (RAM read) and 2 (RAM outputs registered) ------------------------------------------------------
        a2 = PIXEL_ATTRS(delayed(m, attrs0, 2, "lcd"))
        code2 = delayed(m, ovl_r.data, 1, "lcd")
        span2_w = [delayed(m, p.data, 1, "lcd") for p in span_r]
        ref2_w = [delayed(m, p.data, 1, "lcd") for p in ref_r]
        in_plot2, y2 = a2.in_plot, a2.trace_y
        ref_row2 = Cat(y2[0:7], a2.ref_row_msb)                  # = ref_row two clocks later (bits 0-6 shared with trace_y)
        ref_on2, xy_box2 = a2.ref_on, a2.xy_box
        xy_bit2 = delayed(m, xy_r.data, 1, "lcd")

        # ---- stage 3: palette, layer hits -----------------------------------------------------------------------------
        pal3 = Signal(16)
        key3 = Signal()
        hit3 = Signal(len(spans))
        ref_hit3 = Signal()
        xy_hit3 = Signal()
        m.d.lcd += key3.eq(code2 == 0)
        with m.Switch(code2):
            with m.Case(1):
                m.d.lcd += pal3.eq(WHITE)
            with m.Case(0, 2):
                m.d.lcd += pal3.eq(BLACK)
            for c in range(3, 16):
                with m.Case(c):
                    m.d.lcd += pal3.eq(palette[c - 3])
        for ch in range(len(spans)):
            top, bottom = span2_w[ch][8:16].as_signed(), span2_w[ch][0:8].as_signed()
            m.d.lcd += hit3[ch].eq(in_plot2 & (bottom <= y2) & (y2 <= top))
        m.d.lcd += ref_hit3.eq(in_plot2 & Cat(*(ref_on2[n] & (w[0:8] <= ref_row2) & (ref_row2 <= w[8:16])
                                                for n, w in enumerate(ref2_w))).any())
        m.d.lcd += xy_hit3.eq(xy_box2 & xy_bit2)
        a3 = OUT_ATTRS(delayed(m, struct_cat(OUT_ATTRS, **{n: a2[n] for n, _ in OUT_ATTRS}), 1, "lcd"))
        de3, hs3, vs3, grat3, bar3, shot_hit3 = a3.de, a3.hsync, a3.vsync, a3.grat, a3.bar, a3.shot_hit

        # ---- stage 4: composition -> pins + screenshot ----------------------------------------------------------------
        under = Signal(16)                                       # colour where the overlay pixel is the key
        with m.If(xy_hit3):
            m.d.comb += under.eq(XY_COLOUR)
        with m.Elif(hit3[0]):
            m.d.comb += under.eq(ch1_colour)
        with m.Elif(hit3[1]):
            m.d.comb += under.eq(ch2_colour)
        if self.span3:
            with m.Elif(hit3[2]):
                m.d.comb += under.eq(span3_colour)
        with m.Elif(ref_hit3):
            m.d.comb += under.eq(REF_COLOUR)
        with m.Elif(grat3 == 1):
            m.d.comb += under.eq(FRAME_COLOUR)
        with m.Elif(grat3 == 2):
            m.d.comb += under.eq(GRID_COLOUR)
        with m.Elif(grat3 == 3):
            m.d.comb += under.eq(grid_dot_colour)
        with m.Else():
            m.d.comb += under.eq(BLACK)
        picture = Mux(key3, under, pal3)                         # screenshot colour (no progress bar)
        bar_colour = Mux(bar3 == 3, BAR_FILL, Mux(bar3 == 2, BAR_AREA, BAR_EDGE))
        m.d.lcd += [self.lcd.rgb.eq(Mux(~de3, 0, Mux(bar3 != 0, bar_colour, picture))),
                    self.lcd.de.eq(de3), self.lcd.hsync.eq(~hs3), self.lcd.vsync.eq(~vs3)]   # sync active low

        if self.shotbuf:
            shot_w = [b.write_port(domain="lcd") for b in shotbuf]
            shot_cnt = Signal(11)
            capturing = Signal()
            shot_wa = Mux(shot_hit3, 0, shot_cnt)
            for k in range(2):
                m.d.comb += [shot_w[k].en.eq(de3 & (capturing | shot_hit3) & (shot_wa[10] == k)), shot_w[k].addr.eq(shot_wa[:10]),
                             shot_w[k].data.eq(picture)]
            m.d.comb += [shot_done.eq(de3 & capturing & (shot_cnt == SHOT_WORDS - 1))]
            with m.If(de3 & shot_hit3):
                m.d.lcd += [capturing.eq(1), shot_cnt.eq(1)]
            with m.Elif(shot_done):
                m.d.lcd += capturing.eq(0)
            with m.Elif(de3 & capturing):
                m.d.lcd += shot_cnt.eq(shot_cnt + 1)
        return m
