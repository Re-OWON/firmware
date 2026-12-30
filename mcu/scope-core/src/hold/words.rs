//! The Hold words of a lane: the displayed view of a word, the Mask band and one drawn lane fed
//! into its words.
use super::*;
use crate::fft_view::BELOW;

/// The displayed span of a word in the view of `mode` (not Normal).
pub(super) fn view(mode: HoldMode, w: u32) -> Span {
    match mode {
        HoldMode::Average => {
            let (top, bottom) = avg_word(w);
            if top < bottom {
                return EMPTY;
            }
            Span { top: avg_row(top), bottom: avg_row(bottom) }
        }
        HoldMode::Persist => {
            let (newer, older) = gens_word(w);
            union(newer, older)
        }
        _ => gens_word(w).0,
    }
}

/// The Mask band of one lane: its frame's spans in the newer half, widened (`widen`).
pub(super) fn take_band(words: &mut [u32; SPAN_COLS], lane: &[Span; SPAN_COLS]) {
    for (w, s) in words.iter_mut().zip(lane.iter()) {
        *w = gens_pack(*s, EMPTY);
    }
    widen(words);
}

/// A drawn span of `lane` outside its band column (`widen` words).
pub(super) fn lane_fails(band: &[u32; SPAN_COLS], lane: &[Span; SPAN_COLS]) -> bool {
    band.iter().zip(lane.iter()).any(|(&w, s)| {
        let b = gens_word(w).0;
        !s.is_empty() && (b.is_empty() || s.top > b.top || s.bottom < b.bottom)
    })
}

/// One drawn lane into its words. Average: an undrawn average starts from the input. An undrawn
/// input column clears the column, but in a `spectrum` it is a level below the range: the average
/// goes on towards it and is undrawn as soon as its top is below the range. Envelope / Persist:
/// the input joins the newer generation.
pub(super) fn feed_lane(
    mode: HoldMode,
    words: &mut [u32; SPAN_COLS],
    lane: &[Span; SPAN_COLS],
    spectrum: bool,
) {
    // as the average reads it: undrawn too, its top is below its bottom
    let below = Span { top: BELOW, bottom: Y_BOTTOM as i8 };
    for (w, &s) in words.iter_mut().zip(lane.iter()) {
        *w = match mode {
            HoldMode::Average => {
                let s = if spectrum && s.is_empty() { below } else { s };
                let (top, bottom) = avg_word(*w);
                if top < bottom || s == EMPTY {
                    avg_pack(
                        i16::from(s.top) << AVG_UNIT_SHIFT,
                        i16::from(s.bottom) << AVG_UNIT_SHIFT,
                    )
                } else {
                    avg_pack(avg_step(top, s.top), avg_step(bottom, s.bottom))
                }
            }
            _ => {
                let (newer, older) = gens_word(*w);
                gens_pack(union(newer, s), older)
            }
        };
    }
}
