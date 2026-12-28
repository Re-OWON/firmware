# LCD compositor (docs/39). A pixel is the first of: progress bar (0x7D), MCU overlay (0x01, 4
# bits per pixel; code 0 is the colour key and lets the layers below show), XY plane, live trace
# spans (CH1, CH2, lane 2), REF spans (lanes 3..6), graticule (fixed, no setting), black. Every
# layer gives a 5-bit colour index (table below); one 32 x 16 LUT RAM turns it into RGB565.
# Parts: _layer_writers (core clock: write stream and XY plane into the layer memories and the
# palette); _scan, _graticule, _progress_bar, _pixel (lcd clock: position counters, layer reads,
# colour index, pins); _screenshot (both clocks: 1920 colour indexes, read back as RGB565).
# Settings: the compose record (regmap_v3 NATIVE), sent once per frame in vertical blank.
from amaranth.hdl import *
from amaranth.lib import wiring, data
from amaranth.lib.wiring import In, Out

from . import regmap_v3
from .iface import *
from .cdc import cross_flag, handover_words
from .noreset import holds, read_under
from .eg4 import block_ram, lut_ram, read_port, write_port

# span_ptr lanes 0..2: CH1, CH2, lane 2 (two buffers each). Lane 2 is a third live trace: the MCU
# fills it with any spans it wants drawn (empty at power-up), in the colour of palette_10, under
# CH2 and over REF
LIVE_LANES = 3
# span_ptr lanes 3..6: REF slots 0..3 (one buffer each)
REF_LANE0, REF_SLOTS = LIVE_LANES, 4
# span_ptr lane 7 does not exist: a pointer to it is an overrun
LANES = REF_LANE0 + REF_SLOTS

# LCD scan: 375 pixel clocks per line with a 4-clock hsync. The panel of the unit shows a steady
# picture with it. The frame rate is 6.4935 MHz / (375 x 264) = 65.59 Hz; the vertical timing is
# from lcd_timing. The ST7272A gets hsync, vsync and DE, and DE places the picture. DE must stay
# driven: the back porches (49 clocks, 16 lines, counted from the sync start) are above the maximum
# of the data sheet for a scan without DE (43 clocks, 12 lines).
H_TOTAL, H_SYNC, H_START = 375, (3, 6), 52       # hsync = hpos 3..6, picture columns = hpos 52..371
# picture rows = line 17..256, line 0 = front porch; vsync lasts 4 lines from line 1 on, and both of
# its edges come one pixel clock before an hsync
V_TOTAL, V_SYNC, V_START = 264, (1, 4), 17
WIDTH, HEIGHT = 320, 240
PIXELS = WIDTH * HEIGHT                          # 76800 overlay pixels = 19200 words of 0x01
# graticule (LCD frame): solid frame cols 10 / 311 x rows 19 / 220; 5-pixel ticks
# 2 pixels deep inside the frame on cols 15..305 (rows 20/21, 218/219) and rows 24..214 (cols 11/12,
# 309/310); grid lines x = 35..285 / y = 44..194 every 25 (dots on the 5-pixel ticks); centre axes 3
# pixels wide on col 159..161 / row 118..120, dots on the ticks; frame + ticks win over axes and
# dots. Grid / tick phase origin = the frame's top-left corner
GRID_COL0, GRID_ROW0 = 10, 19
FRAME_COLS, FRAME_ROWS = (10, 311), (19, 220)
TICK_COLS, TICK_ROWS = (15, 305), (24, 214)
LINE_COLS, LINE_ROWS = (35, 285), (44, 194)
CENTRE_COL, CENTRE_ROW = 160, 119                # row 119 = trace y 0, +y up
# trace columns (trace on cols 11..310, inside the frame 10/311): plot column c = screen column
# 11 + c
PLOT_COL0, PLOT_COLS = 11, 300
PLOT_ROWS = (19, 219)
# progress bar (the colours are OWN, table below)
BAR_COLS, BAR_ROWS = (106, 210), (111, 127)
BAR_AREA_COLS, BAR_AREA_ROWS = (108, 208), (112, 125)
BAR_FILL_COL0, BAR_FILL_ROWS = 109, (114, 124)
# XY plane (docs/38 xy): 200 rows x 100 bit columns, a bit column = 2 screen columns (column =
# x[7:1]); box = screen cols 61..260, rows 19..218
XY_COLS, XY_ROWS = (61, 260), (19, 218)
# the box shows the whole plane (iface.XY_PLANE)
assert XY_ROWS[1] - XY_ROWS[0] + 1 == XY_COLS[1] - XY_COLS[0] + 1 == XY_SIZE
# pixels per screenshot request (76800 pixels = 40 requests)
SHOT_WORDS = 1920

# colour index: 0..15 = the overlay code (0 = colour key, black where no layer shows); palette_0..13
# (0xC0..0xCD) = 3..16
KEY = 0
PALETTE = 3
# trace colours: palette_2, palette_3, palette_10
CH1, CH2, LANE2 = PALETTE + 2, PALETTE + 3, PALETTE + 10
GRID_DOT = PALETTE + 13                                      # palette_13
XY_DOT, REF, FRAME, BAR_FILL, BAR_AREA, BAR_EDGE = range(17, 23)
# initial RGB565 of the colour table; the palette rows are 0 until the MCU writes them
COLOURS = {
    KEY: 0x0000,
    1: 0xFFFF,                                   # overlay code 1 = white
    2: 0x0000,                                   # overlay code 2 = black
    XY_DOT: 0xA3DF,
    REF: 0xB9F7,                                 # fixed colour
    FRAME: 0x4A69,                               # fixed colour, not a palette value
    BAR_FILL: 0x42F0,
    BAR_AREA: 0x0001,
    BAR_EDGE: 0x1904,
}
PALETTE_ROW = regmap_v3.ADDR["palette_0"]
assert PALETTE_ROW % 16 == 0 and regmap_v3.ADDR["palette_13"] == PALETTE_ROW + 13

# settings sent to the lcd clock: one 12-bit word
LCD_SETTINGS = data.StructLayout({"ref_show": 4, "progress": 8})
# progress row: bar on, fill percent (0..100)
PROGRESS_FIELDS = data.StructLayout({"show": 1, "percent": 7})


def within(x, bounds):
    return (x >= bounds[0]) & (x <= bounds[1])


# settings of the compose block, handed over by the facade. Each setting is declared here and
# nowhere else: the register table (rows_*.py) names the field and takes its width, sign and place
# from this struct
class ComposeSettings(data.Struct):
    ref_show: 4
    progress: 8
    shot_start: 17


# status of the compose block, read by the facade: the fields of the read rows, then the one-clock
# event pulses. The register table (rows_*.py) names the fields and takes width and sign from this
# struct
class ComposeStatus(data.Struct):
    span_pending: 1
    shot_ready: 1
    span_swap: 1
    stream_overrun: 1


class Compose(wiring.Component):
    def __init__(self):
        super().__init__({
            "xy_plane": In(XyPlane),
            "wstream": In(WStream),
            "shot_fifo": Out(FifoRead),
            "lcd": Out(Lcd),
            "settings": In(ComposeSettings),
            "cmd": In(Commands),
            "status": Out(ComposeStatus),
        })

    def elaborate(self, platform):
        m = Module()
        # memories: write port core, read port lcd (docs/31, Resource budget)
        m.submodules.overlay = self.overlay = block_ram(4, PIXELS)
        # one per lane, word {buffer, column} = {top, bottom}
        self.spans = []
        for lane in range(LIVE_LANES):
            # power-up content empty: all-0 spans would draw a trace at y 0 before the first record
            mem = block_ram(16, 2 * 512, [EMPTY_SPAN] * (2 * 512))
            m.submodules["span%d" % lane] = mem
            self.spans.append(mem)
        # one per slot, word column = {top, bottom}, no swap
        self.refs = []
        for n in range(REF_SLOTS):
            # power-up: empty words, a slot never written shows nothing
            mem = block_ram(16, 512, [EMPTY_SPAN] * 512)
            m.submodules["ref%d" % n] = mem
            self.refs.append(mem)
        # two XY planes, address {bit, plane}: xy.py draws in the hidden one
        m.submodules.xy_bits = self.xy_bits = block_ram(1, 2 * XY_PLANE)
        m.submodules.colours = self.colours = lut_ram(16, 32, [COLOURS.get(i, 0) for i in range(32)])
        # Crossing core -> lcd without a synchronizer: the colour table is written in `core` and
        # read combinationally into the `lcd` register of the pins (lcd_colour_read). A palette
        # write during a pixel can give that one pixel a mixed colour (bits of the previous and the
        # new word); the table is written by the MCU, not while a picture is drawn. The path from
        # the core register to the lcd register must arrive within 2 lcd periods (cross_bound.py,
        # CORE=LCD).
        # Span buffer swap (docs/39): `filled` toggles in the core per swap request, `front` (the
        # buffer the lcd shows) follows it at the next frame start
        self.filled = Signal(name="span_filled")
        self.front = Signal()

        self._layer_writers(m)

        # settings: one pass of the word hand-over per frame, started by the frame toggle at line 0
        # (16 blank lines remain, ~900 us; a pass takes ~0.5 us, cdc.py handover_words), so a frame
        # is drawn with one set of settings
        frame_seen = Signal()
        frame_event = Signal()
        m.d.sync += frame_seen.eq(self.xy_plane.frame)
        m.d.comb += frame_event.eq(self.xy_plane.frame != frame_seen)
        copy = handover_words(m, Cat(self.settings.ref_show, self.settings.progress), "lcd", start=frame_event)
        settings = LCD_SETTINGS(copy[:LCD_SETTINGS.size])

        self._scan(m)
        picture = self._pixel(m, settings)
        self._screenshot(m, picture)
        return m

    # ---- core clock ------------------------------------------------------------------------------
    def _layer_writers(self, m):
        """write stream words and XY plane bits into the layer memories. Bus writes are at least
        WRITE_GAP_MIN clocks apart (iface.py): a word that starts here ends before the next."""
        ws = self.wstream
        assert WRITE_GAP_MIN > 5, "the longest job, one overlay word: loaded, 4 nibble writes"

        # palette (0xC0..0xCD): registered, then one colour table word
        colour_we = Signal()
        colour_index = Signal(5)
        colour_rgb = Signal(16, reset_less=True)                 # stream data
        read_under(colour_we, colour_rgb)
        m.d.sync += [
            colour_we.eq(ws.valid & within(ws.addr, (PALETTE_ROW, PALETTE_ROW + 13))),
            colour_index.eq(ws.addr[:4] + PALETTE),
            colour_rgb.eq(ws.data),
        ]
        colour_w = write_port(self.colours, "palette_write")
        m.d.comb += [colour_w.en.eq(colour_we), colour_w.addr.eq(colour_index), colour_w.data.eq(colour_rgb)]

        # overlay: one overlay_data word = 4 pixels, pixel 4w + k = nibble k, written on 4 clocks;
        # overlay_ptr = word address 0..19199 of the next word, then + 1 (19199 -> 0)
        ovl_w = write_port(self.overlay, "overlay_write")
        ovl_addr = Signal(range(PIXELS))
        ovl_word = Signal(16, reset_less=True)                   # loads only with a stream word
        holds(ovl_word)
        ovl_nibble = Signal(2)
        ovl_busy = Signal()
        m.d.comb += [ovl_w.en.eq(ovl_busy), ovl_w.addr.eq(ovl_addr), ovl_w.data.eq(ovl_word.word_select(ovl_nibble, 4))]
        with m.If(ovl_busy):
            m.d.sync += [ovl_addr.eq(Mux(ovl_addr == PIXELS - 1, 0, ovl_addr + 1)), ovl_nibble.eq(ovl_nibble + 1)]
            with m.If(ovl_nibble == 3):
                m.d.sync += ovl_busy.eq(0)
        with m.If(stream_word(ws, regmap_v3.ADDR["overlay_data"])):
            m.d.sync += [ovl_word.eq(ws.data), ovl_nibble.eq(0), ovl_busy.eq(1)]
        with m.Elif(stream_word(ws, regmap_v3.ADDR["overlay_ptr"])):
            m.d.sync += [ovl_addr.eq(Cat(C(0, 2), ws.data[:15])), ovl_busy.eq(0)]

        # trace upload (docs/46 rows 0x68, 0x69), live traces and references alike: span_ptr = {lane
        # [11:9], column [8:0]}; each span_data word {top, bottom} goes to that lane at the column,
        # then column + 1, column 299 -> column 0 of the next lane of its group (live 0 -> 1 -> 2 ->
        # 0, REF 3 -> 4 -> 5 -> 6 -> 3). A live lane is written in its back buffer (~front), a REF
        # lane directly. Lane 7 does not exist: it drops its words and wraps to lane 0.
        front_core = Signal()
        cross_flag(m, self.front, front_core, "sync")
        span_lane = Signal(3)
        span_col = Signal(9)
        # registered: compare and lane mux do not fit one clock
        span_col_last = Signal()
        span_word = stream_word(ws, regmap_v3.ADDR["span_data"])
        m.d.sync += span_col_last.eq(span_col == PLOT_COLS - 1)
        next_lane = Mux(span_lane == LIVE_LANES - 1, 0, Mux(span_lane == LANES - 1, REF_LANE0, span_lane + 1))
        with m.If(stream_word(ws, regmap_v3.ADDR["span_ptr"])):
            m.d.sync += [span_col.eq(ws.data[:9]), span_lane.eq(ws.data[9:12])]
        with m.Elif(span_word & span_col_last):
            m.d.sync += [span_col.eq(0), span_lane.eq(next_lane)]
        with m.Elif(span_word):
            m.d.sync += span_col.eq(span_col + 1)
        # registered before the block RAM: lane compare and write enable do not fit one clock
        span_we_q = Signal()
        span_col_q = Signal(9)
        span_lane_q = Signal(3)
        span_data_q = Signal(16, reset_less=True)                # stream data
        read_under(span_we_q, span_data_q)
        m.d.sync += [span_we_q.eq(span_word), span_col_q.eq(span_col), span_lane_q.eq(span_lane), span_data_q.eq(ws.data)]
        for lane, mem in enumerate(self.spans):
            wp = write_port(mem, f"span{lane}_write")
            m.d.comb += [wp.en.eq(span_we_q & (span_lane_q == lane)), wp.addr.eq(Cat(span_col_q, ~front_core)),
                         wp.data.eq(span_data_q)]
        for n, mem in enumerate(self.refs):
            wp = write_port(mem, f"ref{n}_write")
            m.d.comb += [wp.en.eq(span_we_q & (span_lane_q == REF_LANE0 + n)), wp.addr.eq(span_col_q), wp.data.eq(span_data_q)]
        # swap request (0x6A): pending until the lcd took it at a frame start; a request while
        # pending is ignored; span_swap = one clock on each change of the shown buffer
        front_core_d = Signal()
        m.d.sync += [self.status.span_pending.eq(self.filled ^ front_core), front_core_d.eq(front_core),
                     self.status.span_swap.eq(front_core ^ front_core_d)]
        with m.If(self.cmd.cmd_span_swap & ~self.status.span_pending):
            m.d.sync += self.filled.eq(~self.filled)

        # XY plane that is not shown: registered before the block RAM like the spans
        xy_we_q = Signal()
        xy_addr_q = Signal(range(2 * XY_PLANE))
        xy_bit_q = Signal()
        m.d.sync += [xy_we_q.eq(self.xy_plane.xy_we), xy_addr_q.eq(Cat(~self.xy_plane.front, self.xy_plane.xy_addr)),
                     xy_bit_q.eq(self.xy_plane.xy_bit)]
        xy_w = write_port(self.xy_bits, "xy_write")
        m.d.comb += [xy_w.en.eq(xy_we_q), xy_w.addr.eq(xy_addr_q), xy_w.data.eq(xy_bit_q)]

        # stream overrun (docs/46, event [4]): a pointer word beyond its stream, never a wrap by a
        # data word. The compares see the whole 16-bit word (also the bits the pointer register
        # drops), registered at the word; one clock later their OR, a bad overlay pointer -> word 0
        ovl_beyond, span_beyond = Signal(name="ovl_beyond"), Signal(name="span_beyond")
        m.d.sync += [
            ovl_beyond.eq(stream_word(ws, regmap_v3.ADDR["overlay_ptr"]) & (ws.data >= PIXELS // 4)),
            span_beyond.eq(stream_word(ws, regmap_v3.ADDR["span_ptr"])
                           & ((ws.data[:9] >= PLOT_COLS) | (ws.data[9:12] >= LANES) | (ws.data[12:] != 0))),
            self.status.stream_overrun.eq(ovl_beyond | span_beyond),
        ]
        with m.If(ovl_beyond):
            m.d.sync += ovl_addr.eq(0)

    # ---- lcd clock -------------------------------------------------------------------------------
    def _scan(self, m):
        """position counters. hpos, line, col, row and pixel are the present position; the pins
        show it one clock later."""
        self.hpos = hpos = Signal(range(H_TOTAL))
        self.line = line = Signal(range(V_TOTAL))
        # screen column / row, valid while `de`
        self.col = col = Signal(9)
        self.row = row = Signal(8)
        self.de = de = Signal()
        self.line_end = line_end = Signal()
        self.frame_start = frame_start = Signal()
        m.d.comb += [
            line_end.eq(hpos == H_TOTAL - 1),
            frame_start.eq((hpos == 0) & (line == 0)),
            col.eq(hpos - H_START),
            row.eq(line - V_START),
            de.eq(within(hpos, (H_START, H_START + WIDTH - 1)) & within(line, (V_START, V_START + HEIGHT - 1))),
        ]
        m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))
        with m.If(line_end):
            m.d.lcd += line.eq(Mux(line == V_TOTAL - 1, 0, line + 1))

        # index of the present pixel, 0..76799, and of the next one (the overlay read address)
        self.pixel = pixel = Signal(range(PIXELS))
        self.pixel_next = pixel_next = Signal(range(PIXELS))
        m.d.comb += pixel_next.eq(Mux(frame_start, 0, pixel + de))
        m.d.lcd += pixel.eq(pixel_next)

        # frame start: take a requested span buffer swap; the frame toggle (to xy.py and the
        # settings) follows one clock later
        filled_lcd = Signal()
        frame_toggle = Signal()
        frame_start_d = Signal()
        cross_flag(m, self.filled, filled_lcd, "lcd")
        cross_flag(m, frame_toggle, self.xy_plane.frame, "sync")
        m.d.lcd += frame_start_d.eq(frame_start)
        with m.If(frame_start):
            m.d.lcd += self.front.eq(filled_lcd)
        with m.If(frame_start_d):
            m.d.lcd += frame_toggle.eq(~frame_toggle)

    def _graticule(self, m):
        """colour index of the graticule at the present position (KEY = nothing here)"""
        col, row = self.col, self.row
        # phase counters of the 25-pixel grid and the 5-pixel ticks (0 = on a line / tick)
        gx25 = Signal(range(25))
        gx5 = Signal(range(5))
        gy25 = Signal(range(25))
        gy5 = Signal(range(5))
        with m.If(self.hpos == H_START - 1):                     # column 0 of the line comes next
            m.d.lcd += [gx25.eq(-GRID_COL0 % 25), gx5.eq(-GRID_COL0 % 5)]
        with m.Elif(self.de):
            m.d.lcd += [gx25.eq(Mux(gx25 == 24, 0, gx25 + 1)), gx5.eq(Mux(gx5 == 4, 0, gx5 + 1))]
        with m.If(self.frame_start):                             # line 0
            m.d.lcd += [gy25.eq(-(GRID_ROW0 + V_START) % 25), gy5.eq(-(GRID_ROW0 + V_START) % 5)]
        with m.Elif(self.line_end):
            m.d.lcd += [gy25.eq(Mux(gy25 == 24, 0, gy25 + 1)), gy5.eq(Mux(gy5 == 4, 0, gy5 + 1))]

        (left, right), (top, bottom) = FRAME_COLS, FRAME_ROWS
        x_tick = within(col, TICK_COLS) & (gx5 == 0)
        y_tick = within(row, TICK_ROWS) & (gy5 == 0)
        frame = ((col == left) | (col == right)) & within(row, FRAME_ROWS) \
            | ((row == top) | (row == bottom)) & within(col, FRAME_COLS)
        frame_tick = x_tick & (within(row, (top + 1, top + 2)) | within(row, (bottom - 2, bottom - 1))) \
            | y_tick & (within(col, (left + 1, left + 2)) | within(col, (right - 2, right - 1)))
        v_line = within(col, LINE_COLS) & (gx25 == 0) & within(row, (top + 1, bottom - 1))
        h_line = within(row, LINE_ROWS) & (gy25 == 0) & within(col, (left + 1, right - 1))
        axis_dot = x_tick & within(row, (CENTRE_ROW - 1, CENTRE_ROW + 1)) | y_tick & within(col, (CENTRE_COL - 1, CENTRE_COL + 1))
        grid_dot = v_line & y_tick | h_line & x_tick
        index = Signal(5, name="graticule_index")
        with m.If(frame | frame_tick):
            m.d.comb += index.eq(FRAME)
        with m.Elif(axis_dot | grid_dot):
            m.d.comb += index.eq(GRID_DOT)
        return index

    def _progress_bar(self, m, progress):
        """colour index of the progress bar at the present position (KEY = nothing here)"""
        # the bar stays: it is not in the screenshot (the screenshot reads the picture before it)
        # and the MCU holds overlay uploads during a save, so the bar is the only sign of life then
        col, row = self.col, self.row
        fill_end = Signal(9)                                     # last filled column
        m.d.comb += fill_end.eq(BAR_FILL_COL0 - 1 + Mux(progress.percent > 100, 100, progress.percent))
        index = Signal(5, name="bar_index")
        with m.If(progress.show & within(col, BAR_COLS) & within(row, BAR_ROWS)):
            with m.If(within(row, BAR_FILL_ROWS) & (col >= BAR_FILL_COL0) & (col <= fill_end)):
                m.d.comb += index.eq(BAR_FILL)
            with m.Elif(within(col, BAR_AREA_COLS) & within(row, BAR_AREA_ROWS)):
                m.d.comb += index.eq(BAR_AREA)
            with m.Else():
                m.d.comb += index.eq(BAR_EDGE)
        return index

    def _pixel(self, m, settings):
        """layer reads, the colour index of the present position and the pins; returns the index
        without the progress bar. A block RAM answers one clock after its address, so each is read
        at the address of the next position: its output belongs to the present one, like everything
        computed from the counters."""
        hpos, col, row, de = self.hpos, self.col, self.row, self.de
        # trace column of the next position, 0..299 inside the plot
        plot_col_next = Signal(9)
        in_plot = Signal()
        m.d.comb += [plot_col_next.eq(col - (PLOT_COL0 - 1)),
                     in_plot.eq(within(col, (PLOT_COL0, PLOT_COL0 + PLOT_COLS - 1)) & within(row, PLOT_ROWS))]

        # overlay
        overlay_r = read_port(self.overlay, "overlay_read", domain="lcd")
        m.d.comb += overlay_r.addr.eq(self.pixel_next)

        # live spans: bottom <= y <= top, y = +up from the centre row
        trace_y = Signal(signed(9))
        m.d.comb += trace_y.eq(CENTRE_ROW - row)
        span_hit = Signal(len(self.spans))
        for lane, mem in enumerate(self.spans):
            rp = read_port(mem, f"span{lane}_read", domain="lcd")
            bottom, top = rp.data[0:8].as_signed(), rp.data[8:16].as_signed()
            m.d.comb += [rp.addr.eq(Cat(plot_col_next, self.front)),
                         span_hit[lane].eq(in_plot & (bottom <= trace_y) & (trace_y <= top))]

        # REF traces: the same signed span words; a column without a trace holds EMPTY_SPAN and
        # never hits
        ref_hit = Signal(REF_SLOTS)
        for n, mem in enumerate(self.refs):
            rp = read_port(mem, f"ref{n}_read", domain="lcd")
            bottom, top = rp.data[0:8].as_signed(), rp.data[8:16].as_signed()
            m.d.comb += [rp.addr.eq(plot_col_next), ref_hit[n].eq(in_plot & settings.ref_show[n] & (bottom <= trace_y) & (trace_y <= top))]

        # XY plane: address = first bit of the row, + 1 after every second box column. Both flags
        # change at the frame toggle (line 0) and have crossed long before the first row of the box
        xy_on = Signal()
        xy_front = Signal()
        cross_flag(m, self.xy_plane.xy, xy_on, "lcd")
        cross_flag(m, self.xy_plane.front, xy_front, "lcd")
        xy_r = read_port(self.xy_bits, "xy_read", domain="lcd")
        xy_row_addr = Signal(range(XY_PLANE + 1))
        xy_addr = Signal(range(XY_PLANE + 1))
        xy_addr_next = Signal(range(XY_PLANE + 1))
        in_box = within(col, XY_COLS) & within(row, XY_ROWS)
        second_col = (col - XY_COLS[0])[0]
        with m.If(self.frame_start):
            m.d.lcd += xy_row_addr.eq(0)
        with m.Elif(self.line_end & within(row, XY_ROWS)):
            m.d.lcd += xy_row_addr.eq(xy_row_addr + XY_ROW_BITS)
        m.d.comb += xy_addr_next.eq(Mux(hpos == H_START - 1, xy_row_addr, xy_addr + (in_box & second_col)))
        m.d.lcd += xy_addr.eq(xy_addr_next)
        m.d.comb += xy_r.addr.eq(Cat(xy_front, xy_addr_next))
        xy_hit = xy_on & in_box & xy_r.data

        # the first layer that shows here gives the colour
        graticule = self._graticule(m)
        bar = self._progress_bar(m, PROGRESS_FIELDS(settings.progress))
        picture = Signal(5)                                      # everything but the progress bar
        with m.If(overlay_r.data != KEY):
            m.d.comb += picture.eq(overlay_r.data)
        with m.Elif(xy_hit):
            m.d.comb += picture.eq(XY_DOT)
        with m.Elif(span_hit[0]):
            m.d.comb += picture.eq(CH1)
        with m.Elif(span_hit[1]):
            m.d.comb += picture.eq(CH2)
        with m.Elif(span_hit[2]):
            m.d.comb += picture.eq(LANE2)
        with m.Elif(ref_hit.any()):
            m.d.comb += picture.eq(REF)
        with m.Else():
            m.d.comb += picture.eq(graticule)
        shown_index = Signal(5)
        # black outside the picture
        m.d.comb += shown_index.eq(Mux(~de, KEY, Mux(bar != KEY, bar, picture)))

        # vsync at the present position: loaded so that it changes at the hpos before hsync
        vsync = Signal()
        with m.If(hpos == H_SYNC[0] - 2):
            m.d.lcd += vsync.eq(within(self.line, V_SYNC))
        colour_r = read_port(self.colours, "lcd_colour_read", domain="comb")
        m.d.comb += colour_r.addr.eq(shown_index)
        m.d.lcd += [
            self.lcd.rgb.eq(colour_r.data),
            self.lcd.de.eq(de),
            self.lcd.hsync.eq(within(hpos, H_SYNC)),                     # syncs active high
            self.lcd.vsync.eq(vsync),
        ]
        return picture

    # ---- screenshot: request and read-back in the core, capture in the lcd clock -----------------
    def _screenshot(self, m, picture):
        """a strobe (0x60) captures 1920 pixels from pixel index 0x61 / 0x62 (0..76799) on, without
        the progress bar. The buffer holds colour indexes; the colour table gives the RGB565 at the
        read-back. A request is open from the strobe until its last pixel is written (request toggle
        != acknowledge toggle); a strobe while one is open is ignored, so its start address and its
        pixels stay. A strobe with a start beyond the last pixel is ignored too: the scan never
        reaches it, the request would stay open for ever; it also clears the read pointer, so no
        word of an older capture reads as valid afterwards."""
        # write lcd, read core; two banks (address bit 10), so that the buffer maps to two 1K x 9
        # block RAMs
        banks = [block_ram(5, 1024) for _ in range(2)]
        for k, mem in enumerate(banks):
            m.submodules["shotbuf%d" % k] = mem
        req = Signal(name="shot_req")
        ack = Signal(name="shot_ack")
        ack_core = Signal(name="shot_ack_core")
        req_lcd = Signal(name="shot_req_lcd")
        cross_flag(m, ack, ack_core, "sync")
        cross_flag(m, req, req_lcd, "lcd")

        # core: request
        strobe = Signal(name="shot_strobe")
        idle = Signal(name="shot_idle")
        accept = Signal(name="shot_accept")
        start = Signal.like(self.settings.shot_start, name="shot_start")
        # registered: the start rows are written before the strobe
        start_valid = Signal(name="shot_start_valid")
        m.d.sync += start_valid.eq(self.settings.shot_start < PIXELS)
        m.d.comb += [strobe.eq(self.cmd.shot_strobe), idle.eq(ack_core == req),
                     accept.eq(strobe & idle & start_valid)]
        with m.If(accept):
            m.d.sync += [req.eq(~req), start.eq(self.settings.shot_start)]
        m.d.comb += self.status.shot_ready.eq(idle & ~accept)

        # core: read-back, the element at rd_ptr prefetched, `pop` moves on
        # (docs/31, Read path, FifoRead; the facade registers data)
        rd_ptr = Signal(11, init=SHOT_WORDS)   # SHOT_WORDS = no capture or all read: nothing valid
        # bank of the words on the RAM outputs
        rd_bank = Signal()
        rd_index = Signal(5)
        m.d.comb += self.shot_fifo.valid.eq(self.status.shot_ready & (rd_ptr != SHOT_WORDS))
        with m.If(accept):
            m.d.sync += rd_ptr.eq(0)
        # a start beyond the last pixel: ignored, nothing to read now
        with m.Elif(strobe & idle):
            # (a strobe while a request is open: idle = 0, nothing changes)
            m.d.sync += rd_ptr.eq(SHOT_WORDS)
        with m.Elif(self.shot_fifo.pop & self.shot_fifo.valid):
            m.d.sync += rd_ptr.eq(rd_ptr + 1)
        reads = [read_port(mem, f"shot{k}_read") for k, mem in enumerate(banks)]
        m.d.comb += [rp.addr.eq(rd_ptr[:10]) for rp in reads]
        m.d.sync += [rd_bank.eq(rd_ptr[10]), rd_index.eq(Mux(rd_bank, reads[1].data, reads[0].data))]
        colour_r = read_port(self.colours, "shot_colour_read", domain="comb")
        m.d.comb += [colour_r.addr.eq(rd_index), self.shot_fifo.data.eq(colour_r.data)]

        # lcd: capture from the start pixel on, over picture pixels only. `start` (17 bits) crosses
        # to `lcd` without a synchronizer: it is loaded in the clock of the request toggle and used
        # only under req_lcd != ack, which reaches the lcd side after the two synchronizer
        # flip-flops, so `start` has been stable for two lcd periods (cross_bound.py: every core ->
        # lcd path arrives within 2 lcd periods, as for the held bus of handover_words)
        capturing = Signal()
        count = Signal(11)                                       # pixels written
        write = Signal(name="shot_write")
        m.d.comb += write.eq(self.de & (capturing | (req_lcd != ack) & (self.pixel == start)))
        for k, mem in enumerate(banks):
            wp = write_port(mem, f"shot{k}_write", domain="lcd")
            m.d.comb += [wp.en.eq(write & (count[10] == k)), wp.addr.eq(count[:10]), wp.data.eq(picture)]
        with m.If(write & (count == SHOT_WORDS - 1)):
            m.d.lcd += [capturing.eq(0), count.eq(0), ack.eq(req_lcd)]
        with m.Elif(write):
            m.d.lcd += [capturing.eq(1), count.eq(count + 1)]
