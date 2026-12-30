# Restore chip: the second, small chip top, named BOARD.top (docs/43, "Restore image"; emit:
# restore/emit.py). It holds nothing of the oscilloscope: PLL3 for the LCD, the scan with the picture, the
# bus rows image ID, map_rev, build and fpga_ready, the reload trigger, and a fixed level on every
# other output pin (LEVELS). It needs no bus access to show its picture.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, IOBufferInstance, IOPort
from amaranth.hdl import Module, Mux, ResetSignal, Signal
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out, connect

from . import text as restore_text
from boards import BOARD
from common.ranges import within
from common.strobe_rows import IMAGE_ID, REG_BUILD, REG_ID, REG_MAP_REV, REG_READY
from common.cdc import cross_flag
from common.clock_table import HIER, RESTORE_GCLKS
from common.clocks import LOCK_STABLE, add_gclks, add_pll3
from common.eg4 import lut_rom, read_port
from common.multiboot import MultibootTrigger
from common.regtypes import RESTORE_MAP_REV

board_pins = BOARD.board_pins
lcd_timing = BOARD.lcd_timing
pins = BOARD.pins

# level of the board pins by field of BOARD_PINS, bit 0 first: the levels of the product image
# after its release from reset, before the first write of the firmware. adc_mux: both channels off.
# A board need not have a pin for every field; a pin without a level fails the assert below
BOARD_LEVELS = {
    ("board", "coupling"): 0, ("board", "atten"): 0, ("board", "bw_limit"): 0, ("board", "gain"): 0,
    ("board", "aux_sw"): 0, ("board", "ofs_pwm"): 0, ("board", "buzzer"): 0, ("board", "adc_mux"): 0b11,
    # out35 stands still here
    ("board", "toggle_1k"): 0,
    ("board", "display_bus"): 0b111,                     # at rest
    ("gen_pins", "band_pwm"): 0, ("gen_pins", "gen_off"): 1,
}
# the same by port of LINK_PINS, for a board with an LVDS converter link: both set-up buses at rest,
# line_r5, line_r7 and line_p7 high as before a start of the converter
LINK_LEVELS = {
    "s24_data": 0, "s24_clock": 0, "s24_select_n": 0b11, "s32_data": 0, "s32_clock": 0, "s32_select_n": 1,
    "line_r5": 1, "line_r7": 1, "line_p7": 1,
}


def field_levels():
    """(pins, level of the balls) of every field with a fixed level that this board has"""
    for field, level in BOARD_LEVELS.items():
        if field in board_pins.BOARD_PINS:
            yield board_pins.BOARD_PINS[field], ~level if field in board_pins.INVERTED else level
    for field, field_pins in getattr(board_pins, "LINK_PINS", {}).items():
        yield field_pins, LINK_LEVELS[field]


BACKLIGHT_PIN, = board_pins.BOARD_PINS["board", "backlight"]
# output pins that logic drives
MOVING = {"lcd_pclk", BACKLIGHT_PIN} | {"lcd_%d" % k for k in (*board_pins.LCD_RGB, board_pins.LCD_HSYNC, board_pins.LCD_VSYNC, board_pins.LCD_DE, board_pins.LCD_F8)}
# every other output pin -> its level for good. Converter clocks low, DAC data 0
LEVELS = {
    **{pin: 0 for pin in (*BOARD.converter_pads.CLOCK_PADS, *("dac_d%d" % bit for bit in range(14)))},
    **{pin: level >> k & 1 for field_pins, level in field_levels() for k, pin in enumerate(field_pins)},
}
assert not MOVING & set(LEVELS) and MOVING | set(LEVELS) == {pin for pin, direction in pins.PINS if direction == "o"}


class RestoreClocks(wiring.Component):
    """PLL3 with the LCD outputs, its global buffers and the release of `lcd` from reset"""
    def __init__(self):
        super().__init__({
            "clk_in": In(1),                             # pin: 10 MHz oscillator
            "clk_lcd_out": Out(1), "clk_lcd_pix": Out(1),
            "lock": Out(1),                              # PLL3, asynchronous
            "lcd_released": Out(1),                      # `lcd`: 0 = held in reset
        })

    def elaborate(self, platform):
        m = Module()
        net = {name: Signal(name=name) for row in RESTORE_GCLKS for name in row[1:]}
        m.d.comb += [net["clk_in_pad"].eq(self.clk_in), self.clk_lcd_out.eq(net["clk_lcd_out"]),
                     self.clk_lcd_pix.eq(net["clk_lcd_pix"])]
        add_pll3(m, net, self.lock)
        add_gclks(m, net, RESTORE_GCLKS)
        m.domains += ClockDomain("ref", reset_less=True)
        m.d.comb += ClockSignal("ref").eq(net["clk_in_ref"])
        locked = Signal(name="pll3_locked")
        cross_flag(m, self.lock, locked, "ref", name="pll3_lock_sync")
        lock_count = Signal(range(LOCK_STABLE), name="lock_count")       # clocks in a row with lock
        # rises once, a later loss of lock resets nothing
        running = Signal(name="running")
        with m.If(~running):
            m.d.ref += [lock_count.eq(Mux(locked, lock_count + 1, 0)), running.eq(locked & (lock_count == LOCK_STABLE - 1))]
        cross_flag(m, running, self.lcd_released, "lcd", name="release_lcd")
        return m


# picture and lamp -> pins
Picture = wiring.Signature({"rgb": Out(16), "hsync": Out(1), "vsync": Out(1), "de": Out(1), "lcd_on": Out(1), "backlight": Out(1)})


def text_words():
    """the power-up bits of the text memory: 256 per bitmap row, the left column first"""
    return [word >> (restore_text.COLUMNS - 1 - x) & 1 if x < restore_text.COLUMNS else 0
            for word in restore_text.BITMAP for x in range(256)]


class RestorePicture(wiring.Component):
    """The LCD scan (lcd_timing.py) with the picture of this image, the LCD-on pin and the backlight.
    All outputs are registers of `lcd`; the pins show a position one clock later"""
    def __init__(self):
        super().__init__({"out": Out(Picture)})

    def elaborate(self, platform):
        m = Module()
        out = self.out
        hpos, line = Signal(range(lcd_timing.H_TOTAL), name="hpos"), Signal(range(lcd_timing.V_TOTAL), name="line")
        line_end, de = Signal(name="line_end"), Signal(name="de_here")
        m.d.comb += [line_end.eq(hpos == lcd_timing.H_TOTAL - 1),
                     de.eq(within(hpos, (lcd_timing.H_START, lcd_timing.H_START + lcd_timing.WIDTH - 1)) & within(line, (lcd_timing.V_START, lcd_timing.V_START + lcd_timing.HEIGHT - 1)))]
        m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))
        with m.If(line_end):
            m.d.lcd += line.eq(Mux(line == lcd_timing.V_TOTAL - 1, 0, line + 1))

        # the pixel at (hpos, line): 1 = white, 0 = black. One bit of the bitmap is 2 x 2 pixels, 256 bits
        # of the memory hold a row; the memory answers one clock after its address, so the address is
        # that of the next column. In text_row the bits from 6 on are 0 only in the 64 lines of the text
        m.submodules.text_bits = bits = lut_rom(1, 256 * len(restore_text.BITMAP), text_words())
        text = read_port(bits, "text", "lcd")
        next_column, text_row = Signal(9, name="next_column"), Signal(range(lcd_timing.V_TOTAL), name="text_row")
        text_pixel = Signal(name="text_pixel")
        m.d.comb += [next_column.eq(hpos + 1 - lcd_timing.H_START), text_row.eq(line - (lcd_timing.V_START + restore_text.TOP)),
                     text.addr.eq(Cat(next_column[1:], text_row[1:6])), text.en.eq(1),
                     text_pixel.eq(text.data & (text_row[6:] == 0))]

        vsync = Signal(name="vsync_here")                # changes at the hpos before hsync
        with m.If(hpos == lcd_timing.H_SYNC[0] - 2):
            m.d.lcd += vsync.eq(within(line, lcd_timing.V_SYNC))
        m.d.lcd += [out.rgb.eq((de & text_pixel).replicate(16)), out.de.eq(de),
                    out.hsync.eq(within(hpos, lcd_timing.H_SYNC)), out.vsync.eq(vsync)]

        # LCD on after LCD_ON_DELAY pixel clocks, the lamp from the first frame start after that
        on_left = Signal(range(lcd_timing.LCD_ON_DELAY + 1), name="lcd_on_left", init=lcd_timing.LCD_ON_DELAY)
        with m.If(on_left != 0):
            m.d.lcd += on_left.eq(on_left - 1)
        m.d.lcd += out.lcd_on.eq(on_left == 0)
        with m.If(out.lcd_on & (hpos == 0) & (line == 0)):
            m.d.lcd += out.backlight.eq(1)
        return m


class RestorePads(wiring.Component):
    """The LCD and lamp pins and the MCU bus: four read rows, every other address reads 0; the only write is the reload
    trigger. No clock takes part in a read, so the rows answer without PLL3"""
    def __init__(self, pins, build):
        self.pins, self.build = pins, build
        super().__init__({"picture": In(Picture), "clk_lcd_out": In(1), "lock": In(1)})

    def elaborate(self, platform):
        m = Module()
        p, picture = self.pins, self.picture
        m.d.comb += [p["lcd_%d" % pin].eq(picture.rgb[bit]) for bit, pin in enumerate(board_pins.LCD_RGB)]
        m.d.comb += [p["lcd_%d" % board_pins.LCD_HSYNC].eq(picture.hsync), p["lcd_%d" % board_pins.LCD_VSYNC].eq(picture.vsync),
                     p["lcd_%d" % board_pins.LCD_DE].eq(picture.de), p["lcd_%d" % board_pins.LCD_F8].eq(picture.lcd_on),
                     p[BACKLIGHT_PIN].eq(picture.backlight), p["lcd_pclk"].eq(self.clk_lcd_out)]
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        read = Signal(name="bus_read")
        d_out = Signal(16, name="bus_d_out")
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        m.d.comb += read.eq(~p["exmc_ne0"] & ~p["exmc_noe"])
        rows = {REG_ID: IMAGE_ID, REG_MAP_REV: RESTORE_MAP_REV,
                REG_BUILD: self.build, REG_READY: self.lock}
        with m.Switch(addr):
            for address, value in rows.items():
                with m.Case(address):
                    m.d.comb += d_out.eq(value)
        for bit, pad in enumerate(board_pins.PAD_OF_BIT):
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=read)
        m.domains += ClockDomain("nwe", reset_less=True)
        m.d.comb += ClockSignal("nwe").eq(p["exmc_nwe"])
        m.submodules.u_mboot = trigger = MultibootTrigger()
        m.d.comb += [trigger.write.eq((addr == REG_ID) & ~p["exmc_ne0"]), trigger.d_in.eq(Cat(d_in_bit))]
        return m


class RestoreChip(Elaboratable):
    """build = the build word 0x06. Input pins that nothing reads stay open"""
    def __init__(self, build):
        self.build = build
        self.pins = {name: IOPort(1, name=name) if direction == "io" else Signal(name=name) for name, direction in pins.PINS}

    def ports(self):
        return [self.pins[name] for name, direction in pins.PINS if direction != "io"]

    def elaborate(self, platform):
        m = Module()
        p = self.pins
        m.submodules[HIER] = clocks = RestoreClocks()    # the name the constraints are written with
        m.submodules.u_picture = picture = RestorePicture()
        m.submodules.u_pads = pads = RestorePads(p, self.build)
        self.blocks = {HIER: clocks, "u_picture": picture, "u_pads": pads}   # read by port_check.py
        # a pin of LEVELS, not the clock of a domain
        self.tied = ("dac_clk",)
        m.domains += ClockDomain("lcd")
        m.d.comb += [ClockSignal("lcd").eq(clocks.clk_lcd_pix), ResetSignal("lcd").eq(~clocks.lcd_released),
                     clocks.clk_in.eq(p["clk_in"]), pads.lock.eq(clocks.lock), pads.clk_lcd_out.eq(clocks.clk_lcd_out)]
        connect(m, picture.out, pads.picture)
        m.d.comb += [p[pin].eq(Const(level, 1)) for pin, level in LEVELS.items()]
        return m
