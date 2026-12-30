//! The text of the label of the Bode plot.
use crate::menu::{BODE_START_TEXT, BODE_STOP_TEXT};
use crate::text::{Text24, write_dec};
use core::fmt::Write as _;
use scope_core::bode::{Label, POINTS};

/// "23/50" while the sweep runs, else "100Hz-100kHz" in the menu's texts of Start and Stop.
#[inline(never)]
pub(super) fn bode_label_text(label: Label) -> Text24 {
    let mut t = Text24::new();
    // plain writes, as `super::labelled`; the longest text, "100kHz-25MHz", fits
    let _ = match label {
        Label::Running { done, points } => write_dec(&mut t, u64::from(done), 1)
            .and_then(|()| t.write_str("/"))
            .and_then(|()| write_dec(&mut t, u64::from(POINTS[usize::from(points)]), 1)),
        Label::Range { start, stop } => t
            .write_str(BODE_START_TEXT.get(usize::from(start)))
            .and_then(|()| t.write_str("-"))
            .and_then(|()| t.write_str(BODE_STOP_TEXT.get(usize::from(stop)))),
    };
    t
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The count and every range of the menu read as its own options: a wrong pair of texts would
    /// give the plot a wrong frequency axis.
    #[test]
    fn the_bode_label_reads_the_count_or_the_range_of_the_menu() {
        let check = |label, text| assert_eq!(bode_label_text(label).as_str(), text);
        check(Label::Running { done: 23, points: 0 }, "23/50");
        check(Label::Range { start: 1, stop: 2 }, "100Hz-100kHz");
        check(Label::Range { start: 0, stop: 0 }, "10Hz-1kHz");
        check(Label::Range { start: 4, stop: 5 }, "100kHz-25MHz");
    }
}
