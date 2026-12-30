//! The one-line readouts at the top right of the trace area: the frequency counter, the Hold = Mask
//! counts and the segment readout (`menu::SegShown` in, text and pixels out). The value text of the
//! counter is `measure_view`'s.
use crate::Frame;
use crate::band_work::BandWork;
use crate::carbon;
use crate::draw::{CELL_BASE, KEY_AREA, TEXT_END, label_block, label_panel, text_width};
use crate::measure_view::put_value;
use crate::text::{Text24, Text32, write_dec};
use core::fmt::Write as _;
use scope_core::channel::ChannelId;
use scope_core::measure::{LevelUnit, Value};

/// The height of one readout line.
const LINE_H: i32 = crate::draw::CELL_H;
/// Room the Mask readout leaves for the counter right of it (15 characters of 6 px).
const COUNTER_SLOT_W: i32 = 6 * 15;

/// Frequency counter (HDS300 manual HOR 'Counter On/Off'): the trigger source's frequency counter,
/// one line at the top right of the trace area (the cursor readout owns the top left, the measure
/// readout the lower left), right-aligned, "CH1 f:1.000kHz" in the source colour on the panel
/// colour; '-' = no signal edges.
pub const COUNTER_ROWS: (i32, i32) = (KEY_AREA.y0 + 3, KEY_AREA.y0 + 3 + LINE_H - 1);

pub fn counter_line(ch: ChannelId, milli_hz: Option<u64>) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(match ch {
        ChannelId::Ch1 => "CH1 f:",
        ChannelId::Ch2 => "CH2 f:",
    });
    put_value(&mut t, milli_hz.map(Value::MilliHz), LevelUnit::Probe(scope_core::user::Probe::X1));
    t
}

// Use: only with Counter on, one line.
#[inline(never)]
pub fn draw_counter(f: &mut Frame, ch: ChannelId, milli_hz: Option<u64>, work: impl BandWork) {
    if !f.rows_hit(COUNTER_ROWS.0, COUNTER_ROWS.1) {
        return;
    }
    let code = match ch {
        ChannelId::Ch1 => carbon::CH1,
        ChannelId::Ch2 => carbon::CH2,
    };
    let t = work.format(|| counter_line(ch, milli_hz));
    label_block(f, COUNTER_ROWS, COUNTER_ROWS.0 + CELL_BASE, (&[], &[t.as_str()]), code);
}

/// The first column the readouts at the right of `COUNTER_ROWS` can reach: the counter's slot, left
/// of it the Mask counts of up to ten million records.
pub(crate) fn counter_row_start(counter: bool, mask: bool) -> i32 {
    const MASK_W: i32 = crate::face::FACE_S.width_bound("Mask 9999999/9999999");
    match (mask, counter) {
        (true, _) => TEXT_END - COUNTER_SLOT_W - MASK_W - 1,
        (false, true) => TEXT_END - COUNTER_SLOT_W,
        (false, false) => TEXT_END,
    }
}

/// The Hold = Mask readout "Mask <failed>/<tested>" on the counter's row (`COUNTER_ROWS`),
/// right-aligned ending 15 characters left of the right edge (the counter's lines are <= 14
/// characters), green while nothing failed, red after.
pub fn mask_line(failed: u32, tested: u32) -> Text32 {
    let mut t = Text32::new();
    let _ = t.write_str("Mask ");
    let _ = write_dec(&mut t, u64::from(failed), 0);
    let _ = t.write_str("/");
    let _ = write_dec(&mut t, u64::from(tested), 0);
    t
}

// Use: only while Hold = Mask, one line.
#[inline(never)]
pub fn draw_mask(f: &mut Frame, failed: u32, tested: u32, work: impl BandWork) {
    if !f.rows_hit(COUNTER_ROWS.0, COUNTER_ROWS.1) {
        return;
    }
    let code = if failed == 0 { carbon::GREEN } else { carbon::RED };
    let t = work.format(|| mask_line(failed, tested));
    let x_end = TEXT_END - COUNTER_SLOT_W;
    let cols = (x_end - text_width(t.as_str()), x_end);
    label_panel(f, COUNTER_ROWS, COUNTER_ROWS.0 + CELL_BASE, cols, (&[], &[t.as_str()]), code);
}

/// "k/N" of the segment with 0-based index `sel` of `count` (the Segment item's value and the
/// readout's head).
pub fn seg_of(sel: u8, count: u8) -> Text24 {
    let mut t = Text24::new();
    let _ = write_dec(&mut t, u64::from(sel) + 1, 0);
    let _ = t.write_str("/");
    let _ = write_dec(&mut t, u64::from(count), 0);
    t
}

/// A time of `ns` nanoseconds as us / ms / s with four significant digits at most (truncated):
/// "0.000us" (ts[0]), "12.50us", "1.234ms", "123.4ms", "5.000s", "8796s". Below 1 ms the unit is
/// us, below 1 s ms, else s.
pub fn seg_time<W: core::fmt::Write>(w: &mut W, ns: u64) -> core::fmt::Result {
    use crate::text::{PREFIX_READOUT, SiStyle, si};
    use scope_core::numfmt::Cut;
    const CUT: Cut = Cut { digits: 4, round: false, full_int: Some(4), lo: -2, hi: 0 };
    const STYLE: SiStyle = SiStyle::new(CUT, &PREFIX_READOUT, crate::text::ZeroStyle::Engine);
    si(w, ns.min(i64::MAX as u64) as i64, -9, "s", &STYLE)
}

/// The segment readout: "Seg k/N" while the sequence fills (k = the segment being captured,
/// 1-based), "k/N +t" while held (t = ts[k], the time since segment 1's trigger). None while no
/// segments are in use (N = 1).
#[inline]
pub fn seg_line(s: crate::menu::SegShown) -> Option<Text24> {
    seg_line_through(s, crate::band_work::Direct)
}

/// `seg_line` with its text formatted through `work`.
fn seg_line_through(s: crate::menu::SegShown, work: impl BandWork) -> Option<Text24> {
    if s.count <= 1 || (s.held && s.finished == 0) {
        return None;
    }
    Some(work.format(|| {
        let mut t = Text24::new();
        if s.held {
            t = seg_of(s.k, s.finished);
            let _ = t.write_str(" +");
            let _ = seg_time(&mut t, s.ts_clocks * crate::menu::SEG_CLOCK_NS);
        } else {
            let _ = t
                .write_str("Seg ")
                .and_then(|()| t.write_str(seg_of(s.finished.min(s.count - 1), s.count).as_str()));
        }
        t
    }))
}

/// The segment readout's row: the line below the counter's (`COUNTER_ROWS`).
pub const SEG_ROWS: (i32, i32) = (COUNTER_ROWS.0 + LINE_H, COUNTER_ROWS.1 + LINE_H);

// Use: only with segments on, one line.
#[inline(never)]
pub fn draw_seg(f: &mut Frame, s: crate::menu::SegShown, work: impl BandWork) {
    if !f.rows_hit(SEG_ROWS.0, SEG_ROWS.1) {
        return;
    }
    let Some(t) = seg_line_through(s, work) else { return };
    label_block(f, SEG_ROWS, SEG_ROWS.0 + CELL_BASE, (&[], &[t.as_str()]), carbon::GREEN);
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;

    #[test]
    fn mask_line_text_and_place() {
        assert_eq!(mask_line(3, 120).as_str(), "Mask 3/120");
        assert_eq!(mask_line(0, 0).as_str(), "Mask 0/0");
        // both counts at their largest: 26 bytes, no number lost (24 bytes cut the last)
        assert_eq!(mask_line(u32::MAX, u32::MAX).as_str(), "Mask 4294967295/4294967295");
        let f = crate::tests::image(|b| draw_mask(b, 0, 7, crate::band_work::Direct));
        let (r0, r1) = COUNTER_ROWS;
        let ink = |x: usize, y: usize| f.get(x, y) == carbon::GREEN;
        assert!(
            (r0..=r1).any(|y| (150..KEY_AREA.x1 as usize).any(|x| ink(x, y as usize))),
            "top right, green"
        );
        let g = crate::tests::image(|b| draw_mask(b, 1, 7, crate::band_work::Direct));
        assert!(
            (r0..=r1)
                .any(|y| (150..KEY_AREA.x1 as usize).any(|x| g.get(x, y as usize) == carbon::RED)),
            "red after a fail"
        );
    }

    /// (count, held, finished, k, ts)
    fn shown(count: u8, held: bool, finished: u8, k: u8, ts_clocks: u64) -> crate::menu::SegShown {
        crate::menu::SegShown { count, max: 16, held, finished, k, ts_clocks }
    }

    #[test]
    fn seg_time_units_and_digits() {
        let t = |ns: u64| {
            let mut w = Text24::new();
            seg_time(&mut w, ns).unwrap();
            std::string::String::from(w.as_str())
        };
        let us = |digits: &str| std::format!("{digits}{}s", "μ");
        assert_eq!(t(0), us("0.000"));
        assert_eq!(t(8), us("0.008"));
        assert_eq!(t(1_234), us("1.234"));
        assert_eq!(t(12_500), us("12.50"));
        assert_eq!(t(999_999), us("999.9"));
        assert_eq!(t(1_000_000), "1.000ms");
        assert_eq!(t(123_456_789), "123.4ms");
        assert_eq!(t(1_000_000_000), "1.000s");
        assert_eq!(t(8_796_000_000_000), "8796s");
    }

    #[test]
    fn seg_line_filling_and_held() {
        assert!(seg_line(shown(1, false, 0, 0, 0)).is_none());
        assert_eq!(seg_line(shown(8, false, 0, 0, 0)).unwrap().as_str(), "Seg 1/8");
        assert_eq!(seg_line(shown(8, false, 7, 0, 0)).unwrap().as_str(), "Seg 8/8");
        assert_eq!(
            seg_line(shown(8, true, 8, 0, 0)).unwrap().as_str(),
            &std::format!("1/8 +0.000{}s", "μ")
        );
        // ts clocks of 8 ns: 125_000 clocks = 1 ms
        assert_eq!(seg_line(shown(16, true, 16, 15, 125_000)).unwrap().as_str(), "16/16 +1.000ms");
        // stopped mid-sequence: N = the finished segments
        assert_eq!(
            seg_line(shown(8, true, 3, 2, 8)).unwrap().as_str(),
            &std::format!("3/3 +0.064{}s", "μ")
        );
        assert!(seg_line(shown(8, true, 0, 0, 0)).is_none());
        assert_eq!(seg_of(2, 4).as_str(), "3/4");
    }

    #[test]
    fn seg_readout_places_below_the_counter_line() {
        let f = crate::tests::image(|b| {
            draw_seg(b, shown(4, false, 1, 0, 0), crate::band_work::Direct);
        });
        let (r0, r1) = SEG_ROWS;
        assert!(
            (r0..=r1).any(
                |y| (250..KEY_AREA.x1 as usize).any(|x| f.get(x, y as usize) == carbon::GREEN)
            )
        );
        assert!(SEG_ROWS.0 > COUNTER_ROWS.1);
        let off = crate::tests::image(|b| {
            draw_seg(b, shown(1, false, 0, 0, 0), crate::band_work::Direct);
        });
        assert!(
            (0..crate::HEIGHT)
                .all(|y| (0..crate::WIDTH).all(|x| off.get(x, y) == crate::Code::KEY))
        );
    }

    #[test]
    fn counter_line_and_place() {
        assert_eq!(counter_line(ChannelId::Ch1, Some(1_000_000)).as_str(), "CH1 f:1.000kHz");
        assert_eq!(counter_line(ChannelId::Ch2, Some(10_000_000_000)).as_str(), "CH2 f:10.00MHz");
        assert_eq!(counter_line(ChannelId::Ch2, None).as_str(), "CH2 f:-");
        let f = crate::tests::image(|b| {
            draw_counter(b, ChannelId::Ch2, Some(123_456_789), crate::band_work::Direct);
        });
        let (r0, r1) = COUNTER_ROWS;
        let ink = |x: usize, y: usize| f.get(x, y) == carbon::CH2;
        assert!(
            (r0..=r1).any(|y| (250..KEY_AREA.x1 as usize).any(|x| ink(x, y as usize))),
            "top right, CH2 colour"
        );
        for y in 0..crate::HEIGHT {
            for x in 0..crate::WIDTH {
                let inside = (r0..=r1).contains(&(y as i32))
                    && x as i32 > KEY_AREA.x1 - 2 - 6 * 24
                    && x as i32 <= TEXT_END + 1;
                assert!(
                    inside || f.get(x, y) == crate::Code::KEY,
                    "pixel {x},{y} outside the counter line"
                );
            }
        }
        // the longest line ("CH1 f:999.9MHz") stays right of a 16-char cursor readout line (top
        // left)
        let widest = KEY_AREA.x1
            - 2
            - 6 * counter_line(ChannelId::Ch1, Some(999_900_000_000)).as_str().len() as i32;
        assert!(widest > crate::cursor::COL_MIN + 2 + 6 * 16, "{widest}");
    }
}
