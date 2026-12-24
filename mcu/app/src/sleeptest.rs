//! Sleep-current test (console `SLEEPTEST <delay s>`): after the delay the unit runs six 60 s
//! states alone (no USB needed) while the user reads an inline USB meter once per state. The
//! states write the FPGA sleep row 0xB9 (bit 0 holds the ADC clock pads low, bit 1 the DAC clock
//! pad low, 0 restores both):
//! 1/6 AWAKE (0), 2/6 ADC SLEEP (1), 3/6 AWAKE (0), 4/6 DAC SLEEP (2), 5/6 AWAKE (0), 6/6 BOTH
//! SLEEP (3). Pure sequence logic; the fw writes the row, shows the state line (`Tick` as text, on
//! the note line, ui::note::Note::show_text) and keeps the backlight, the shutdown timer and the
//! watchdog out of the way while `active`.

use core::fmt;

/// The sleep row (0xB9, caps::SLEEP).
pub const SLEEP_ROW: u8 = fpgamap::regs::addr::SLEEP;
/// Seconds per state.
pub const STATE_S: u32 = 60;
/// Longest delay accepted (s).
pub const MAX_DELAY_S: u32 = 600;
/// The state line text: 0 = waiting for the start, 1..=6 = the state, then the two end texts (`DONE`, `ABORTED`).
pub const LABELS: [&str; 9] = [
    "STARTS IN",
    "1/6 AWAKE",
    "2/6 ADC SLEEP",
    "3/6 AWAKE",
    "4/6 DAC SLEEP",
    "5/6 AWAKE",
    "6/6 BOTH SLEEP",
    "SLEEPTEST DONE",
    "SLEEPTEST ABORTED",
];
/// `LABELS` index of the end text after the sixth state.
pub const DONE: u8 = 7;
/// `LABELS` index of the end text of a test a key stopped.
pub const ABORTED: u8 = 8;
/// The row 0xB9 value of each of the six states.
pub const VALUES: [u16; 6] = [0, 1, 0, 2, 0, 3];

/// What one `tick` (or the `abort`) asks the fw to do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Tick {
    /// Write this to row 0xB9 now.
    pub write: Option<u16>,
    /// The state line changed (the seconds left or the step, or the test ended): show `LABELS[text]`.
    pub redraw: bool,
    /// The state line text (`LABELS` index; `DONE` / `ABORTED` = the test ended).
    pub text: u8,
    /// The whole seconds left of the step (0 with an end text: no seconds shown).
    pub left_s: u32,
}

impl Tick {
    /// The test ended (all states done, or a key aborted it).
    pub fn end(&self) -> bool {
        self.text >= DONE
    }
}

/// The state line: "2/6 ADC SLEEP 60s" with the seconds left, or the bare end text.
impl fmt::Display for Tick {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let label = LABELS[usize::from(self.text)];
        match self.left_s {
            0 => f.write_str(label),
            s => write!(f, "{label} {s}s"),
        }
    }
}

/// The state line: the label and the whole seconds left of the step.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Panel {
    pub label: &'static str,
    /// 0 = delay, 1..=6 = the state (LABELS index).
    pub step: u8,
    pub left_s: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct SleepTest {
    /// 0 = no test, 1 = waiting for the start, 2..=7 = the state (`LABELS` index + 1, `VALUES` index + 2).
    step: u8,
    /// When the step ends (ms, wrapping): a state ends 60 s after the planned end of the one before, the delay passes
    /// `delay_s` after the start and the first state runs from the moment the pass finds it passed.
    end_ms: u32,
    /// The last (step, seconds left) shown (a change = redraw): step << 16 | seconds.
    shown: u32,
}

impl Default for SleepTest {
    fn default() -> Self {
        Self::new()
    }
}

impl SleepTest {
    pub const fn new() -> Self {
        SleepTest { step: 0, end_ms: 0, shown: 0 }
    }

    /// A test is pending or running: the backlight stays on, no auto power-off, the state line shows.
    pub fn active(&self) -> bool {
        self.step != 0
    }

    /// Start with the delay (s, 0..=MAX_DELAY_S). False = refused (a test is already active or the delay is too long).
    pub fn start(&mut self, now_ms: u32, delay_s: u32) -> bool {
        if self.active() || delay_s > MAX_DELAY_S {
            return false;
        }
        (self.step, self.end_ms, self.shown) = (1, now_ms.wrapping_add(delay_s * 1000), 0);
        true
    }

    /// A key press aborts: write 0 to row 0xB9 (only a test that had started a state wrote the row, but 0 is harmless
    /// and keeps the rule simple) and the end text; the default Tick = nothing was active.
    pub fn abort(&mut self) -> Tick {
        if !self.active() {
            return Tick::default();
        }
        self.step = 0;
        Tick { write: Some(0), redraw: true, text: ABORTED, left_s: 0 }
    }

    /// Milliseconds left of the step (negative = passed; valid for spans well under 24 days).
    fn left_ms(&self, now_ms: u32) -> i32 {
        self.end_ms.wrapping_sub(now_ms) as i32
    }

    /// Whole seconds left of the step (rounded up: the last second shows 1, never 0 before the end).
    fn left_s(&self, now_ms: u32) -> u32 {
        (self.left_ms(now_ms).max(0) as u32).div_ceil(1000)
    }

    /// The state line now, None = idle.
    pub fn panel(&self, now_ms: u32) -> Option<Panel> {
        self.active().then(|| Panel {
            label: LABELS[usize::from(self.step) - 1],
            step: self.step - 1,
            left_s: self.left_s(now_ms),
        })
    }

    /// One main-loop pass at `now_ms` (any call rate; a pass that finds several boundaries passed moves one at a time).
    pub fn tick(&mut self, now_ms: u32) -> Tick {
        let mut out = Tick::default();
        if !self.active() {
            return out;
        }
        if self.left_ms(now_ms) <= 0 {
            // the next state begins when this one ends (no drift: from the planned end); the first one when the delay passed
            let from = if self.step == 1 { now_ms } else { self.end_ms };
            self.end_ms = from.wrapping_add(STATE_S * 1000);
            self.step += 1;
            if usize::from(self.step) > VALUES.len() + 1 {
                self.step = 0;
                return Tick { write: Some(0), redraw: true, text: DONE, left_s: 0 };
            }
            out.write = Some(VALUES[usize::from(self.step) - 2]);
        }
        out.left_s = self.left_s(now_ms);
        let key = u32::from(self.step) << 16 | out.left_s;
        if self.shown != key {
            (self.shown, out.redraw, out.text) = (key, true, self.step - 1);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sleeptest_line_with_seconds_or_bare_stays_until_key() {
        let mut n = ui::note::Note::new();
        let mut show = |text, left_s| {
            let tick = Tick { text, left_s, ..Tick::default() };
            n.show_text(0, format_args!("{tick}"));
            n
        };
        let mut n = show(2, 60);
        assert_eq!(n.text(), Some("2/6 ADC SLEEP 60s"));
        assert!(!n.expire(1_000_000), "the state line stays");
        let mut n = show(DONE, 0);
        assert_eq!(n.text(), Some("SLEEPTEST DONE"));
        assert!(n.clear());
    }

    /// Run from t=0 with the delay; collect every (time, written value) at 100 ms steps up to `until_ms`.
    fn run(delay_s: u32, until_ms: u32) -> (SleepTest, std::vec::Vec<(u32, u16)>, Option<u32>) {
        let mut t = SleepTest::new();
        assert!(t.start(0, delay_s));
        let (mut writes, mut done_at) = (std::vec::Vec::new(), None);
        let mut now = 0;
        while now <= until_ms {
            let k = t.tick(now);
            if let Some(v) = k.write {
                writes.push((now, v));
            }
            if k.end() {
                done_at = Some(now);
            }
            now += 100;
        }
        (t, writes, done_at)
    }

    #[test]
    fn six_states_in_order_with_60_s_each_after_the_delay() {
        let (t, w, done) = run(15, 15_000 + 360_000 + 1000);
        let want: std::vec::Vec<(u32, u16)> =
            [(15, 0), (75, 1), (135, 0), (195, 2), (255, 0), (315, 3), (375, 0)]
                .iter()
                .map(|&(s, v)| (s * 1000, v))
                .collect();
        assert_eq!(w, want);
        assert_eq!(done, Some(375_000));
        assert!(!t.active());
    }

    #[test]
    fn nothing_is_written_during_the_delay() {
        let (t, w, _) = run(15, 14_900);
        assert!(w.is_empty());
        assert!(t.active());
        assert_eq!(t.panel(14_900), Some(Panel { label: "STARTS IN", step: 0, left_s: 1 }));
    }

    #[test]
    fn panel_labels_and_seconds_left() {
        let mut t = SleepTest::new();
        t.start(1000, 0);
        t.tick(1000);
        assert_eq!(t.panel(1000), Some(Panel { label: "1/6 AWAKE", step: 1, left_s: 60 }));
        assert_eq!(t.panel(1001), Some(Panel { label: "1/6 AWAKE", step: 1, left_s: 60 }));
        assert_eq!(t.panel(31_000), Some(Panel { label: "1/6 AWAKE", step: 1, left_s: 30 }));
        assert_eq!(t.panel(60_999), Some(Panel { label: "1/6 AWAKE", step: 1, left_s: 1 }));
        t.tick(61_000);
        assert_eq!(t.panel(61_000), Some(Panel { label: "2/6 ADC SLEEP", step: 2, left_s: 60 }));
        assert_eq!(LABELS[4], "4/6 DAC SLEEP");
        assert_eq!(LABELS[6], "6/6 BOTH SLEEP");
    }

    #[test]
    fn redraw_once_per_second_change() {
        let mut t = SleepTest::new();
        t.start(0, 0);
        assert!(t.tick(0).redraw);
        assert!(!t.tick(500).redraw);
        assert!(t.tick(1001).redraw);
        assert!(!t.tick(1500).redraw);
    }

    #[test]
    fn abort_restores_zero_and_idles() {
        let mut t = SleepTest::new();
        t.start(0, 0);
        assert_eq!(t.tick(70_000).write, Some(0)); // first pass of the test
        let k = t.tick(130_000);
        assert_eq!(k.write, Some(1)); // late pass: state 2
        assert_eq!(t.abort().write, Some(0));
        assert!(!t.active());
        assert_eq!(t.tick(140_000), Tick::default());
        assert_eq!(t.panel(140_000), None);
        assert_eq!(t.abort(), Tick::default());
    }

    #[test]
    fn abort_in_the_delay_and_refused_second_start() {
        let mut t = SleepTest::new();
        assert!(t.start(0, 10));
        assert!(!t.start(0, 10));
        assert_eq!(t.abort().write, Some(0));
        assert!(!t.start(0, MAX_DELAY_S + 1));
        assert!(t.start(0, MAX_DELAY_S));
    }

    #[test]
    fn a_late_pass_keeps_the_schedule_without_drift() {
        let mut t = SleepTest::new();
        t.start(0, 0);
        t.tick(0);
        t.tick(60_900); // state 2 began (planned 60 000)
        assert_eq!(t.panel(61_100).map(|p| p.left_s), Some(59)); // counted from the planned start 60 000
        assert_eq!(t.tick(120_000).write, Some(0));
    }

    #[test]
    fn the_clock_wrapping_does_not_break_a_run() {
        let mut t = SleepTest::new();
        let start = u32::MAX - 30_000;
        t.start(start, 0);
        assert_eq!(t.tick(start).write, Some(0));
        assert_eq!(t.tick(start.wrapping_add(60_000)).write, Some(1));
    }
}
