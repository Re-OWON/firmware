//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use scope_core::window::Mode;

/// The held record on the screen: the horizontal position of the user's Setup moves its picture.
/// Where one is asked for, None = the position belongs to the record the user's Setup starts.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct HeldRecord {
    pub shown: Setup,
    pub rec: RecordView,
}

impl HeldRecord {
    /// The time base of its picture once the picture follows the user's Setup `user`
    /// (`App::restart_with`): that of `user`, or, outside the limits, the one it has.
    pub fn picture_tb_after(&self, user: &Setup) -> Tb {
        let HeldRecord { shown, rec } = self;
        if view_allowed(shown, rec, user.tb) { user.tb } else { rec.picture_tb(shown.tb) }
    }
}

/// What the horizontal position moves in: the record, and the time base of its picture.
struct HorScale {
    acq: Acq,
    tb: Tb,
    /// The positions the record can show, in ps.
    range_ps: (i64, i64),
}

impl HorScale {
    /// For the user's Setup `s`: the held record in its picture (`HeldRecord::picture_tb_after`),
    /// else the record `s` starts.
    fn of(s: &Setup, held: Option<&HeldRecord>) -> HorScale {
        let Some(record) = held else {
            let acq = s.acq();
            return HorScale { acq, tb: acq.tb, range_ps: Window::h_range_ps(&acq) };
        };
        let HeldRecord { shown, rec } = record;
        let acq = shown.record_acq(rec.split);
        let tb = record.picture_tb_after(s);
        let range_ps =
            if shown.roll() { Window::roll_range_ps(&acq) } else { Window::pan_range_ps(&acq, tb) };
        HorScale { acq, tb, range_ps }
    }
}

/// Puts the menu choices into `s`; true = `s` changed (restart the acquisition). With the FFT view
/// on the record depth is the FFT size (`fft_depth`); the menu's depth comes back when the view is
/// off.
pub fn apply_menu(
    s: &mut Setup,
    choices: &AcqChoices,
    means: Means,
    held: Option<&HeldRecord>,
) -> bool {
    let was = *s;
    scope_core::user::put_choices(s, choices);
    clamp_ranges(s, means, held);
    *s != was
}

/// Keeps the horizontal position inside what the held record shows, else inside what the record of
/// `s` holds at its timebase / depth / channels, and the trigger level on screen from its
/// reference (AC: the running mean, which also keeps mean + level inside the FPGA's 8-bit
/// threshold sum while the mean holds). When the mean moves later, the placed thresholds stay
/// inside the codes with the mean added, all types (`Trig::levels_within`); the set level is not
/// changed by the mean.
pub fn clamp_ranges(s: &mut Setup, means: Means, held: Option<&HeldRecord>) {
    clamp_h_pos(s, held);
    clamp_level(s, means);
}

/// The horizontal position of `clamp_ranges`. Where the record that `s` starts has several columns
/// per sample, it goes to a whole sample first (`put_h_pos`): a change of the channels or the time
/// base changes the sample time. Elsewhere it is kept in time (the rest is below a column), so that
/// a visit to a slow time base does not lose it. A held record keeps its samples.
pub fn clamp_h_pos(s: &mut Setup, held: Option<&HeldRecord>) {
    if held.is_none() && matches!(Window::of(&s.acq()).mode, Mode::Interp(_)) {
        put_h_pos(s, s.h_pos_ps, 0, None);
    }
    let (lo, hi) = HorScale::of(s, held).range_ps;
    s.h_pos_ps = s.h_pos_ps.clamp(lo, hi);
}

/// The trigger level of `clamp_ranges`. Runt, slope and window: only as far as the whole band
/// around it fits, so that the level mark is the middle of the band.
pub fn clamp_level(s: &mut Setup, means: Means) {
    let r = level_ref(s, means);
    s.trig_level_px = s.trig_level_px.clamp(-LEVEL_SPAN_PX - r, LEVEL_SPAN_PX - r);
    if s.trig_qual.kind.banded() {
        let levels = |end| band_levels(s.trig_qual.band, end).map(i32::from);
        let [low, high] = levels(BAND_END);
        s.trig_level_px = s.trig_level_px.clamp(low - r, high - r);
        if s.trig_ac {
            // the threshold rows count from the mean and have 8 bits
            let [low, high] = levels(i16::from(i8::MAX));
            s.trig_level_px = s.trig_level_px.clamp(low, high);
        }
    }
}

/// The horizontal position to the whole sample nearest to `ps`, moved by `samples`. The window
/// moves by whole samples (`shift_samples`) of the held record, else of the record of `s`: the
/// marker then stands where the trace triggers.
pub fn put_h_pos(s: &mut Setup, ps: i64, samples: i64, held: Option<&HeldRecord>) {
    let d = HorScale::of(s, held).acq.derive();
    s.h_pos_ps =
        scope_core::num::cold::mul_sat(shift_samples(&d, ps) + samples, d.sample_ps() as i64);
}

/// One arrow press in the FFT focus: Up / Down = the reference level up / down (one `FFT_REF_STEP`
/// x `step_mult(repeat)`, 0..=`FFT_REF_MAX`); Right / Left = the start frequency up / down by
/// `FFT_PAN_DIVS` x `step_mult(repeat)`, only with zoom > x1 (`Columns::panned`).
/// true = `f` changed.
#[inline(never)]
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
            let step = if key == Arrow::Right { FFT_PAN_DIVS } else { -FFT_PAN_DIVS };
            f.start_bin = fft::columns(f).panned(step * mult).unwrap_or(f.start_bin);
        }
    }
    *f != was
}

/// One arrow press on `focus` (`repeat` = key repeat number, 0 = the press); true = `s` changed
/// (false at a range end or for a key without a function).
#[inline(never)]
pub fn arrow(
    s: &mut Setup,
    focus: Focus,
    key: Arrow,
    means: Means,
    held: Option<&HeldRecord>,
    repeat: u16,
) -> bool {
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
            s.tb = if key == Arrow::Up { s.tb.slower(1) } else { s.tb.faster() };
        }
        (Focus::Trigger, Arrow::Up | Arrow::Down) => {
            let step = STEP_PX * step_mult(repeat);
            let step = if key == Arrow::Up { step } else { -step };
            s.trig_level_px += step; // `clamp_ranges` below holds it to the level span
        }
        // Left/Right move the horizontal (trigger) position in the HOR and the Trigger focus alike.
        (Focus::Horizontal | Focus::Trigger, Arrow::Left | Arrow::Right) => {
            // STEP_PX columns of the picture (one column = tb / (COLS / DIVS), 25 per division), at
            // least one sample (at 5 ns/div a 5-column step is 1/8 sample)
            let HorScale { acq, tb, range_ps: (lo, hi) } = HorScale::of(s, held);
            let col_ps = tb.ns() as i64 * 1000 / i64::from(COLS / DIVS);
            let sample_ps = acq.derive().sample_ps() as i64;
            let step = div_round(i64::from(STEP_PX) * col_ps, sample_ps).max(1)
                * i64::from(h_step_mult(repeat));
            // STOP keeps a position that only a running roll takes: the step starts at the picture
            let from = s.h_pos_ps.clamp(lo, hi);
            put_h_pos(s, from, if key == Arrow::Right { step } else { -step }, held);
        }
        // the cursor lines move in ui::cursor; the FFT view settings are not in the Setup:
        // `fft_arrow`
        (Focus::Cursor | Focus::Fft, _) => {}
    }
    clamp_ranges(s, means, held);
    *s != was
}

/// The menu choices the user Setup follows: the take-run record depth (console SHADOW DEPTH)
/// overrides the menu's; the FFT view transforms Sample records (apply_menu: peak off while it is
/// on); its record depth = the FFT size (apply_menu), so the record is never deep.
pub fn menu_choices<V: FftView + ?Sized>(settings: &UserSettings, view: &V) -> AcqChoices {
    choices_under(settings, view.depth(), view.fft_view())
}

/// The choices under a record depth override and an FFT view (its take size while it is on): the
/// key path reads both from the take-run (`menu_choices`), a SCPI message has its own.
pub fn choices_under(
    settings: &UserSettings,
    depth: Option<scope_core::acq::Depth>,
    fft: Option<Fft>,
) -> AcqChoices {
    let mut c = settings.acq_choices();
    if let Some(d) = depth {
        c.menu.depth = d;
    }
    c.runtime.fft = fft.filter(|f| f.on).map(|f| scope_core::take::fft_take_size(f.points()));
    c
}

/// The FFT view's Source Math goes to CH1 when the Math item is off (a menu event that switched
/// Math off, or lane 1 handed to Trend, leaves no Math stream to transform). true = the view
/// changed.
pub fn fft_math_guard<V: FftView + ?Sized>(math_on: bool, view: &mut V) -> bool {
    let Some(v) = view.fft_view() else { return false };
    if math_on || !v.source.is_math() {
        return false;
    }
    view.set_fft_view(&v.guard_math(false));
    true
}

/// The source's last record extremes (the take's min / max) as rows of the user's Setup, without a
/// record of it those of `blocks` (`CentreWait::due_blocks`). They belong to `shown` (the Setup
/// they are taken with): the rows count from the shown reference (DC: GND marker, AC: running mean)
/// and scale with the shown V/div, so they are moved to the user's reference and V/div.
#[inline(never)] // never a part of a hot caller
pub fn source_extremes(
    user: &Setup,
    shown: &Setup,
    meas_last: &[Option<Update>; 2],
    blocks: Option<Extremes>,
    means: Means,
) -> Option<(i32, i32)> {
    let src = user.trig_channel().index();
    let record = meas_last[src].map(|u| Extremes { min: u.levels.min, max: u.levels.max });
    let Extremes { min, max } = record.or(blocks)?;
    let from = if user.trig_ac { means[src] } else { shown.ch[src].pos };
    let (a, b) =
        (i128::from(vdiv_uv(shown.ch[src].range)), i128::from(vdiv_uv(user.ch[src].range)));
    let row = |e: i8| {
        div_round_i128(i128::from(i32::from(e) - from) * a, b) as i32 + level_ref(user, means)
    };
    Some((row(min), row(max)))
}

impl CentreWait {
    /// The chord at `now_ms`, `tick` follows at once. `live` = the source is on and an acquisition
    /// runs: a level step may just have restarted it, so a missing record is waited for. Else none
    /// can come: the deadline is now.
    #[inline(never)] // never a part of a hot caller
    pub fn start(&mut self, s: &Setup, live: bool, now_ms: u32) {
        let wait = if live { Self::wait_ms(s) } else { 0 };
        *self = CentreWait {
            deadline_ms: Some(now_ms.wrapping_add(wait)),
            begun_ms: now_ms,
            blocks: None,
        };
    }

    /// The source's level blocks are held back at `now_ms` (`CounterHold`): the wait goes on for
    /// two blocks after the hold at least, in which `see` finds the height of a slow signal.
    pub fn held(&mut self, now_ms: u32) {
        let after_ms = now_ms.wrapping_add(2 * LEVEL_BLOCK_MS);
        self.deadline_ms =
            self.deadline_ms.map(|d| if reached(after_ms, d) { after_ms } else { d });
    }

    /// A reading of the source's level block at `now_ms`, taken with V/div `range`. It counts from
    /// two blocks after the start on: an earlier one can have begun before it. A signal that one
    /// block shows whole ends the wait for the record; any other can still grow until the deadline.
    #[inline(never)] // never a part of a hot caller
    pub fn see(&mut self, seen: Seen, range: u8, now_ms: u32) {
        if !self.pending() || now_ms.wrapping_sub(self.begun_ms) < 2 * LEVEL_BLOCK_MS {
            return;
        }
        let block = Extremes { min: seen.min, max: seen.max };
        self.blocks = Some(self.blocks.map_or(block, |b| envelope(b, block)));
        if seen.is_whole(range) {
            self.deadline_ms = Some(now_ms);
        }
    }

    /// The level blocks to centre on without a record: at the deadline, if they show a signal.
    pub fn due_blocks(&self, range: u8, now_ms: u32) -> Option<Extremes> {
        self.blocks.filter(|b| {
            self.deadline_ms.is_some_and(|d| reached(now_ms, d))
                && Seen { max: b.max, min: b.min, milli_hz: None }.is_signal(range)
        })
    }

    /// `extremes` = `source_extremes` (None = none yet), `now_ms` wraps. A record at hand
    /// centres even past the deadline.
    #[inline(never)] // never a part of a hot caller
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
