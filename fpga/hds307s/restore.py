# Restore chip: the second, small chip top hds307s_fpga (docs/43, "Restore image"; emit: HDS_IMAGE =
# restore). It holds nothing of the oscilloscope: PLL3 for the LCD, the scan with the picture, the
# bus rows image ID, map_rev, build and fpga_ready, the reload trigger, and a fixed level on every
# other output pin (LEVELS). It needs no bus access to show its picture.
from amaranth.hdl import Cat, ClockDomain, ClockSignal, Const, Elaboratable, IOBufferInstance, IOPort
from amaranth.hdl import Module, Mux, ResetSignal, Signal
from amaranth.lib import wiring
from amaranth.lib.wiring import In, Out, connect

from . import regmap_v3, restore_text
from .cdc import cross_flag
from .clock_table import HIER, RESTORE_GCLKS
from .clocks import LOCK_STABLE, add_gclks, add_pll3
from .compose import H_START, H_SYNC, H_TOTAL, HEIGHT, V_START, V_SYNC, V_TOTAL, WIDTH, within
from .eg4 import block_ram, read_port, write_port
from .multiboot import MultibootTrigger
from .pads import BOARD_PINS, IMAGE_ID, LCD_DE, LCD_F8, LCD_HSYNC, LCD_ON_DELAY, LCD_RGB, LCD_VSYNC, PAD_OF_BIT
from .pads import REG_ID, REG_READY
from .pins import PINS

# level of the board pins by field of pads.BOARD_PINS, bit 0 first: the levels of the product image
# after its release from reset, before the first write of the firmware. adc_mux: both channels off
BOARD_LEVELS = {
    ("board", "coupling"): 0, ("board", "atten"): 0, ("board", "bw_limit"): 0, ("board", "gain"): 0,
    ("board", "aux_sw"): 0, ("board", "ofs_pwm"): 0, ("board", "buzzer"): 0, ("board", "adc_mux"): 0b11,
    # out35 stands still here
    ("board", "toggle_1k"): 0,
    ("board", "display_bus"): 0b111,                     # at rest
    ("gen_pins", "band_pwm"): 0, ("gen_pins", "gen_off"): 1,
}
BACKLIGHT_PIN, = BOARD_PINS["board", "backlight"]
# output pins that logic drives
MOVING = {"lcd_pclk", BACKLIGHT_PIN} | {"lcd_%d" % k for k in (*LCD_RGB, LCD_HSYNC, LCD_VSYNC, LCD_DE, LCD_F8)}
# every other output pin -> its level for good. Converter clocks low, DAC data 0
LEVELS = {
    **{pin: 0 for pin in ("adc_clk0", "adc_clk1", "dac_clk", *("dac_d%d" % bit for bit in range(14)))},
    **{pin: level >> k & 1 for field, level in BOARD_LEVELS.items() for k, pin in enumerate(BOARD_PINS[field])},
}
assert not MOVING & set(LEVELS) and MOVING | set(LEVELS) == {pin for pin, direction in PINS if direction == "o"}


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
    """The LCD scan of compose.py with the picture of this image, the LCD-on pin and the backlight.
    All outputs are registers of `lcd`; the pins show a position one clock later"""
    def __init__(self):
        super().__init__({"out": Out(Picture)})

    def elaborate(self, platform):
        m = Module()
        out = self.out
        hpos, line = Signal(range(H_TOTAL), name="hpos"), Signal(range(V_TOTAL), name="line")
        line_end, de = Signal(name="line_end"), Signal(name="de_here")
        m.d.comb += [line_end.eq(hpos == H_TOTAL - 1),
                     de.eq(within(hpos, (H_START, H_START + WIDTH - 1)) & within(line, (V_START, V_START + HEIGHT - 1)))]
        m.d.lcd += hpos.eq(Mux(line_end, 0, hpos + 1))
        with m.If(line_end):
            m.d.lcd += line.eq(Mux(line == V_TOTAL - 1, 0, line + 1))

        # the pixel at (hpos, line): 1 = white, 0 = black. One bit of the bitmap is 2 x 2 pixels, 256 bits
        # of the memory hold a row; the memory answers one clock after its address, so the address is
        # that of the next column. In text_row the bits from 6 on are 0 only in the 64 lines of the text
        m.submodules.text_bits = bits = block_ram(1, 256 * len(restore_text.BITMAP), text_words())
        text = read_port(bits, "text", "lcd")
        # WORKAROUND: a block RAM with one port in use has no vendor timing data. This write port gives the
        # memory the cell configuration of xy_bits in compose.py; it never writes, because hsync and de are
        # never 1 together. Its address is not that of `text`: ports with one address share one port of the cell
        unused = write_port(bits, "text_unused_write", "lcd")
        m.d.comb += [unused.en.eq(out.hsync & out.de), unused.addr.eq(Cat(hpos[:8], line[:5])), unused.data.eq(line[5])]
        next_column, text_row = Signal(9, name="next_column"), Signal(range(V_TOTAL), name="text_row")
        text_pixel = Signal(name="text_pixel")
        m.d.comb += [next_column.eq(hpos + 1 - H_START), text_row.eq(line - (V_START + restore_text.TOP)),
                     text.addr.eq(Cat(next_column[1:], text_row[1:6])), text.en.eq(1),
                     text_pixel.eq(text.data & (text_row[6:] == 0))]

        vsync = Signal(name="vsync_here")                # changes at the hpos before hsync
        with m.If(hpos == H_SYNC[0] - 2):
            m.d.lcd += vsync.eq(within(line, V_SYNC))
        m.d.lcd += [out.rgb.eq((de & text_pixel).replicate(16)), out.de.eq(de),
                    out.hsync.eq(within(hpos, H_SYNC)), out.vsync.eq(vsync)]

        # LCD on after LCD_ON_DELAY pixel clocks, the lamp from the first frame start after that
        on_left = Signal(range(LCD_ON_DELAY + 1), name="lcd_on_left", init=LCD_ON_DELAY)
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
        m.d.comb += [p["lcd_%d" % pin].eq(picture.rgb[bit]) for bit, pin in enumerate(LCD_RGB)]
        m.d.comb += [p["lcd_%d" % LCD_HSYNC].eq(picture.hsync), p["lcd_%d" % LCD_VSYNC].eq(picture.vsync),
                     p["lcd_%d" % LCD_DE].eq(picture.de), p["lcd_%d" % LCD_F8].eq(picture.lcd_on),
                     p[BACKLIGHT_PIN].eq(picture.backlight), p["lcd_pclk"].eq(self.clk_lcd_out)]
        addr = Cat(p["exmc_a%d" % i] for i in range(16, 24))
        read = Signal(name="bus_read")
        d_out = Signal(16, name="bus_d_out")
        d_in_bit = [Signal(name="exmc_in_b%d" % bit) for bit in range(16)]   # MCU bit order
        m.d.comb += read.eq(~p["exmc_ne0"] & ~p["exmc_noe"])
        rows = {REG_ID: IMAGE_ID, regmap_v3.ADDR["map_rev"]: regmap_v3.RESTORE_MAP_REV,
                regmap_v3.ADDR["build"]: self.build, REG_READY: self.lock}
        with m.Switch(addr):
            for address, value in rows.items():
                with m.Case(address):
                    m.d.comb += d_out.eq(value)
        for bit, pad in enumerate(PAD_OF_BIT):
            m.submodules["exmc_d%d_buf" % pad] = IOBufferInstance(p["exmc_d%d" % pad], i=d_in_bit[bit], o=d_out[bit], oe=read)
        m.domains += ClockDomain("nwe", reset_less=True)
        m.d.comb += ClockSignal("nwe").eq(p["exmc_nwe"])
        m.submodules.u_mboot = trigger = MultibootTrigger()
        m.d.comb += [trigger.write.eq((addr == REG_ID) & ~p["exmc_ne0"]), trigger.d_in.eq(Cat(d_in_bit))]
        return m


class RestoreChip(Elaboratable):
    """build = the build word 0x06. Input pins that nothing reads stay open"""
    constant_pins = tuple(sorted(LEVELS))                # emit.py: exactly these pins have no logic

    def __init__(self, build):
        self.build = build
        self.pins = {name: IOPort(1, name=name) if direction == "io" else Signal(name=name) for name, direction in PINS}

    def ports(self):
        return [self.pins[name] for name, direction in PINS if direction != "io"]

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
