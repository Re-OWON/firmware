//! DMM screen (the stock DMM reference 'Stock UX' + contract rows C1-C10): a view of the `dmm::Session`, key -> chip plan
//! mapping and drawing. The chip link (USART, switch lines, plan timing) is the firmware's; this module only decides
//! which `dmm::Plan` a key needs and what the screen shows. Own look (not an exact stock copy), stock functions:
//! F1 DCV <-> ACV, F2 DCA <-> ACA, F3 high <-> low input, F4 Ohm -> Cont -> Diode -> Cap, Measure = RANGE step,
//! Auto = AUTO range, Trigger = REL, Run/Stop = local hold (the chip also gets its byte 1, C9), Return = Min/Max/Average
//! on / off, Down = restart them (`dmm::Stats`, own feature).

use crate::text::Text24;
use crate::main_screen::PowerShown;
use crate::menu::Key;
use core::fmt::Write;
use dmm::{Func, Group, Input, Meter, Plan, Reading, Session, Variant};

// The page drawing of one look (one cfg line each): default = fresh, `ui-stock` = today's look. A child
// module, so its symbols stay under `dmm_screen::` (fw memory.x cold block, hot_calls.py ALLOW).
#[cfg(feature = "ui-stock")] #[path = "stock_look/dmm_page.rs"] pub(crate) mod page;
#[cfg(not(feature = "ui-stock"))] #[path = "fresh_look/dmm_page.rs"] pub(crate) mod page;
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
        return if crate::note::scope_key_refused(key) { DmmEvent::Redraw } else { DmmEvent::Ignored };
    }
    d.note = "";
    d.range_goal = None; // a key ends an SCPI range goal
    let cur = d.state();
    let fkey = match key {
        Key::F1 => Some(1),
        Key::F2 => Some(2),
        Key::F3 => Some(3),
        Key::F4 => Some(4),
        _ => None,
    };
    if let Some(n) = fkey {
        // Stock F keys clear the local hold and send no byte 1 (the stock DMM reference 'Stock UX'); REL is the chip's (frame b7 bit 6).
        d.set_hold(false);
        return match dmm::fkey_target(n, cur) {
            Some(t) => DmmEvent::Run(dmm::plan_to(cur, t)),
            None => DmmEvent::Redraw,
        };
    }
    match key {
        Key::Measure => run_or(d, dmm::range_plan(cur), "No range steps on this input"),
        Key::Auto => DmmEvent::Run(dmm::auto_plan()),
        Key::Trigger => {
            run_or(d, dmm::rel_plan(cur, d.hold), "REL: DC and resistance only, not held")
        }
        Key::Return => {
            d.stats.toggle();
            DmmEvent::Redraw
        }
        Key::Down => {
            if d.stats.on {
                d.stats.reset();
            } else {
                d.note = "Min/Max/Avg is off (Return)"; // HYPOTHESIS: wording is ours
            }
            DmmEvent::Redraw
        }
        Key::RunStop => {
            // a hold with nothing held has no use: refuse it (releasing a hold is always allowed)
            if !d.hold && d.shown().is_none() {
                d.note = "No reading to hold"; // HYPOTHESIS: wording is ours
                return DmmEvent::Redraw;
            }
            // the hold is local (no chip key: byte 1 only toggles frame bit b7.5)
            d.set_hold(!d.hold);
            DmmEvent::Redraw
        }
        // scope keys: the fw shows the note line text
        k if crate::note::scope_key_refused(k) => DmmEvent::Redraw,
        _ => DmmEvent::Ignored,
    }
}

fn run_or(d: &mut Session, p: Option<Plan>, note: &'static str) -> DmmEvent {
    match p {
        Some(p) => DmmEvent::Run(p),
        None => {
            d.note = note;
            DmmEvent::Redraw
        }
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

/// Value text: sign, count with `exp` decimals; "OL" on overload (C10).
pub fn value_text(r: &Reading, v: Variant) -> Text24 {
    let mut t = Text24::new();
    if r.overload(v) {
        let _ = t.write_str("OL");
        return t;
    }
    let _ = crate::text::fixed(&mut t, r.negative, u64::from(r.count), u32::from(r.exp));
    t
}

/// `s` with the look's ohm text (`page::OHM`) for the chip's "Ω": the fresh faces draw the Ω glyph, the stock fonts
/// are ASCII and keep "Ohm".
fn push_unit_text(t: &mut Text24, s: &str) {
    for c in s.chars() {
        let _ = if c == 'Ω' { t.write_str(page::OHM) } else { t.write_char(c) };
    }
}

/// Unit text of a reading ("" for no unit).
pub fn unit_text(r: &Reading) -> Text24 {
    let mut t = Text24::new();
    if r.unit != dmm::Unit::None {
        push_unit_text(&mut t, r.unit.text());
    }
    t
}

/// Range text: "Auto 20V" / "Manual 20V".
pub fn range_text(r: &Reading, v: Variant) -> Text24 {
    let mut t = Text24::new();
    let _ = t.write_str(if r.auto { "Auto " } else { "Manual " });
    if let Some(func) = r.func {
        push_unit_text(&mut t, dmm::range_name(func, r.range_index(v), v));
    }
    t
}

/// What the DMM screen shows (R3): built by `view` from the session, read by `draw`. Equal views draw the same
/// picture (the firmware redraws when the view changes).
#[derive(Clone, Copy, PartialEq)]
pub struct DmmView {
    meter: Meter,
    /// The reading on show (the held one while the display hold is on).
    reading: Option<Reading>,
    /// The function a page without a reading still names (`Session::last_function`).
    #[cfg_attr(feature = "ui-stock", allow(dead_code))]
    last_function: Option<Reading>,
    variant: Variant,
    hold: bool,
    /// REL marker (manual screen item 12): `Session::rel_active`.
    rel: bool,
    /// Min / Max / Average as `Stats::values` (None = the statistics are off, Some(None) = no reading yet): the view keeps the
    /// values only (the whole `Stats` would grow every screen frame of the firmware).
    stats: Option<Option<(i32, i32, i32)>>,
    note: &'static str,
    boxes: [(&'static str, &'static str, bool); 4],
    /// The top bar's power symbol (fresh look; the stock DMM page draws none).
    #[cfg_attr(feature = "ui-stock", allow(dead_code))]
    power: PowerShown,
}

impl DmmView {
    /// The view with the power symbol `p` (screen::draw: `Screen::power`).
    pub fn with_power(self, p: PowerShown) -> Self {
        DmmView { power: p, ..self }
    }
}

/// The DMM screen's view of the session `d`.
pub fn view(d: &Session) -> DmmView {
    DmmView { meter: d.meter(), reading: d.shown(), last_function: d.last_function(), variant: d.variant, hold: d.hold, rel: d.rel_active(), stats: d.stats.on.then(|| d.stats.values()), note: d.note, boxes: soft_key_labels(d), power: PowerShown::default() }
}

/// The Min / Max / Average texts of the view (None: the statistics are off): "Min 1.234 V" with the decimals and the unit
/// of the reading on show; "Min ----" before the first reading. A statistics value follows the quantity of the
/// readings, so the reading's unit is the unit of the values.
pub fn stats_texts(d: &DmmView) -> Option<[Text24; 3]> {
    let v = d.stats?;
    let exp = d.reading.map_or(dmm::stats::KEY_EXP, |r| r.exp);
    let unit = d.reading.map(|r| unit_text(&r));
    let one = |label: &str, k: Option<i32>| {
        let mut t = Text24::new();
        let _ = t.write_str(label);
        match k {
            Some(k) => {
                let (neg, a) = dmm::stats::at_exp(k, exp);
                let _ = crate::text::fixed(&mut t, neg, a, u32::from(exp));
                if let Some(u) = unit.as_ref().filter(|u| !u.as_str().is_empty()) {
                    let _ = t.write_char(' ');
                    let _ = t.write_str(u.as_str());
                }
            }
            None => {
                let _ = t.write_str("----");
            }
        }
        t
    };
    Some([one("Min ", v.map(|v| v.0)), one("Max ", v.map(|v| v.1)), one("Avg ", v.map(|v| v.2))])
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
        Some(Group::Curr) => if micro { "uA" } else if low { "mA" } else { "A" },
        Some(Group::Volt) => if low { "mV" } else { "V" },
        _ => "-",
    };
    [
        ("Volt", if ac && group == Some(Group::Volt) { "AC" } else { "DC" }, group == Some(Group::Volt)),
        ("Amp", if ac && group == Some(Group::Curr) { "AC" } else { "DC" }, group == Some(Group::Curr)),
        ("Input", input, false),
        ("R/C", res, matches!(group, Some(Group::Res) | Some(Group::Cap))),
    ]
}

