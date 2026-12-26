//! Measure > Bode page 2 Export: the points of the finished (or stopped) sweep as BODE.CSV in the
//! drive root: the header line `Frequency_Hz,Gain_dB`, then one line per point (Hz with 3 decimals,
//! gain with 3 decimals, CRLF ended).
//!
//! Every point line is exactly `SHORT_ROW` bytes (right-padded with spaces before the CRLF, so a
//! reader's number parse trims them):
//! the file length is known before the first cluster (`Source::len`); the header line has no
//! padding. The gains are
//! read from the Trend ring (hold::Hold::trend_points, oldest first; point k is the word k x
//! `Sweep::cols`, every point fills that many columns) at each cluster, 0 B of copy. A gap point
//! (bode::GAP: no tone found) is a line with an empty gain field; every measured gain is written,
//! also one outside the plot's range. A new Go during the export (the ring is rewritten), a
//! released plot, or `crate::SAVE_DEADLINE_MS` ends the save early (file removed, note).
use crate::export::{Export, Layout, Line, MAX_ROW, Pad, Rows, SHORT_ROW, step};
use crate::{FileResult, Lend, Outcome};
use core::fmt::Write;
use scope_core::bode::{GAP, Sweep};
use scope_core::hold::Hold;
use scope_core::text::rounded;

pub const NAME: &str = "BODE.CSV";
const HEADER: &str = "Frequency_Hz,Gain_dB";

/// The export: its head is the points exported (Sweep::done_points at the request).
pub type BodeCsvIo = Export<u16>;

impl Default for BodeCsvIo {
    fn default() -> Self {
        Self::new()
    }
}

/// The line of point `k`: `milli` = its frequency (mHz), `mdb` = its ring value (None = no point
/// in the ring). Hz right-aligned in 8 digits with 3 decimals, the gain in 9 bytes: `   -0.500`,
/// ` -120.250`; empty for GAP.
fn point_line(out: &mut [u8; MAX_ROW], milli: u64, mdb: Option<i32>) -> usize {
    let mut l = Line::new(SHORT_ROW);
    let fits = (|| {
        rounded(&mut l, milli as i64, 3, 3)?;
        l.align_right(0, 12);
        l.write_str(",")?;
        if let Some(v) = mdb.filter(|&v| v != GAP) {
            rounded(&mut l, i64::from(v), 3, 3)?;
            l.align_right(13, 9);
        }
        Ok::<(), core::fmt::Error>(())
    })();
    // a row that does not fit is cut by `finish` (CRLF kept); no sweep point has such a value
    debug_assert!(fits.is_ok(), "Bode row does not fit");
    l.finish(Pad::Right, out)
}

impl BodeCsvIo {
    pub const fn new() -> Self {
        Export::with_head(NAME, 0)
    }

    /// Start the export of the sweep's plot. The outcome at once when it cannot start: "Busy" (an
    /// export runs), "No data" (no finished or stopped sweep whose plot the Trend ring still
    /// holds).
    pub fn request(&mut self, sweep: &Sweep, hold: &Hold, ms: u32) -> Option<Outcome> {
        let rows = sweep.done_points();
        let refuse = if !self.idle() {
            Some(FileResult::Busy)
        } else if rows == 0 || !hold.trend_owner() {
            Some(FileResult::NoData)
        } else {
            self.head = rows;
            None
        };
        self.start(ms, refuse)
    }

    /// One pass: the early-end checks (a new Go rewrites the ring, a released plot), then one
    /// skeleton step. Some = the export ended.
    pub fn poll<D: Lend>(
        &mut self,
        drive: &mut D,
        hold: &Hold,
        sweep: &Sweep,
        ms: u32,
    ) -> Option<Outcome> {
        if self.idle() {
            return None;
        }
        let end = self.overdue(ms).or_else(|| {
            (self.save.holds() && (sweep.done_points() != self.head || !hold.trend_owner()))
                .then_some(FileResult::NoData)
        });
        // the gains are read from the Trend ring at each cluster, 0 B of copy
        let cols = sweep.cols() as usize;
        let line = &mut |r: usize, dst: &mut [u8; MAX_ROW]| {
            if r == 0 {
                let mut l = Line::new(SHORT_ROW);
                let _ = l.write_str(HEADER);
                l.finish(Pad::None, dst)
            } else {
                let k = r - 1;
                point_line(
                    dst,
                    sweep.freq_uhz_at(k as u16) / 1000,
                    hold.trend_points().nth(k * cols),
                )
            }
        };
        let layout = Layout { row: SHORT_ROW, lines: 1 + self.head as usize, heads: &[0] };
        let mut text = Rows { layout, line };
        step(&mut self.save, drive, ms, end, &mut text)
    }
}
