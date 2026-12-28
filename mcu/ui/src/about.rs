//! About panel over the trace area: model, serial, firmware version, FPGA image, turned-on time.
//! Opened by the About item, closed by the next key (that key does nothing else).
//! Layout: label + value in two columns, white on the panel colour, a hint line at the bottom.
//! FPGA row: image ID (register 0xBE); on an interface v3 image also map_rev (0x04, shown as
//! major.minor) and the build commit word (0x06).
//! No checksum line: the bootloader checks the CRC-32 of the app before it starts it.

use crate::draw::{Area, text, value_text};
use crate::text::Text24;
use crate::{Code, Frame};
use core::fmt::Write as _;

mod cold;
pub use cold::draw;

/// What the page shows (the fw reads the FPGA rows when the page opens).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct About<'a> {
    pub model: &'a str,
    pub serial: &'a str,
    pub firmware: &'a str,
    /// 0xBE image ID.
    pub image_id: u16,
    /// Interface v3 image (image_id = fpgamap regs::IMAGE_ID_V3): (map_rev 0x04, build 0x06),
    /// else None.
    pub v3: Option<(u16, u16)>,
    /// Time since power-on (ms).
    pub on_ms: u64,
}

/// Panel area: the info panel (the confirm panel's rectangle: cols 40..279, rows 80..140).
pub const PANEL: Area = crate::menu::PANEL_AREA;

/// The value lines, in order; the panel draws them as rows of two (left, right).
pub fn lines(a: &About) -> [(&'static str, Text24); 5] {
    let mut out = [
        ("Model", Text24::new()),
        ("Serial", Text24::new()),
        ("Firmware", Text24::new()),
        ("FPGA", Text24::new()),
        ("Turned on", Text24::new()),
    ];
    let _ = out[0].1.write_str(a.model);
    let _ = out[1].1.write_str(a.serial);
    let _ = out[2].1.write_str(a.firmware);
    let _ = match a.v3 {
        Some((rev, build)) => write!(
            out[3].1,
            "{:04X} {} {:04x}",
            a.image_id,
            crate::fpga_image::rev_text(rev).as_str(),
            u32::from(build)
        ),
        None => write!(out[3].1, "{:04X}", a.image_id),
    };
    let _ = turned_on(&mut out[4].1, a.on_ms);
    out
}

/// Left column: label width 10 chars (up to 8 of value); right column from this x: label 7 chars +
/// up to 13 of value. Each value ends at its column's end: `RIGHT_X - 6` / `PANEL.x1 - 6`.
pub(crate) const RIGHT_X: i32 = crate::menu::PANEL_TEXT_X + 6 * 18;

/// The manual's 'Turned on' format "00h:00m" (hours not capped at 99).
pub fn turned_on<W: core::fmt::Write>(w: &mut W, uptime_ms: u64) -> core::fmt::Result {
    let min = uptime_ms / 60_000;
    // Plain writes, no write!: core::fmt::write sits in slow flash.
    crate::text::write_dec(w, min / 60, 2)?;
    w.write_str("h:")?;
    crate::text::write_dec(w, min % 60, 2)?;
    w.write_char('m')
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: About = About {
        model: "HDS307S",
        serial: "0001",
        firmware: "0.1",
        image_id: 0x53C4,
        v3: Some((0x0200, 0xa07b)),
        on_ms: 3_725_000,
    };

    #[test]
    fn lines_name_model_serial_firmware_fpga_and_turned_on() {
        let l = lines(&A);
        let shown: [(&str, &str); 5] = core::array::from_fn(|i| (l[i].0, l[i].1.as_str()));
        assert_eq!(
            shown,
            [
                ("Model", "HDS307S"),
                ("Serial", "0001"),
                ("Firmware", "0.1"),
                ("FPGA", "53C4 2.0 a07b"),
                ("Turned on", "01h:02m")
            ]
        );
        let old = About { image_id: 0x5307, v3: None, ..A };
        assert_eq!(lines(&old)[3].1.as_str(), "5307", "no v3 rows on a foreign image");
    }

    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn page_stays_inside_its_panel_and_the_text_fits() {
        let f = crate::tests::image(|b| draw(b, &A));
        let mut ink = 0;
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                let inside = PANEL.contains(x as i32, y as i32);
                assert!(inside || f.get(x, y) == Code::KEY, "pixel {x},{y} outside the panel");
                ink += u32::from(f.get(x, y) == Code::WHITE);
            }
        }
        assert!(ink > 100, "values drawn");
        assert!(
            PANEL.y1 < crate::menu::BAR_TOP && PANEL.y0 > crate::draw::KEY_AREA.y0,
            "clear of the bars"
        );
        let l = lines(&A);
        for (i, (name, value)) in l.iter().enumerate() {
            // a left value ends at its column end (RIGHT_X - 6), a right one inside the panel
            let (x, label_w, end) = if i % 2 == 0 {
                (crate::menu::PANEL_TEXT_X, 10, RIGHT_X - 5)
            } else {
                (RIGHT_X, 7, PANEL.x1)
            };
            assert!(
                (name.len() as i32) < label_w
                    && x + 6 * (label_w + value.as_str().len() as i32) < end,
                "{name}"
            );
        }
        assert!(
            crate::menu::PANEL_LINE_Y[0] > PANEL.y0 + 12 && crate::menu::PANEL_KEY_Y + 2 < PANEL.y1,
            "rows inside the frame"
        );
    }
}
