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
use scope_core::acq::{TIMEBASES, tb_ns};
use scope_core::channel::ChannelId;
use scope_core::fe::{POS_SPAN, PX_PER_DIV, RANGE_MAX, RANGE_MIN, vdiv_uv};
use scope_core::fft::{self, Fft, MenuItem, MenuOptions};
use scope_core::focus::*;
use scope_core::measure::Update;
use scope_core::num::{div_round, div_round_i128};
use scope_core::start::Setup;
use scope_core::window::{COLS, DIVS, Window, shift_samples};
use ui::menu::{Key, Menu, UserSettings};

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
    let src = s.trig_channel().index();
    if s.trig_ac { means[src] } else { s.ch[src].pos }
}

/// Puts the menu choices into `s`; true = `s` changed (restart the acquisition). With the FFT view on the record depth is
/// the FFT size (`fft_depth`); the menu's depth comes back when the view is off.
pub fn apply_menu(s: &mut Setup, choices: &AcqChoices, means: Means) -> bool {
    let was = *s;
    scope_core::user::put_choices(s, choices);
    clamp_ranges(s, means);
    *s != was
}

/// Keeps the horizontal position inside what the record holds at the current timebase / depth / channels, and the
/// trigger level on screen from its reference (AC: the running mean, which also keeps mean + level inside
/// the FPGA's 8-bit threshold sum while the mean holds). When the mean moves later, the placed
/// thresholds stay inside the codes with the mean added, all types (`Trig::levels_within`); the set
/// level is not changed by the mean.
pub fn clamp_ranges(s: &mut Setup, means: Means) {
    let (lo, hi) = Window::h_range_ps(&s.acq());
    s.h_pos_ps = s.h_pos_ps.clamp(lo, hi);
    let r = level_ref(s, means);
    s.trig_level_px = s.trig_level_px.clamp(-LEVEL_SPAN_PX - r, LEVEL_SPAN_PX - r);
}

/// The horizontal position to the whole sample nearest to `ps`, moved by `samples`. The window
/// moves by whole samples (`shift_samples`): the marker then stands where the trace triggers.
pub fn put_h_pos(s: &mut Setup, ps: i64, samples: i64) {
    let d = s.acq().derive();
    s.h_pos_ps = (shift_samples(&d, ps) + samples).saturating_mul(d.sample_ps() as i64);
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
    /// The chord at `now_ms`, `tick` follows at once. `live` = the source is on and an acquisition
    /// runs: a level step may just have restarted it, so a missing record is waited for. Else none
    /// can come: the deadline is now.
    #[inline(never)] // its own cold symbol (memory.x cold block)
    pub fn start(&mut self, s: &Setup, live: bool, now_ms: u32) {
        let wait = if live { Self::wait_ms(s) } else { 0 };
        self.deadline_ms = Some(now_ms.wrapping_add(wait));
    }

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

    /// `extremes` = (min, max) of the source's last record (None = none yet), `now_ms` wraps. A
    /// record at hand centres even past the deadline.
    #[inline(never)] // its own cold symbol (memory.x cold block)
    pub fn tick(
        &mut self,
        s: &mut Setup,
        extremes: Option<(i32, i32)>,
        now_ms: u32,
        means: Means,
    ) -> CentreTick {
        let Some(deadline_ms) = self.deadline_ms else {
            return CentreTick::Idle;
        };
        let tick = match extremes {
            Some((min, max)) => CentreTick::Centred(trig_centre(s, min, max, means)),
            None if reached(now_ms, deadline_ms) => CentreTick::NoSignal,
            None => return CentreTick::Idle,
        };
        self.clear();
        tick
    }
}

/// Up + Down together (HDS300 manual p12): the channel's vertical position back to the centre; true = `s` changed.
pub fn pos_centre(s: &mut Setup, c: ChannelId) -> bool {
    let pos = &mut s.ch[c.index()].pos;
    core::mem::replace(pos, 0) != 0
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
    PosCentre(ChannelId),
    /// Trigger Center (`CentreWait` on the source's last record extremes).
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
pub fn h_step_mult(repeat: u16) -> u32 {
    match repeat {
        0..=10 => 1,
        11..=20 => 10,
        21..=30 => 100,
        _ => 1000,
    }
}

/// One arrow press on `focus` (`repeat` = key repeat number, 0 = the press); true = `s` changed (false at a range end
/// or for a key without a function).
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn arrow(s: &mut Setup, focus: Focus, key: Arrow, means: Means, repeat: u16) -> bool {
    let was = *s;
    match (focus, key) {
        (Focus::Channel(c), Arrow::Up | Arrow::Down) => {
            let ch = &mut s.ch[c.index()];
            let step = STEP_PX * step_mult(repeat);
            let step = if key == Arrow::Up { step } else { -step };
            ch.pos = (ch.pos + step).clamp(-POS_SPAN, POS_SPAN);
        }
        (Focus::Channel(c), Arrow::Left | Arrow::Right) => {
            let ch = &mut s.ch[c.index()];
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
            let step = STEP_PX * step_mult(repeat);
            let step = if key == Arrow::Up { step } else { -step };
            s.trig_level_px += step; // `clamp_ranges` below holds it to the level span
        }
        // Left/Right move the horizontal (trigger) position in the HOR and the Trigger focus alike.
        (Focus::Horizontal | Focus::Trigger, Arrow::Left | Arrow::Right) => {
            // STEP_PX columns (one column = tb / (COLS / DIVS), 25 per division), at least one
            // sample (at 5 ns/div a 5-column step is 1/8 sample)
            let acq = s.acq();
            let col_ps = tb_ns(acq.tb_index()) as i64 * 1000 / i64::from(COLS / DIVS);
            let sample_ps = acq.derive().sample_ps() as i64;
            let step = div_round(i64::from(STEP_PX) * col_ps, sample_ps).max(1)
                * i64::from(h_step_mult(repeat));
            put_h_pos(s, s.h_pos_ps, if key == Arrow::Right { step } else { -step });
        }
        // the cursor lines move in ui::cursor; the FFT view settings are not in the Setup: `fft_arrow`
        (Focus::Cursor | Focus::Fft, _) => {}
    }
    clamp_ranges(s, means);
    *s != was
}

// ---- key policy over the App's ports: focus, arrows, chords, menu choices, the FFT view ----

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

/// The menu choices the user Setup follows: the take-run record depth (console SHADOW DEPTH)
/// overrides the menu's; the FFT view transforms Sample records (apply_menu: peak off while it is
/// on); its record depth = the FFT size (apply_menu), so the record is never deep.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn menu_choices<V: FftView + ?Sized>(settings: &UserSettings, view: &V) -> AcqChoices {
    let fft = view.fft_view().filter(|f| f.on).map(|f| scope_core::take::fft_take_size(f.points()));
    choices_under(settings, view.depth(), fft)
}

/// The choices under a record depth override and an FFT view that is on (`fft` = its take size):
/// the key path reads both from the take-run (`menu_choices`), a SCPI message from its facts.
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn choices_under(
    settings: &UserSettings,
    depth: Option<scope_core::acq::Depth>,
    fft: Option<scope_core::take::FftSize>,
) -> AcqChoices {
    let mut c = settings.acq_choices();
    if let Some(d) = depth {
        c.menu.depth = d;
    }
    c.runtime.fft = fft;
    c
}

/// The option index of each Measure > FFT item: the take-run view config's (no view yet = the
/// power-up view); the menu draws them and its FFT item press reads them (the view config is their
/// one owner, never saved).
pub fn fft_options<V: FftView + ?Sized>(view: &V) -> MenuOptions {
    view.fft_view().unwrap_or_default().menu_options()
}

/// A Measure > FFT item press (`Event::Fft`) or peek Up step (`Event::FftBack`, `back`): the item's next (previous)
/// option into the take-run view config (every other field of the view stays; no view yet = the
/// power-up view).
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
    let g = v.guard_math(math_on);
    if g == v {
        return false;
    }
    view.set_fft_view(&g);
    true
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

/// The source's last record extremes (the take's min / max) as rows of the user's Setup, None = no record of it. The
/// record belongs to `shown` (the Setup it was taken with): its rows count from the shown reference (DC: GND marker, AC:
/// running mean) and scale with the shown V/div, so they are moved to the user's reference and V/div.
#[inline(never)] // its own cold symbol (memory.x cold block)
pub fn source_extremes(
    user: &Setup,
    shown: &Setup,
    meas_last: &[Option<Update>; 2],
    means: Means,
) -> Option<(i32, i32)> {
    let src = user.trig_channel().index();
    let u = meas_last[src]?.levels;
    let from = if user.trig_ac { means[src] } else { shown.ch[src].pos };
    let (a, b) =
        (i128::from(vdiv_uv(shown.ch[src].range)), i128::from(vdiv_uv(user.ch[src].range)));
    let row = |e: i8| {
        div_round_i128(i128::from(i32::from(e) - from) * a, b) as i32 + level_ref(user, means)
    };
    Some((row(u.min), row(u.max)))
}

#[cfg(test)]
#[path = "controls_tests.rs"]
mod tests;
