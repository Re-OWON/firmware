//! DMM screen: a view of the `dmm::Session`, key -> chip plan mapping and drawing. The chip link
//! (USART, switch lines, plan timing) is the firmware's; this module only decides which `dmm::Plan`
//! a key needs and what the screen shows. Keys: F1 DCV <-> ACV, F2 DCA <-> ACA, F3 high <-> low
//! input, F4 Ohm -> Cont -> Diode -> Cap, Measure = RANGE step, Auto = AUTO range, Trigger = REL,
//! Run/Stop = local hold (the chip also gets its byte 1), Return = Min/Max/Average on / off,
//! Down = restart them (`dmm::Stats`, own feature).

use crate::main_screen::PowerShown;
use crate::menu::Key;
use crate::text::Text24;
use core::fmt::Write;
pub use dmm::text::{range_text, unit_text, value_text};
use dmm::{Func, Group, Input, Meter, Note, Plan, Reading, Session, Unit};

// The page drawing: a child module, so its symbols stay under `dmm_screen::` (fw memory.x cold block).
#[path = "fresh_look/dmm_page.rs"]
pub(crate) mod page;
pub use page::draw;

/// What a key or a chip event asks the firmware to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmmEvent {
    /// Not a DMM key (the fw handles it: Mode, Shot, ...) or refused without a change.
    Ignored,
    /// Only the screen changed.
    Redraw,
    /// Run this plan on the chip link (then redraw).
    Run(Plan),
}

/// A key on the DMM screen: the plan it needs (`DmmEvent::Run`), a redraw, or not a DMM key; writes the session's
/// note, hold and range goal the way the key press does.
pub fn key(d: &mut Session, key: Key) -> DmmEvent {
    if !d.chip_up() {
        // the scope-key note shows in every link state; every other key waits for the chip
        return if crate::note::scope_key_refused(key) {
            DmmEvent::Redraw
        } else {
            DmmEvent::Ignored
        };
    }
    // A key without a function here leaves the note line and a running SCPI range goal alone.
    if !matches!(
        key,
        Key::F1
            | Key::F2
            | Key::F3
            | Key::F4
            | Key::Measure
            | Key::Auto
            | Key::Trigger
            | Key::Return
            | Key::Down
            | Key::RunStop
    ) && !crate::note::scope_key_refused(key)
    {
        return DmmEvent::Ignored;
    }
    d.key_pressed(); // clears the note line and ends an SCPI range goal
    let cur = d.state();
    let fkey = match key {
        Key::F1 => Some(1),
        Key::F2 => Some(2),
        Key::F3 => Some(3),
        Key::F4 => Some(4),
        _ => None,
    };
    if let Some(n) = fkey {
        // F keys clear the local hold and send no byte 1; REL is the chip's (frame b7 bit 6).
        d.set_hold(false);
        return match dmm::fkey_target(n, cur) {
            Some(t) => DmmEvent::Run(dmm::plan_to(cur, t)),
            None => DmmEvent::Redraw,
        };
    }
    match key {
        Key::Measure => run_or(d, dmm::range_plan(cur), Note::NoRangeSteps),
        Key::Auto => DmmEvent::Run(dmm::auto_plan()),
        Key::Trigger => run_or(d, dmm::rel_plan(cur, d.hold()), Note::RelRefused),
        Key::Return => {
            d.stats_toggle();
            DmmEvent::Redraw
        }
        Key::Down => {
            if d.stats().on {
                d.stats_reset();
            } else {
                d.set_note(Note::StatsOff);
            }
            DmmEvent::Redraw
        }
        Key::RunStop => {
            // a hold with nothing held has no use: refuse it (releasing a hold is always allowed)
            if !d.hold() && d.shown().is_none() {
                d.set_note(Note::NoReadingToHold);
                return DmmEvent::Redraw;
            }
            // the hold is local (no chip key: byte 1 only toggles frame bit b7.5)
            d.set_hold(!d.hold());
            DmmEvent::Redraw
        }
        // scope keys: the fw shows the note line text
        _ => DmmEvent::Redraw,
    }
}

fn run_or(d: &mut Session, p: Option<Plan>, note: Note) -> DmmEvent {
    match p {
        Some(p) => DmmEvent::Run(p),
        None => {
            d.set_note(note);
            DmmEvent::Redraw
        }
    }
}

/// The text of the note line, "" for none (our wording; the start failure is also the meter text).
pub fn note_text(note: Option<Note>) -> &'static str {
    match note {
        None => "",
        Some(Note::StartFailed) => page::METER_FAILED,
        Some(Note::RangeNotReached) => "Range not reached",
        Some(Note::NoRangeSteps) => "No range steps on this input",
        Some(Note::RelRefused) => "REL: not on AC or while held",
        Some(Note::StatsOff) => "Min/Max/Avg is off (Return)",
        Some(Note::NoReadingToHold) => "No reading to hold",
        Some(Note::Logging) => "Logging",
        Some(Note::Stopping) => "Stopping",
        Some(Note::NoLogHere) => "No log here",
        Some(Note::File(r)) => crate::note::Message::nameless_file_text(r),
    }
}

/// Function name of the top bar.
pub fn func_name(func: Func, input: Option<Input>) -> &'static str {
    match (func, input) {
        (Func::Dcv, Some(Input::MilliV)) => "DC mV",
        (Func::Acv, Some(Input::MilliV)) => "AC mV",
        (Func::Dcv, _) => "DC V",
        (Func::Acv, _) => "AC V",
        (Func::Dca, Some(Input::MilliA)) => "DC mA",
        (Func::Aca, Some(Input::MilliA)) => "AC mA",
        (Func::Dca, Some(Input::MicroA)) => "DC uA",
        (Func::Aca, Some(Input::MicroA)) => "AC uA",
        (Func::Dca, _) => "DC A",
        (Func::Aca, _) => "AC A",
        (Func::Ohm, _) => "Resistance",
        (Func::Cont, _) => "Continuity",
        (Func::Diode, _) => "Diode",
        (Func::Cap, _) => "Capacitance",
    }
}

/// What the DMM screen shows: built by `view` from the session, read by `draw`. Equal views draw the same
/// picture (the firmware redraws when the view changes).
#[derive(Clone, Copy, PartialEq)]
pub struct DmmView {
    meter: Meter,
    /// The function a page without a reading still names (`Session::last_function`).
    last_function: Option<Reading>,
    hold: bool,
    /// REL marker (manual screen item 12): `Session::rel_active`.
    rel: bool,
    /// Min / Max / Average (None = the statistics are off, Some(None) = no reading yet): the view keeps the
    /// values only (the whole `Stats` would grow every screen frame of the firmware).
    stats: Option<Option<StatsShown>>,
    note: Option<Note>,
    boxes: [(&'static str, &'static str, bool); 4],
    /// The top bar's power symbol .
    power: PowerShown,
}

impl DmmView {
    /// The view with the power symbol `p` (screen::draw: `Screen::power`).
    pub fn with_power(self, p: PowerShown) -> Self {
        DmmView { power: p, ..self }
    }
}

/// The statistics values as `Stats::values` gives them, with the unit and the decimals they are in.
#[derive(Clone, Copy, PartialEq)]
struct StatsShown {
    values: (i32, i32, i32),
    unit: Unit,
    exp: u8,
}

/// The statistics of `d` as the view keeps them (None before the first reading).
fn stats_shown(s: &dmm::Stats) -> Option<StatsShown> {
    Some(StatsShown { values: s.values()?, unit: s.unit(), exp: s.exp() })
}

/// The DMM screen's view of the session `d`.
pub fn view(d: &Session) -> DmmView {
    DmmView {
        meter: d.meter(),
        last_function: d.last_function(),
        hold: d.hold(),
        rel: d.rel_active(),
        stats: d.stats().on.then(|| stats_shown(d.stats())),
        note: d.note(),
        boxes: soft_key_labels(d),
        power: PowerShown::default(),
    }
}

/// The Min / Max / Average texts of the view (None: the statistics are off): "Min 1.234 V" in the
/// unit and with the decimals the values were measured in (`Stats::unit`, `Stats::exp`: an
/// overload frame or a frame without a function changes neither); "Min ----" before the first
/// reading.
pub fn stats_texts(d: &DmmView) -> Option<[Text24; 3]> {
    let v = d.stats?;
    let (exp, unit) = v.map_or((dmm::stats::KEY_EXP, Unit::None), |v| (v.exp, v.unit));
    let one = |label: &str, k: Option<i32>| {
        let mut t = Text24::new();
        let _ = t.write_str(label);
        match k {
            Some(k) => {
                let (neg, a) = dmm::stats::at_exp(k, exp);
                let _ = crate::text::fixed(&mut t, neg, u64::from(a), u32::from(exp));
                if unit != Unit::None {
                    let _ = t.write_char(' ');
                    let _ = t.write_str(unit.text());
                }
            }
            None => {
                let _ = t.write_str("----");
            }
        }
        t
    };
    let k = |i: usize| v.map(|v| [v.values.0, v.values.1, v.values.2][i]);
    Some([one("Min ", k(0)), one("Max ", k(1)), one("Avg ", k(2))])
}

/// Soft-key boxes (title, label, highlighted) for the chip state.
pub fn soft_key_labels(d: &Session) -> [(&'static str, &'static str, bool); 4] {
    let st = d.state();
    let group = st.map(|s| s.func.group());
    let low = st.map(|s| s.input.is_low()).unwrap_or(false);
    let micro = st.map(|s| s.input == Input::MicroA).unwrap_or(false);
    let ac = st.map(|s| s.func.is_ac()).unwrap_or(false);
    let res = match st.map(|s| s.func) {
        Some(Func::Cont) => "Cont",
        Some(Func::Diode) => "Diode",
        Some(Func::Cap) => "Cap",
        _ => page::OHM,
    };
    // F3 acts only in voltage / current (dmm::fkey_target): no input label in the Ohm / cap group (seen on the device)
    let input = match group {
        Some(Group::Curr) => {
            if micro {
                "uA"
            } else if low {
                "mA"
            } else {
                "A"
            }
        }
        Some(Group::Volt) => {
            if low {
                "mV"
            } else {
                "V"
            }
        }
        _ => "-",
    };
    [
        (
            "Volt",
            if ac && group == Some(Group::Volt) { "AC" } else { "DC" },
            group == Some(Group::Volt),
        ),
        (
            "Amp",
            if ac && group == Some(Group::Curr) { "AC" } else { "DC" },
            group == Some(Group::Curr),
        ),
        ("Input", input, false),
        ("R/C", res, matches!(group, Some(Group::Res) | Some(Group::Cap))),
    ]
}
