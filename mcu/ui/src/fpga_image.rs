//! The one "FPGA image mismatch" / "FPGA image missing"
//! state. Shown as a panel over the trace area while the loaded FPGA image is not the app's (id, map_rev) or no image
//! answers (0x49 != 1): the scope functions are refused (no acquisition, generator, REF layer), console, mass storage,
//! the SPI1 commands and ARM stay. On a dead FPGA nothing reaches the LCD (the FPGA drives it): the
//! console `FPGA?` line is the reader then.

use crate::draw::{Area, hline, rect, text, vline};
use crate::text::{Text24, Text32};
use crate::{Code, Frame, carbon};
use core::fmt::Write as _;
use fpgamap::image::ImageId;

/// What the panel shows (fw: fpgamap::image::Loaded of the last image load + image::EXPECTED).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageNote {
    /// No image answers (0x49 != 1); false = an image answers with another (id, map_rev).
    pub missing: bool,
    /// 0x49 read.
    pub ready: u16,
    /// 0xBE image id read.
    pub id: u16,
    /// 0x04 map_rev read (0 on a foreign image id, fpgamap::image::Loaded::read).
    pub map_rev: u16,
    /// The (id, map_rev) this app was built for.
    pub expect: ImageId,
    /// 0x05 image_kind read (fpgamap::image::Loaded::kind); None = not read (a foreign id or map_rev, or no image).
    pub kind: Option<u16>,
}

/// Panel area (inside the trace area, clear of the top and bottom bars and the menu bar).
pub const PANEL: Area = Area { x0: 60, x1: 259, y0: 70, y1: 150 };
const LINE_H: i32 = 16;

/// A map_rev word as "major.minor" ([15:8] major, [7:0] minor), e.g. 0x0200 -> "2.0".
pub(crate) fn rev_text(rev: u16) -> Text24 {
    let mut t = Text24::new();
    let _ = write!(t, "{}.{}", rev >> 8, rev & 0xFF);
    t
}

/// Title and the three body lines (32 bytes: the read line with a three-digit minor revision and
/// the kind is 28).
pub fn lines(n: &ImageNote) -> [Text32; 4] {
    let mut out = [Text32::new(), Text32::new(), Text32::new(), Text32::new()];
    let _ = out[0].write_str(if n.missing { "FPGA image missing" } else { "FPGA image mismatch" });
    let _ = if n.missing {
        write!(out[1], "Read  none (49={:04X})", n.ready)
    } else {
        write!(out[1], "Read  {:04X} {}", n.id, rev_text(n.map_rev).as_str())
    };
    // The id and the map revision are the expected ones: the kind is what is wrong, so the line shows it.
    if let Some(kind) =
        n.kind.filter(|_| !n.missing && ImageId { id: n.id, map_rev: n.map_rev } == n.expect)
    {
        let _ = write!(out[1], " kind {kind:04X}");
    }
    let _ = write!(out[2], "Needs {:04X} {}", n.expect.id, rev_text(n.expect.map_rev).as_str());
    let _ = out[3].write_str("Scope off, console on");
    out
}

// Cold (drawn only while the image does not match): own section, kept out of the fast-flash hot patterns (fw memory.x T4).
#[inline(never)]
pub fn draw(f: &mut Frame, n: &ImageNote) {
    let p = PANEL;
    rect(f, Area { x0: p.x0 + 1, x1: p.x1 - 1, y0: p.y0 + 1, y1: p.y1 - 1 }, carbon::SURFACE);
    hline(f, p.x0, p.x1, p.y0, carbon::RED);
    hline(f, p.x0, p.x1, p.y1, carbon::RED);
    vline(f, p.x0, p.y0, p.y1, carbon::RED);
    vline(f, p.x1, p.y0, p.y1, carbon::RED);
    let l = lines(n);
    text(f, l[0].as_str(), p.x0 + 8, p.y0 + 15, carbon::RED);
    for (i, line) in l[1..].iter().enumerate() {
        text(
            f,
            line.as_str(),
            p.x0 + 8,
            p.y0 + 15 + LINE_H * (i as i32 + 1),
            if i == 2 { crate::look::TEXT_DIM } else { Code::WHITE },
        );
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    const MISMATCH: ImageNote = ImageNote {
        missing: false,
        ready: 1,
        id: 0x5307,
        map_rev: 0,
        expect: ImageId { id: 0x53C4, map_rev: 0x0200 },
        kind: None,
    };

    #[test]
    fn lines_name_the_state_the_read_and_the_expected_image() {
        let shown = |n: &ImageNote| {
            lines(n)
                .iter()
                .map(|t| std::string::String::from(t.as_str()))
                .collect::<std::vec::Vec<_>>()
        };
        assert_eq!(
            shown(&MISMATCH),
            ["FPGA image mismatch", "Read  5307 0.0", "Needs 53C4 2.0", "Scope off, console on"]
        );
        let rev = ImageNote { id: 0x53C4, map_rev: 0x0003, ..MISMATCH };
        assert_eq!(shown(&rev)[1], "Read  53C4 0.3");
        let dead = ImageNote { missing: true, ready: 0xFFFF, id: 0xFFFF, ..MISMATCH };
        assert_eq!(
            shown(&dead)[..3],
            ["FPGA image missing", "Read  none (49=FFFF)", "Needs 53C4 2.0"]
        );
        // only the image kind is wrong: both pairs are equal, the read line adds the kind
        let kind = ImageNote { id: 0x53C4, map_rev: 0x0200, kind: Some(4), ..MISMATCH };
        assert_eq!(
            shown(&kind),
            [
                "FPGA image mismatch",
                "Read  53C4 2.0 kind 0004",
                "Needs 53C4 2.0",
                "Scope off, console on"
            ]
        );
        assert_eq!(shown(&ImageNote { kind: Some(0), ..kind })[1], "Read  53C4 2.0 kind 0000");
        // a minor revision of two digits keeps the kind on the line (UIB-58: 24 bytes cut it off)
        let wide = ImageNote {
            id: 0x53C4,
            map_rev: 0x0A10,
            expect: ImageId { id: 0x53C4, map_rev: 0x0A10 },
            ..kind
        };
        assert_eq!(shown(&wide)[1], "Read  53C4 10.16 kind 0004");
        // another id or revision: the kind (when read) is not shown
        assert_eq!(shown(&ImageNote { map_rev: 0x0003, ..kind })[1], "Read  53C4 0.3");
    }

    #[test]
    #[expect(
        clippy::assertions_on_constants,
        reason = "the assertion pins a compile-time layout / table fact next to the code that relies on it; a const assertion would hide it from the test report"
    )]
    fn panel_stays_inside_its_area_and_the_text_fits() {
        let kind = ImageNote { id: 0x53C4, map_rev: 0x0200, kind: Some(0xFFFF), ..MISMATCH };
        let wide =
            ImageNote { map_rev: 0xFFFF, expect: ImageId { id: 0x53C4, map_rev: 0xFFFF }, ..kind };
        for n in [
            MISMATCH,
            kind,
            wide,
            ImageNote {
                missing: true,
                ready: 0xFFFF,
                id: 0xFFFF,
                map_rev: 0xFFFF,
                expect: ImageId { id: 0xFFFF, map_rev: 0xFFFF },
                kind: None,
            },
        ] {
            let f = crate::tests::image(|b| draw(b, &n));
            let mut ink = 0;
            for y in 0..crate::HEIGHT {
                for x in 0..crate::WIDTH {
                    assert!(
                        PANEL.contains(x as i32, y as i32) || f.get(x, y) == Code::KEY,
                        "pixel {x},{y} outside the panel"
                    );
                    ink += u32::from(f.get(x, y) == carbon::RED);
                }
            }
            assert!(ink > 100, "title + border drawn");
            for l in lines(&n) {
                assert!(
                    8 + crate::draw::text_width(l.as_str()) <= PANEL.x1 - PANEL.x0 - 4,
                    "{}",
                    l.as_str()
                );
            }
        }
        assert!(
            PANEL.y1 < crate::menu::BAR_TOP && PANEL.y0 > crate::draw::KEY_AREA.y0,
            "clear of the bars"
        );
    }
}
