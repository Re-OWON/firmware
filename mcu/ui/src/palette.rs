//! The overlay's pixel code, the named palette roles (`carbon`: the Carbon set; `look`: roles
//! shared by the modules) and the code -> colour map.
use embedded_graphics::pixelcolor::PixelColor;
use embedded_graphics::pixelcolor::raw::RawU4;

/// One 4-bit pixel code of the overlay.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Code(pub(crate) u8);

impl Code {
    /// The colour key: the FPGA's own layers (traces, grid, XY dot) show here.
    pub const KEY: Code = Code(0);
    pub const WHITE: Code = Code(1);
    pub const BLACK: Code = Code(2);

    /// A palette entry: `index` 0..=12 = register 0xC0 + index (frame code 3 + index). For const
    /// use: a run-time index > 12 panics (use `Code::new` for computed codes).
    pub const fn palette(index: u8) -> Code {
        assert!(index <= 12);
        Code(3 + index)
    }

    pub const fn new(code: u8) -> Code {
        Code(code & 0x0F)
    }

    pub const fn value(self) -> u8 {
        self.0
    }
}

impl PixelColor for Code {
    type Raw = RawU4;
}

/// Named palette codes of the Carbon set (`CARBON_PALETTE`): the same codes as `palette`, with the
/// Carbon colours.
pub mod carbon {
    use super::Code;
    pub const GROUND: Code = Code::palette(0);
    pub const SURFACE: Code = Code::palette(1);
    pub const CH1: Code = Code::palette(2);
    pub const CH2: Code = Code::palette(3);
    pub const GREEN: Code = Code::palette(4);
    pub const SURFACE_HI: Code = Code::palette(5);
    pub const RED: Code = Code::palette(6);
    pub const LINE: Code = Code::palette(7);
    pub const GREY1: Code = Code::palette(8);
    pub const GREY2: Code = Code::palette(9);
    pub const ORANGE: Code = Code::palette(10);
    pub const CYAN: Code = Code::palette(11);
    pub const MAGENTA: Code = Code::palette(12);
}

/// Look roles shared by the modules: one name per meaning, the colour in the Carbon set (where
/// palette index 5 is the dark SURFACE_HI).
pub mod look {
    use super::Code;
    /// Secondary text (key hints, About labels, the note line): the GREY2 text grey.
    pub const TEXT_DIM: Code = super::carbon::GREY2;
    /// The brackets around the decoded part of the bus row: no entry, fault or reason colour.
    pub const DECODED_PART: Code = super::carbon::GREY2;
    /// Fill of the selected row / highlighted value / focused readout.
    pub const SELECT_FILL: Code = Code::WHITE;
    /// Ink on `SELECT_FILL`.
    pub const SELECT_INK: Code = Code::BLACK;
    /// Upright cursor lines (Time, FFT), their end labels and readout (crate::cursor::colour): the
    /// one ink that stands out from both traces (CYAN is almost the colour of CH2 and of a
    /// spectrum), and no FPGA layer uses it (span lane 2 = ORANGE, REF = MAGENTA, grid = palette
    /// 13).
    pub const CURSOR_TIME: Code = Code::WHITE;
}

/// RGB565 the LCD shows for a frame code (palette registers as written at boot); None = key (FPGA
/// layers). The single code -> colour map: firmware read-back compare and host renders both use it
/// (fpgamap::glass::code_rgb565).
pub fn code_rgb565(code: Code) -> Option<u16> {
    fpgamap::glass::code_rgb565(code.0)
}

/// RGB888 of a frame code for host renders: the key shows as `key_rgb` (stands in for the FPGA
/// layers).
pub fn code_rgb(code: Code, key_rgb: [u8; 3]) -> [u8; 3] {
    code_rgb565(code).map_or(key_rgb, rgb565_to_888)
}

pub fn rgb565_to_888(v: u16) -> [u8; 3] {
    let r = u32::from(v >> 11);
    let g = u32::from((v >> 5) & 0x3F);
    let b = u32::from(v & 0x1F);
    [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (b * 255 / 31) as u8]
}
