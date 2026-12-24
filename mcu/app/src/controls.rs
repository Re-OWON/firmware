//! Menu choices and panel keys -> the acquisition Setup. Host model: the fw translates its menu
//! values and arrow keys into these types, applies them to its Setup and restarts the acquisition
//! when they report a change.
//!
//! Key use (the HDS300 has no knobs): channel selected (its menu open, or the last channel menu
//! opened while another / no menu is open): Up/Down = vertical position, Left/Right = V/div; HOR
//! menu open: Up/Down = timebase, Left/Right = horizontal (trigger) position (STEP_PX columns of
//! the current timebase per press; kept in time across timebase changes, re-clamped to the record
//! after every change: window::Window::h_range_ps; Hor Center = 0); Trigger menu open: Up/Down =
//! trigger level, Left/Right = horizontal position as in the HOR focus, Up+Down = Trigger Center.
//! Held Up/Down (channel position, trigger level) accelerate with `step_mult(repeat)` (x1 / x5 /
//! x25). Up and Right = the larger value (higher position / level, larger V/div, slower timebase,
//! larger :HORizontal:OFFSet?); a press moves 5 px (0.2 div).
//! HYPOTHESIS: a larger :HORizontal:OFFSet? = trigger point further right; a look at the screen
//! with a known trigger offset would show it wrong.
use crate::command::FftView;
use fpgamap::acq::{TIMEBASES, tb_ns};
use fpgamap::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use fpgamap::fft::{self, Fft, MenuItem, MenuOptions};
/// The menu-side key model this policy builds on (fpgamap::focus; ui uses it below this crate).
pub use fpgamap::focus::*;
use fpgamap::measure::Update;
use fpgamap::num::{div_i128, div_round_i128};
use fpgamap::start::Setup;
use fpgamap::window::{COLS, DIVS, FS, Window};
use ui::menu::{Act, Key, Menu, UserSettings};

/// Pixels per press of a position / level key (0.2 div; see the module text).
pub const STEP_PX: i32 = 5;
/// The trigger level stays on screen: |reference + level| <= 4 divisions (the screen is 8 divisions tall).
pub const LEVEL_SPAN_PX: i32 = 4 * PX_PER_DIV;

/// Running trigger means per channel in ADC codes (FPGA TRIG_MEAN_CH1 / _CH2, one code = one pixel), read by the fw.
pub type Means = [i32; 2];
/// No mean read yet (DC trigger coupling does not use it).
pub const NO_MEANS: Means = [0, 0];

/// Screen row (pixels above the centre) the trigger level counts from: DC = the source channel's
/// GND marker (position), AC = the source's running mean, since the FPGA threshold is mean + level
/// (trigger block).
pub fn level_ref(s: &Setup, means: Means) -> i32 {
    let src = s.trig_channel();
    if s.trig_ac { means[src] } else { s.ch[src].pos }
}

/// Puts the menu choices into `s`; true = `s` changed (restart the acquisition). With the FFT view on the record depth is
/// the FFT size (`fft_depth`); the menu's depth comes back when the view is off.
pub fn apply_menu(s: &mut Setup, m: &MenuChoices, means: Means) -> bool {
    let was = *s;
    fpgamap::user::put_choices(s, m);
    clamp_ranges(s, means);
    *s != was
}

/// Keeps the horizontal position inside what the record holds at the current timebase / depth / channels, and the
/// trigger level on screen from its reference (AC: the running mean, which also keeps mean + level inside
/// the FPGA's 8-bit threshold sum while the mean holds).
// Cold (setting change / SCPI / test path): placed by fw/memory.x in the slow region, kept out of the fast-flash hot patterns (see fw/memory.x).
pub fn clamp_ranges(s: &mut Setup, means: Means) {
    let (lo, hi) = Window::h_range_ps(&s.acq());
    s.h_pos_ps = s.h_pos_ps.clamp(lo, hi);
    let r = level_ref(s, means);
    s.trig_level_px = s.trig_level_px.clamp(-LEVEL_SPAN_PX - r, LEVEL_SPAN_PX - r);
}

/// Menu Hor Center (manual p13): the trigger back to the screen centre; true = `s` changed.
pub fn hor_centre(s: &mut Setup) -> bool {
    let was = s.h_pos_ps;
    s.h_pos_ps = 0;
    s.h_pos_ps != was
}

/// Trigger center (HDS300 manual Trigger 'Trigger center: the trigger position is set in the middle of the waveform'): the
/// trigger level to the middle of the source's record extremes (`min`, `max` in codes = px above the screen centre,
/// stats WIN_MIN / WIN_MAX), counted from the level reference (DC: GND marker, AC: running mean); true = `s` changed.
// Cold (key path): placed by fw/memory.x in the slow region, kept out of the fast-flash hot patterns (see fw/memory.x).
pub fn trig_centre(s: &mut Setup, min: i32, max: i32, means: Means) -> bool {
    let was = s.trig_level_px;
    let mid = div_round_i128(i128::from(min) + i128::from(max), 2) as i32;
    s.trig_level_px = mid - level_ref(s, means);
    clamp_ranges(s, means);
    s.trig_level_px != was
}

/// What the Up+Down chord in the Trigger focus did: the level centred now (`Centred`, true = it changed), or no
/// record of the source yet and the acquisition runs (`Wait`: a level step just restarted it, the next record centres:
/// the caller's pending flag), or the source is off / nothing runs (`NoSignal`: the red note).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CentreChord {
    Centred(bool),
    Wait,
    NoSignal,
}

/// The Trigger Center chord: `extremes` = (min, max) of the source's last record (None = none yet), `live` = the source
/// is on and an acquisition runs. The caller owns the fw's "centre on the next record" flag: set exactly by `Wait`.
// Cold (key path): placed by fw/memory.x in the slow region, kept out of the fast-flash hot patterns (see fw/memory.x).
pub fn centre_chord(
    s: &mut Setup,
    extremes: Option<(i32, i32)>,
    live: bool,
    means: Means,
) -> CentreChord {
    match extremes {
        Some((min, max)) => CentreChord::Centred(trig_centre(s, min, max, means)),
        None if live => CentreChord::Wait,
        None => CentreChord::NoSignal,
    }
}

/// The fixed part of how long a pending Trigger Center chord waits for a record of the source.
pub const CENTRE_WAIT_MS: u32 = 1000;

/// How long the chord waits in all: `CENTRE_WAIT_MS` plus two records of the Setup's acquisition (the level step
/// restarted it: the trigger event, then the record itself; a record is ~13.1 div x timebase), at most `READY_MAX_MS`
/// (a flat 1000 ms gave "No signal" before the first record at 100 ms/div and slower).
#[inline(never)] // stays its own cold symbol (memory.x cold block) at opt-level z
pub fn centre_wait_ms(s: &Setup) -> u32 {
    (u64::from(CENTRE_WAIT_MS) + 2 * s.acq().record_ms()).min(u64::from(fpgamap::acq::READY_MAX_MS))
        as u32
}

/// A console / SCPI action seen by a pending Trigger Center chord (`centre_pending_after_remote`; the key path clears the
/// pending state on every key, main.rs `menu_key`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RemoteEvent {
    /// A stop (`:STOP`, held acquisition): no new record comes, the chord must not give up later with a note.
    Stop,
    /// A setup change (SCPI setup / menu values, console FFT view): the record the chord waited for is gone.
    SetupChange,
    /// A resume (`:RUN`): the chord keeps waiting for its record.
    Run,
}

/// Pending state of a Trigger Center chord after a console / SCPI action: a stop or a setup change
/// clears it WITHOUT a note (the "No signal" note belongs to the chord the user keyed, and appeared 3 s after a stop the
/// user never saw it for); a resume leaves it. The key path is not changed.
pub const fn centre_pending_after_remote(pending: bool, event: RemoteEvent) -> bool {
    match event {
        RemoteEvent::Stop | RemoteEvent::SetupChange => false,
        RemoteEvent::Run => pending,
    }
}

/// What the main loop's tick found for a pending Trigger Center chord (`centre_pending_tick`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CentreTick {
    /// Still waiting for the record (deadline not reached).
    Idle,
    /// The record arrived: the level centred (true = `s` changed), the caller clears the flag.
    Centred(bool),
    /// No record of the source before the chord's deadline (`centre_wait_ms`): the red "No signal" note, the caller clears the flag.
    NoSignal,
}

/// Main-loop tick of a pending Trigger Center chord (the caller owns the flag and keeps it set exactly for `Idle`;
/// the fw calls this only while it is set): `deadline_ms` = the chord's time + `centre_wait_ms`, `now_ms` = now
/// (wrapping u32 ms). A record at hand centres even past the deadline; with none at or after the
/// deadline the chord gives up (`NoSignal`).
pub fn centre_pending_tick(
    s: &mut Setup,
    extremes: Option<(i32, i32)>,
    deadline_ms: u32,
    now_ms: u32,
    means: Means,
) -> CentreTick {
    match extremes {
        Some((min, max)) => CentreTick::Centred(trig_centre(s, min, max, means)),
        None if now_ms.wrapping_sub(deadline_ms) < 0x8000_0000 => CentreTick::NoSignal,
        None => CentreTick::Idle,
    }
}

/// Up + Down together (HDS300 manual p12): the channel's vertical position back to the centre; true = `s` changed.
pub fn pos_centre(s: &mut Setup, c: usize) -> bool {
    let was = s.ch[c & 1].pos;
    s.ch[c & 1].pos = 0;
    s.ch[c & 1].pos != was
}

/// The two-key chords (HDS300 manual p12-13), the fw maps its Left+Right / Up+Down key events to these.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordKey {
    LeftRight,
    UpDown,
}

/// What a chord does with the focus.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chord {
    /// Hor Center (`hor_centre`).
    HorCentre,
    /// The channel's vertical position to 0 (`pos_centre`).
    PosCentre(usize),
    /// Trigger Center (the fw reads the source's last record extremes; `centre_chord` decides).
    TrigCentre,
    /// CURSOR focus Up+Down: the active cursor line(s) to the centre (`ui::cursor::Cursors::centre`).
    CursorCentre,
    /// FFT focus Up+Down: the reference level to its default (`fft_ref_default`).
    FftRefDefault,
    /// FFT focus Left+Right: the start frequency to 0 Hz (`fft_start_zero`).
    FftStartZero,
    None,
}

/// Chord table: Left+Right = Hor Center in every focus except FFT (start frequency to 0 Hz); Up+Down = the
/// channel position to 0 (channel focus), Trigger Center (Trigger focus), the active cursor line(s) to the centre (Cursor
/// focus), the reference level to default (FFT focus), nothing in the HOR focus.
pub const fn chord(focus: Focus, key: ChordKey) -> Chord {
    match (key, focus) {
        (ChordKey::LeftRight, Focus::Fft) => Chord::FftStartZero,
        (ChordKey::LeftRight, _) => Chord::HorCentre,
        (ChordKey::UpDown, Focus::Channel(c)) => Chord::PosCentre(c),
        (ChordKey::UpDown, Focus::Trigger) => Chord::TrigCentre,
        (ChordKey::UpDown, Focus::Cursor) => Chord::CursorCentre,
        (ChordKey::UpDown, Focus::Fft) => Chord::FftRefDefault,
        (ChordKey::UpDown, Focus::Horizontal) => Chord::None,
    }
}

/// Reference level step per press in power codes (1 code = 1/64 octave of power = 0.047 dB):
/// 21 codes = about 1 dB; held keys use `step_mult`.
/// HYPOTHESIS: about 1 dB per press is a usable step; a user finding it too coarse or too fine
/// would show it wrong.
pub const FFT_REF_STEP: i32 = 21;
/// Largest reference code (12 bit register 0xA9).
pub const FFT_REF_MAX: u16 = 4095;

/// The reference level "Up+Down in FFT focus" returns to: the view's unit default (`Fft::default_ref`, the one
/// rule `Fft::with_unit` also uses): dB = 0 dBFS at the top row, linear = the 0 dBFS code (the dB reference in the linear unit clips every
/// column to the top row).
pub fn fft_ref_default(f: &Fft) -> u16 {
    f.default_ref()
}

/// Pan step in bins: a quarter division of the shown span (12 divisions = `span_bins`), at least one bin.
pub fn fft_pan_step(f: &Fft) -> u32 {
    (fft::span_bins(f) / 48).max(1)
}

/// One arrow press in the FFT focus (FFT row): Up / Down = the reference level up / down (one
/// `FFT_REF_STEP` x `step_mult(repeat)`, 0..=`FFT_REF_MAX`); Right / Left = the start frequency up / down by
/// `fft_pan_step` x `step_mult(repeat)`, only while the span is narrower than the whole spectrum (zoom > x1) and kept in
/// 0..=B - span. true = `f` changed.
// Cold (a key press): placed by fw/memory.x in the slow region, out of the fast-flash hot patterns.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn fft_arrow(f: &mut Fft, key: Arrow, repeat: u16) -> bool {
    let was = *f;
    let mult = step_mult(repeat);
    match key {
        Arrow::Up | Arrow::Down => {
            let step = FFT_REF_STEP * mult;
            let now = i32::from(f.ref_code);
            let to = if key == Arrow::Up { now + step } else { now - step };
            f.ref_code = to.clamp(0, i32::from(FFT_REF_MAX)) as u16;
        }
        Arrow::Left | Arrow::Right => {
            let full = f.points() / 2; // B bins
            let span = fft::span_bins(f);
            if span >= full {
                return false; // zoom x1: nothing to pan
            }
            let shown = fft::shown_start_bin(f) as i32;
            let step = (fft_pan_step(f) * mult as u32) as i32;
            let to = if key == Arrow::Right { shown + step } else { shown - step };
            f.start_bin = to.clamp(0, (full - span) as i32) as u16;
        }
    }
    *f != was
}

/// Up+Down in the FFT focus: the reference level to `fft_ref_default`. true = `f` changed.
pub fn fft_ref_to_default(f: &mut Fft) -> bool {
    let was = f.ref_code;
    f.ref_code = fft_ref_default(f);
    f.ref_code != was
}

/// Left+Right in the FFT focus: the start frequency to 0 Hz (bin 0). true = `f` changed.
pub fn fft_start_to_zero(f: &mut Fft) -> bool {
    let was = f.start_bin;
    f.start_bin = 0;
    f.start_bin != was
}

/// Horizontal position step multiplier by the key repeat number (the record end at a fast
/// timebase is ~16k single steps away): x1 for the first 10 repeats (~1.5 s held), then x10, x100, x1000 per second.
pub fn h_step_mult(repeat: u16) -> i128 {
    match repeat {
        0..=10 => 1,
        11..=20 => 10,
        21..=30 => 100,
        _ => 1000,
    }
}

/// One arrow press on `focus` (`repeat` = key repeat number, 0 = the press); true = `s` changed (false at a range end
/// or for a key without a function).
// Cold (one call per key press / repeat from the fw key handler, main.rs menu_key): placed by fw/memory.x in the slow region, out of the fast-flash hot patterns.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn arrow(s: &mut Setup, focus: Focus, key: Arrow, means: Means, repeat: u16) -> bool {
    let was = *s;
    match (focus, key) {
        (Focus::Channel(c), Arrow::Up | Arrow::Down) => {
            let ch = &mut s.ch[c & 1];
            let step = STEP_PX * step_mult(repeat);
            let step = if key == Arrow::Up { step } else { -step };
            ch.pos = (ch.pos + step).clamp(-POS_SPAN, POS_SPAN);
        }
        (Focus::Channel(c), Arrow::Left | Arrow::Right) => {
            let ch = &mut s.ch[c & 1];
            ch.range = if key == Arrow::Right {
                ch.range.saturating_add(1)
            } else {
                ch.range.saturating_sub(1)
            }
            .clamp(RANGE_MIN, RANGE_MAX);
        }
        (Focus::Horizontal, Arrow::Up | Arrow::Down) => {
            let last = (TIMEBASES - 1) as u8;
            s.tb = if key == Arrow::Up { s.tb.saturating_add(1) } else { s.tb.saturating_sub(1) }
                .min(last);
        }
        (Focus::Trigger, Arrow::Up | Arrow::Down) => {
            let r = level_ref(s, means);
            let step = STEP_PX * step_mult(repeat);
            let step = if key == Arrow::Up { step } else { -step };
            s.trig_level_px = (s.trig_level_px + step).clamp(-LEVEL_SPAN_PX - r, LEVEL_SPAN_PX - r);
        }
        // Left/Right move the horizontal (trigger) position in the HOR and the Trigger focus alike.
        (Focus::Horizontal | Focus::Trigger, Arrow::Left | Arrow::Right) => {
            // STEP_PX columns (one column = tb / (COLS / DIVS), 25 per division), at least one
            // sample, and the position snapped to whole samples: the marker / T: then match the
            // trace shift (at 5 ns/div a 5-column step is 1/8 sample).
            let acq = s.acq();
            let rate = i128::from(acq.rate_milli_sps().max(1));
            let col_ps = i128::from(tb_ns(acq.tb_index())) * 1000 / i128::from(COLS / DIVS);
            let step = div_round_i128(i128::from(STEP_PX) * col_ps * rate, FS).max(1)
                * h_step_mult(repeat);
            let now = div_round_i128(i128::from(s.h_pos_ps) * rate, FS);
            let n = if key == Arrow::Right { now + step } else { now - step };
            s.h_pos_ps =
                div_i128(n * FS, rate).clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64;
        }
        // the cursor lines move in ui::cursor; the FFT view settings are not in the Setup: `fft_arrow`
        (Focus::Cursor | Focus::Fft, _) => {}
    }
    clamp_ranges(s, means);
    *s != was
}

// ---- key policy over the App's ports (was in command.rs): focus, arrows, chords, menu choices, the FFT view ----

/// What the arrows act on: the stored focus (set by the CH1/2, HOR, Trig keys and the Cursor / FFT rows).
pub fn focus(menu: &Menu, settings: &UserSettings) -> Focus {
    menu.focus(settings)
}

/// The arrow of a key, None for the other keys.
pub fn arrow_of(key: Key) -> Option<Arrow> {
    match key {
        Key::Up => Some(Arrow::Up),
        Key::Down => Some(Arrow::Down),
        Key::Left => Some(Arrow::Left),
        Key::Right => Some(Arrow::Right),
        _ => None,
    }
}

/// The chord a key is half of (Left+Right / Up+Down events of the key panel), None for the other keys.
pub fn chord_of_key(key: Key) -> Option<ChordKey> {
    match key {
        Key::UpDown => Some(ChordKey::UpDown),
        Key::LeftRight => Some(ChordKey::LeftRight),
        _ => None,
    }
}

/// The menu choices the user Setup follows: the shadow record depth (console SHADOW DEPTH) overrides the menu's;
/// the FFT view transforms Sample records (apply_menu: peak off while it is on); its
/// record depth = the FFT size (apply_menu), so the record is never deep.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn menu_choices<V: FftView + ?Sized>(settings: &UserSettings, view: &V) -> MenuChoices {
    let fft = view.fft_view().filter(|f| f.on).map(|f| fpgamap::take::fft_take_size(f.points()));
    choices_under(settings, view.depth(), fft)
}

/// The choices under a record depth override and an FFT view that is on (`fft` = its take size):
/// the key path reads both from the shadow (`menu_choices`), a SCPI message from its facts.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn choices_under(
    settings: &UserSettings,
    depth: Option<fpgamap::acq::Depth>,
    fft: Option<fpgamap::take::FftSize>,
) -> MenuChoices {
    let mut c = settings.choices();
    if let Some(d) = depth {
        c.depth = d;
    }
    if let Some(size) = fft {
        (c.fft_on, c.fft_size) = (true, size);
    }
    c
}

/// The option index of each Measure > FFT item: the shadow view config's (no view yet = the power-up view); the menu
/// draws them and its FFT item press reads them (the view config is their one owner, never saved).
pub fn fft_options<V: FftView + ?Sized>(view: &V) -> MenuOptions {
    MenuItem::options_of(&view.fft_view().unwrap_or_default())
}

/// A Measure > FFT item press (`Event::Fft`) or peek Up step (`Event::FftBack`, `back`): the item's next (previous)
/// option into the shadow view config (every other field of the view stays; no view yet = the power-up view).
pub fn fft_item_store<V: FftView + ?Sized>(
    item: MenuItem,
    back: bool,
    math_on: bool,
    view: &mut V,
) {
    // No Math source while Math is off (both directions skip it)
    let f = item.pressed(view.fft_view().unwrap_or_default(), back, math_on);
    view.set_fft_view(&f);
}

/// The FFT view's Source Math goes to CH1 when the Math item is off (a menu event that switched Math off, or
/// lane 1 handed to Trend, leaves no Math stream to transform). true = the view changed.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn fft_math_guard<V: FftView + ?Sized>(math_on: bool, view: &mut V) -> bool {
    let Some(v) = view.fft_view() else { return false };
    let g = MenuItem::guard_math_view(v, math_on);
    if g == v {
        return false;
    }
    view.set_fft_view(&g);
    true
}

/// The console's FFT view (FFT 0|1, FFT view) into the shadow config, the choices and the menu: the
/// Measure > FFT items show it, it takes lane 1 (`UserSettings::take_lane1`) and the focus follows
/// its On/Off. A Source Math with Math off ends at CH1, like the menu's
/// (`MenuItem::guard_math_view`).
pub fn fft_view_store<V: FftView + ?Sized>(
    menu: &mut Menu,
    settings: &mut UserSettings,
    view: &Fft,
    shadow: &mut V,
) {
    let view = MenuItem::guard_math_view(*view, settings.math() != 0);
    shadow.set_fft_view(&view);
    menu.fft_view_set(settings, MenuItem::options_of(&view));
}

/// (FFT row): the arrows and the two chords in the FFT focus change the FFT view config of the shadow
/// (reference level, start frequency; controls::fft_arrow / fft_ref_to_default / fft_start_to_zero). true = the config
/// changed (redraw; a start change restarts the trace through set_fft_view).
pub fn fft_key<V: FftView + ?Sized>(
    focus: Focus,
    key: Key,
    chord: Option<Chord>,
    repeat: u16,
    view: &mut V,
) -> bool {
    let (true, Some(mut cfg)) = (focus == Focus::Fft, view.fft_view()) else { return false };
    let changed = match chord {
        Some(Chord::FftRefDefault) => fft_ref_to_default(&mut cfg),
        Some(Chord::FftStartZero) => fft_start_to_zero(&mut cfg),
        _ => arrow_of(key).is_some_and(|a| fft_arrow(&mut cfg, a, repeat)),
    };
    if changed {
        view.set_fft_view(&cfg);
    }
    changed
}

/// The source's last record extremes (the take's min / max) as rows of the user's Setup, None = no record of it. The
/// record belongs to `shown` (the Setup it was taken with): its rows count from the shown reference (DC: GND marker, AC:
/// running mean) and scale with the shown V/div, so they are moved to the user's reference and V/div.
pub fn source_extremes(
    user: &Setup,
    shown: &Setup,
    meas_last: &[Option<Update>; 2],
    means: Means,
) -> Option<(i32, i32)> {
    let src = user.trig_channel();
    let u = meas_last[src]?.levels;
    let from = if user.trig_ac { means[src] } else { shown.ch[src].pos };
    let (a, b) =
        (i128::from(vdiv_uv(shown.ch[src].range)), i128::from(vdiv_uv(user.ch[src].range)));
    let row = |e: i8| {
        div_round_i128(i128::from(i32::from(e) - from) * a, b) as i32 + level_ref(user, means)
    };
    Some((row(u.min), row(u.max)))
}

/// Trigger Center (menu item and the Up+Down chord in the Trigger focus): the level to the middle of the trigger source's
/// last record extremes (the take's min / max); "No signal" note when the source is off or nothing was acquired.
#[inline(never)] // stays its own cold symbol (memory.x cold block) at opt-level z
pub fn trigger_center(
    user: &mut Setup,
    shown: &Setup,
    menu: &mut Menu,
    meas_last: &[Option<Update>; 2],
    means: Means,
) -> bool {
    match source_extremes(user, shown, meas_last, means) {
        Some((min, max)) => trig_centre(user, min, max, means),
        None => {
            menu.set_note(Act::TriggerCenter, "No signal");
            false
        }
    }
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
