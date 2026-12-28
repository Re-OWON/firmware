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
use crate::command::FftView;
use crate::timers::reached;
use scope_core::channel::ChannelId;
use scope_core::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use scope_core::fft::{self, Fft, MenuItem, MenuOptions};
use scope_core::focus::*;
use scope_core::measure::Update;
use scope_core::num::{cold::div_round, div_round_i128};
use scope_core::setup::Setup;
use scope_core::window::{COLS, DIVS, Window, shift_samples};
use ui::menu::{Key, Menu, UserSettings};

mod cold;
pub use cold::{
    apply_menu, arrow, choices_under, clamp_ranges, fft_arrow, fft_math_guard, menu_choices,
    put_h_pos, source_extremes,
};

/// Pixels per press of a position / level key (0.2 div; see the module text).
pub const STEP_PX: i32 = 5;
/// The trigger level stays on screen: |reference + level| <= 4 divisions (the screen is 8 divisions
/// tall).
pub const LEVEL_SPAN_PX: i32 = 4 * PX_PER_DIV;

/// Running trigger means per channel in ADC codes (FPGA TRIG_MEAN_CH1 / _CH2, one code = one
/// pixel), read by the fw.
pub type Means = [i32; 2];
/// No mean read yet (DC trigger coupling does not use it).
pub const NO_MEANS: Means = [0, 0];

/// Screen row (pixels above the centre) the trigger level counts from: DC = the source channel's
/// GND marker (position), AC = the source's running mean, since the FPGA threshold is mean + level
/// (trigger block).
pub fn level_ref(s: &Setup, means: Means) -> i32 {
    let src = s.trig_channel().index();
    if s.trig_ac { means[src] } else { s.ch[src].pos }
}

/// Menu Hor Center (manual p13): the trigger back to the screen centre; true = `s` changed.
pub fn hor_centre(s: &mut Setup) -> bool {
    let was = s.h_pos_ps;
    s.h_pos_ps = 0;
    s.h_pos_ps != was
}

/// Trigger center (HDS300 manual Trigger 'Trigger center: the trigger position is set in the middle
/// of the waveform'): the trigger level to the middle of the source's record extremes (`min`, `max`
/// in codes = px above the screen centre, stats WIN_MIN / WIN_MAX), counted from the level
/// reference (DC: GND marker, AC: running mean); true = `s` changed.
pub fn trig_centre(s: &mut Setup, min: i32, max: i32, means: Means) -> bool {
    let was = s.trig_level_px;
    let sum = min + max;
    let mid = (sum + sum.signum()) / 2; // half away from zero
    s.trig_level_px = mid - level_ref(s, means);
    clamp_ranges(s, means);
    s.trig_level_px != was
}

/// The Trigger Center wait: the chord (or menu item) centres on the source's next record, given up
/// at the deadline. One state, `tick` decides both at the chord and in every pass while it waits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CentreWait {
    /// None = nothing waits.
    deadline_ms: Option<u32>,
}

/// What `CentreWait::tick` found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CentreTick {
    /// Nothing waits, or no record yet and the deadline is ahead.
    Idle,
    /// A record of the source: the level centred (true = it changed), the wait is over.
    Centred(bool),
    /// No record of the source by the deadline: the "No signal" note, the wait is over.
    NoSignal,
}

impl CentreWait {
    /// 1000 ms plus two records of the Setup's acquisition (the trigger event, then the record
    /// itself; a record is ~13.1 div x timebase), at most `READY_MAX_MS`. A flat 1000 ms gave
    /// "No signal" before the first record at 100 ms/div and slower.
    fn wait_ms(s: &Setup) -> u32 {
        (1000 + 2 * s.acq().record_ms()).min(u64::from(scope_core::acq::READY_MAX_MS)) as u32
    }

    /// Ends the wait without a note: a key, or a remote stop or setup change (the record it waited
    /// for does not come; "No signal" 3 s later would answer nothing the user did).
    pub fn clear(&mut self) {
        self.deadline_ms = None;
    }

    pub fn pending(&self) -> bool {
        self.deadline_ms.is_some()
    }
}

/// Up + Down together (HDS300 manual p12): the channel's vertical position back to the centre; true
/// = `s` changed.
pub fn pos_centre(s: &mut Setup, c: ChannelId) -> bool {
    let pos = &mut s.ch[c.index()].pos;
    core::mem::replace(pos, 0) != 0
}

/// The two-key chords (HDS300 manual p12-13), the fw maps its Left+Right / Up+Down key events to
/// these.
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
    PosCentre(ChannelId),
    /// Trigger Center (`CentreWait` on the source's last record extremes).
    TrigCentre,
    /// CURSOR focus Up+Down: the active cursor line(s) to the centre
    /// (`ui::cursor::Cursors::centre`).
    CursorCentre,
    /// FFT focus Up+Down: the reference level to its default (`fft_ref_default`).
    FftRefDefault,
    /// FFT focus Left+Right: the start frequency to 0 Hz (`fft_start_zero`).
    FftStartZero,
}

/// Chord table: Left+Right = Hor Center in every focus except FFT (start frequency to 0 Hz);
/// Up+Down = the channel position to 0 (channel focus), Trigger Center (Trigger focus), the active
/// cursor line(s) to the centre (Cursor focus), the reference level to default (FFT focus), none in
/// the HOR focus.
pub const fn chord(focus: Focus, key: ChordKey) -> Option<Chord> {
    Some(match (key, focus) {
        (ChordKey::LeftRight, Focus::Fft) => Chord::FftStartZero,
        (ChordKey::LeftRight, _) => Chord::HorCentre,
        (ChordKey::UpDown, Focus::Channel(c)) => Chord::PosCentre(c),
        (ChordKey::UpDown, Focus::Trigger) => Chord::TrigCentre,
        (ChordKey::UpDown, Focus::Cursor) => Chord::CursorCentre,
        (ChordKey::UpDown, Focus::Fft) => Chord::FftRefDefault,
        (ChordKey::UpDown, Focus::Horizontal) => return None,
    })
}

/// Reference level step per press in power codes (1 code = 1/64 octave of power = 0.047 dB):
/// 21 codes = about 1 dB; held keys use `step_mult`.
/// HYPOTHESIS: about 1 dB per press is a usable step; a user finding it too coarse or too fine
/// would show it wrong.
pub const FFT_REF_STEP: i32 = 21;
/// Largest reference code (12 bit register 0xA9).
pub const FFT_REF_MAX: u16 = 4095;

/// The reference level "Up+Down in FFT focus" returns to: the view's unit default
/// (`Fft::default_ref`, the one rule `Fft::with_unit` also uses): dB = 0 dBFS at the top row,
/// linear = the 0 dBFS code (the dB reference in the linear unit clips every column to the top
/// row).
pub fn fft_ref_default(f: &Fft) -> u16 {
    f.default_ref()
}

/// Pan step in bins: a quarter division of the shown span (12 divisions = `span_bins`), at least
/// one bin.
pub fn fft_pan_step(f: &Fft) -> u32 {
    (fft::span_bins(f) / 48).max(1)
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
/// timebase is ~16k single steps away): x1 for the first 10 repeats (~1.5 s held), then x10, x100,
/// x1000 per second.
pub fn h_step_mult(repeat: u16) -> u32 {
    match repeat {
        0..=10 => 1,
        11..=20 => 10,
        21..=30 => 100,
        _ => 1000,
    }
}

// ---- key policy over the App's ports: focus, arrows, chords, menu choices, the FFT view ----

/// What the arrows act on: the stored focus (set by the CH1/2, HOR, Trig keys and the Cursor / FFT
/// rows).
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

/// The chord a key is half of (Left+Right / Up+Down events of the key panel), None for the other
/// keys.
pub fn chord_of_key(key: Key) -> Option<ChordKey> {
    match key {
        Key::UpDown => Some(ChordKey::UpDown),
        Key::LeftRight => Some(ChordKey::LeftRight),
        _ => None,
    }
}

/// The option index of each Measure > FFT item: the take-run view config's (no view yet = the
/// power-up view); the menu draws them and its FFT item press reads them (the view config is their
/// one owner, never saved).
pub fn fft_options<V: FftView + ?Sized>(view: &V) -> MenuOptions {
    view.fft_view().unwrap_or_default().menu_options()
}

/// A Measure > FFT item press (`Event::Fft`) or peek Up step (`Event::FftBack`, `back`): the item's
/// next (previous) option into the take-run view config (every other field of the view stays; no
/// view yet = the power-up view).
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

/// The console's FFT view (FFT 0|1, FFT view) into the take-run config, the choices and the menu:
/// the Measure > FFT items show it, it takes lane 1 (`UserSettings::take_lane1`) and the focus
/// follows its On/Off. A Source Math with Math off ends at CH1, like the menu's
/// (`Fft::guard_math`).
pub fn fft_view_store<V: FftView + ?Sized>(
    menu: &mut Menu,
    settings: &mut UserSettings,
    view: &Fft,
    take_run: &mut V,
) {
    let view = view.guard_math(settings.math() != 0);
    take_run.set_fft_view(&view);
    menu.fft_view_set(settings, view.menu_options());
}

/// (FFT row): the arrows and the two chords in the FFT focus change the FFT view config of the
/// take-run (reference level, start frequency; controls::fft_arrow / fft_ref_to_default /
/// fft_start_to_zero). true = the config changed (redraw; a start change restarts the trace through
/// set_fft_view).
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

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
