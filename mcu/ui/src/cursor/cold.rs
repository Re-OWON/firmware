//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Cursors {
    /// An arrow key the menu ignored, for the press (`repeat` 0) or an auto-repeat of a held key
    /// (true = a line moved, redraw): one press = one pixel, a held key steps
    /// `scope_core::focus::step_mult(repeat)` pixels (8 div held take about 2.5 s). A step that
    /// would leave the range stops at the range end (AB: at the end of the first line to arrive,
    /// the distance kept).
    pub fn key_repeat(&mut self, kind: Kind, active: Active, key: Key, repeat: u16) -> bool {
        let (pos, lo, hi, dir) = match (kind, key) {
            (Kind::Volt(_) | Kind::VoltAcross, Key::Up) => (&mut self.rows, ROW_MIN, ROW_MAX, -1),
            (Kind::Volt(_) | Kind::VoltAcross, Key::Down) => (&mut self.rows, ROW_MIN, ROW_MAX, 1),
            (Kind::Time | Kind::Freq, Key::Left) => (&mut self.cols, COL_MIN, COL_MAX, -1),
            (Kind::Time | Kind::Freq, Key::Right) => (&mut self.cols, COL_MIN, COL_MAX, 1),
            _ => return false,
        };
        let which = active.lines();
        // Room to the range end in the key's direction, over all moved lines (AB keeps the
        // distance).
        let room = which
            .iter()
            .map(|&i| if dir < 0 { pos[i] - lo } else { hi - pos[i] })
            .min()
            .unwrap_or(0);
        let step = scope_core::focus::step_mult(repeat).min(room);
        if step <= 0 {
            return false;
        }
        for &i in which {
            pos[i] += dir * step;
        }
        true
    }

    /// The peak search of the lines on the spectrum: the active line to the next weaker or stronger
    /// of `peaks` from the one it reads, from a line on no peak to the strongest
    /// (`ScaledPeaks::column_from`). AB: both lines move by the step of A, each stopped at the
    /// range end. true = there is such a peak.
    pub fn next_peak(&mut self, active: Active, step: PeakStep, peaks: &ScaledPeaks) -> bool {
        let [a, b] = self.cols;
        let from = if active.has(0) { a } else { b };
        let Some(to) = peaks.column_from((from - COL_MIN) as usize, step) else { return false };
        let step = COL_MIN + to as i32 - from;
        for &i in active.lines() {
            self.cols[i] = (self.cols[i] + step).clamp(COL_MIN, COL_MAX);
        }
        true
    }

    /// Up+Down in the Cursor focus: the active line(s) to the centre of the trace area (voltage
    /// lines: the centre row, upright lines: the centre column; both lines of AB land on
    /// it). true = a line moved.
    #[inline(never)] // never a part of a hot caller
    pub fn centre(&mut self, kind: Kind, active: Active) -> bool {
        let (pos, to) = match kind {
            Kind::Volt(_) | Kind::VoltAcross => (&mut self.rows, ROW_CENTRE),
            Kind::Time | Kind::Freq => (&mut self.cols, COL_CENTRE),
            Kind::None => return false,
        };
        let was = *pos;
        for (i, p) in pos.iter_mut().enumerate() {
            if active.has(i) {
                *p = to;
            }
        }
        *pos != was
    }
}
