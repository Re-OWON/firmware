//! What a pass drew, owned (`Drawn`), and which bands the next pass must redraw (`dirty`). The FFT
//! label enters as a change key, kept from pass to pass by `FftMemo`.
use super::*;

/// The About panel as `draw` shows it, owned (the strings as a hash, the time to the minute it
/// prints).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AboutKey {
    text: u64,
    image_id: u16,
    v3: Option<(u16, u16)>,
    on_min: u32,
}

impl AboutKey {
    fn of(a: about::About<'_>) -> AboutKey {
        AboutKey {
            text: str_key(
                str_key(str_key(str_key(0, a.model), a.serial), a.firmware),
                a.display.name(),
            ),
            image_id: a.image_id,
            v3: a.v3,
            on_min: (a.on_ms / 60_000) as u32,
        }
    }
}

/// What a `Screen` drew, owned: every input of `draw` by value (the band sweep keeps the last one
/// and marks the bands `dirty` against the next). Values `draw` reads only in part are kept as that
/// part (the power symbol's bars, the AC trigger mean only while the trigger is AC coupled, the
/// About time to the minute). A view that is a big value (the measure readout, the FFT label with
/// its peak table, the DMM statistics, the event list) is kept as a change key (`Drawn::meas`,
/// `fft`, `dmm_stats`, `decode`), not as the value:
/// `Drawn::update` holds two of these on its stack frame (fw stack-frame check: under 1 KB).
#[derive(Clone)]
pub struct Drawn {
    page: Page,
    menu: menu::Menu,
    user: menu::UserSettings,
    /// The Measure > FFT items' options (of the FFT view config).
    fft_items: scope_core::fft::MenuOptions,
    cursors: cursor::Cursors,
    /// Change key of what the lines on the spectrum read (0 = no such lines): every FFT run may
    /// change it.
    cursor_key: u32,
    shown: Setup,
    /// A resume changes it without the setup (the record window of the chrome).
    split: i16,
    /// The picture of a held record changes its time base without the setup.
    tb: Tb,
    running: bool,
    /// running && held (the STOP marker).
    held: bool,
    cursor_focus: bool,
    gen: gen_screen::GenSettings,
    gen_ui: gen_screen::GenUi,
    /// The change count of the loaded GEN table (`TablePreview::count`: a reload of the same file
    /// slot counts too).
    arb_count: u32,
    /// The DMM session without its statistics (`dmm_stats`).
    dmm_ui: dmm::Session,
    /// Change key of the DMM Min / Max / Average statistics (`dmm_stats_key`).
    dmm_stats: u64,
    /// The counter's value while Counter is on (its channel is the trigger source, in `shown`).
    counter: Option<Option<u64>>,
    mask: Option<MaskCounts>,
    /// Change key of the measure readout's values (None = the other channel's, drawn as '-').
    meas: Option<u64>,
    /// The statistics' change stamp: read while Show = Stats (the readout) or Trend is on (its min
    /// / max labels); one field for both (the user settings, equal when it is compared, say which
    /// of them applies).
    stamp: u32,
    /// The labels of the Trend lane: each point of a Bode sweep changes its count.
    trend_labels: TrendLabels,
    /// The top bar's power symbol as shown (bars, USB, low-battery off and warn), so any shown
    /// change marks the bar.
    power: main_screen::PowerShown,
    triggered: bool,
    /// The ETS state (the HOR cell's tag, `Screen::ets`).
    ets: scope_core::hold::EtsState,
    /// The AC trigger reference (None = DC trigger: the marker follows the channel position).
    trig_mean: Option<i32>,
    /// The FFT label with its peak table (`FftMemo::key`; None = no label).
    fft: Option<FftKey>,
    /// The decode job's change stamp (Decoded::stamp), the list length (the bus row's bands) and
    /// the idle text.
    decode: (u32, usize, Option<&'static str>),
    refs: refs::RefShown,
    overlay: Overlay<AboutKey>,
    note: note::Note,
}

/// One step of a change key: `x` folded into `h` (a multiply-rotate hash; equal inputs give equal
/// keys, unequal ones differ except for a 2^-64 collision, which would only delay a redraw to the
/// next change).
fn key_mix(h: u64, x: u64) -> u64 {
    (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)
}

/// The DMM statistics as shown (on / off and the three values, each with its own unit and decimals:
/// a change of the unit alone redraws).
fn dmm_stats_key(s: &dmm::Stats) -> u64 {
    let h = key_mix(0, u64::from(s.on));
    match s.shown() {
        None => h,
        Some(v) => v.iter().fold(key_mix(h, 1), |h, v| {
            let shape =
                u64::from(v.unit as u8) << 16 | u64::from(v.exp) << 8 | u64::from(v.negative);
            key_mix(key_mix(h, u64::from(v.count)), shape)
        }),
    }
}

/// The FFT label and the readout box of the cursor lines on the spectrum, where their texts differ
/// (`dirty`: everything else of the scope page is equal).
fn fft_text_bands(old: &Drawn, new: &Drawn) -> crate::BandMask {
    use crate::band_mask;
    let Some(k) = new.fft else { return 0 };
    let mut m = 0;
    if old.fft != new.fft {
        // the same block: the label's rows, and the range text (a moved start bin changes it alone;
        // the readouts it is stacked below are equal here)
        let kind = cursor::Kind::from_menu(&new.user);
        let (first, last) =
            fft_label::range_rows(left_tops(kind, &new.cursors, Some(k.block), &new.refs).0);
        m |= band_mask(fft_label::ROW_TOP, k.block.last_row()) | band_mask(first, last);
    }
    if old.cursor_key != new.cursor_key {
        let kind = cursor::Kind::from_menu(&new.user);
        if let Some((first, last)) = cursor::readout_rows(&new.cursors, kind, Some(k.block)) {
            m |= band_mask(first, last);
        }
    }
    m
}

/// The readings of the cursor lines on the spectrum and the channel their labels name.
fn cursor_key(readings: &cursor::Readings) -> u32 {
    let channel = readings.channel.map_or(0, |c| 1 + c as u64);
    readings.lines.iter().fold(channel, |h, r| {
        let level = r.tenth_db.unwrap_or(i32::MAX);
        key_mix(key_mix(h, r.milli_hz as u64), level as u64)
    }) as u32
}

/// The measure readout's values.
fn meas_key(m: &[Option<scope_core::measure::Value>; scope_core::measure::Kind::COUNT]) -> u64 {
    use scope_core::measure::Value;
    m.iter().fold(0, |h, v| match *v {
        None => key_mix(h, 0),
        Some(Value::Uv(x)) => key_mix(key_mix(h, 1), x as u64),
        Some(Value::Ps(x)) => key_mix(key_mix(h, 2), x),
        Some(Value::MilliHz(x)) => key_mix(key_mix(h, 3), x),
        Some(Value::MilliDb(x)) => key_mix(key_mix(h, 4), x as u64),
        Some(Value::MilliDeg(x)) => key_mix(key_mix(h, 5), x as u64),
        Some(Value::SignedPs(x)) => key_mix(key_mix(h, 6), x as u64),
        Some(Value::Permille(x)) => key_mix(key_mix(h, 7), x as u64),
        Some(Value::Product(x)) => key_mix(key_mix(h, 8), x as u64),
        Some(Value::NanoVa(x)) => key_mix(key_mix(h, 9), x as u64),
        Some(Value::PowerFactor(x)) => key_mix(key_mix(h, 10), x as u64),
    })
}

/// A string folded into the key `h` (the 0x100 end mark, no byte value, keeps ("ab", "c") and ("a",
/// "bc") apart).
fn str_key(h: u64, s: &str) -> u64 {
    key_mix(s.bytes().fold(h, |h, b| key_mix(h, u64::from(b))), 0x100)
}

/// The FFT label in a `Drawn`: its change count (`FftMemo`) and its block, whose last row the
/// cursor readout box is stacked below.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FftKey {
    count: u32,
    block: fft_label::Block,
}

/// The last pass's label inputs and the change count they gave, kept beside the kept `Drawn`
/// (`Drawn::update`): building the label (soft u64 divisions, ui is opt-level z) costs a large part
/// of an update's instructions in an FFT view, while the inputs repeat pass after pass. The key is
/// a counter, not a hash of the label: equal inputs keep the count, any changed input counts one up
/// (a redraw of an unchanged text at worst), so two successive passes with different inputs never
/// share a key. Keys of two memos do not compare. FFT off or never set = no label = key None,
/// nothing kept.
pub struct FftMemo(Option<MemoState>);

/// What `FftMemo` keeps once a label is built.
struct MemoState {
    inputs: LabelInputs,
    key: FftKey,
}

impl FftMemo {
    /// Nothing kept yet: the first `key` builds the label (const: no runtime init code in the
    /// sweep).
    pub const fn new() -> Self {
        FftMemo(None)
    }

    /// The FFT label's change key of this pass (None = no label; it is built to tell), from the
    /// memo when this pass's label inputs equal the last pass's. The one place the key is made.
    // its own stack frame (fw stack-frame check): beside `Drawn::build`, not under
    // `Drawn::update`'s new Drawn
    #[inline(never)]
    fn key(&mut self, v: &Screen<'_>) -> Option<FftKey> {
        let inputs = LabelInputs::of(v)?;
        if let Some(m) = self.0.as_ref().filter(|m| m.inputs == inputs) {
            return Some(m.key);
        }
        let block = fft_label::Block::of_fft(&fft_label_of(&inputs)?);
        let count = self.0.as_ref().map_or(1, |m| m.key.count.wrapping_add(1));
        let key = FftKey { count, block };
        self.0 = Some(MemoState { inputs, key });
        Some(key)
    }
}

impl Default for FftMemo {
    fn default() -> Self {
        Self::new()
    }
}

impl Drawn {
    /// The owned copy of what `draw(frame, v, held)` shows.
    pub fn of(v: &Screen<'_>, held: bool) -> Drawn {
        Drawn::first(&mut FftMemo::new(), v, held)
    }

    /// `of` with the FFT label's key taken through `memo` (the first pass of a `Sweep`: its memo
    /// then holds that pass's inputs).
    pub fn first(memo: &mut FftMemo, v: &Screen<'_>, held: bool) -> Drawn {
        let fft = memo.key(v);
        Drawn::build(v, held, fft)
    }

    /// `of` with the FFT label's change key given (`FftMemo::key`).
    #[inline(never)] // its own stack frame (fw stack-frame check)
    fn build(v: &Screen<'_>, held: bool, fft: Option<FftKey>) -> Drawn {
        let (menu, user) = (v.menu, v.user);
        let src = user.measure_source();
        Drawn {
            page: v.page,
            menu: menu.clone(),
            user: *v.user,
            fft_items: fft_items(v.fft.cfg),
            cursors: *v.cursors,
            cursor_key: v.fft.cursors.as_ref().map_or(0, cursor_key),
            shown: *v.shown,
            split: v.split,
            tb: v.tb,
            running: v.running,
            held: v.running && held,
            cursor_focus: v.cursor_focus,
            gen: *v.gen,
            gen_ui: *v.gen_ui,
            arb_count: v.arb_table.count(),
            dmm_ui: v.dmm_ui.without_stats(),
            dmm_stats: dmm_stats_key(v.dmm_ui.stats()),
            counter: super::counter_on(user).then_some(v.counter_freq),
            mask: v.mask,
            meas: v.meas_values.of(src).map(meas_key),
            stamp: v.meas_stats.shown_stamp(),
            trend_labels: TrendLabels::of(user, v.bode_label),
            power: main_screen::PowerShown::of(v.power),
            triggered: v.triggered,
            ets: v.ets,
            trig_mean: super::trig_ac(user).then_some(v.trig_means[v.shown.trig_channel().index()]),
            fft,
            decode: (
                v.decode.stamp,
                decode_len_key(v, v.running && held),
                decode_view::idle_text(v.decode.idle),
            ),
            refs: v.refs,
            overlay: v.overlay.map(AboutKey::of),
            note: *v.note,
        }
    }

    /// The FFT label's change count (None = no label); for the tests.
    #[cfg(test)]
    pub(crate) fn fft_key(&self) -> Option<u32> {
        self.fft.map(|k| k.count)
    }

    /// Become what `draw(frame, v, held)` shows; the bands that differ from before (`dirty`).
    #[inline(never)] // one new Drawn on its own frame (fw stack-frame check)
    pub fn update(&mut self, memo: &mut FftMemo, v: &Screen<'_>, held: bool) -> crate::BandMask {
        let fft = memo.key(v);
        let new = Drawn::build(v, held, fft);
        let m = dirty(self, &new);
        *self = new;
        m
    }
}

/// The bands whose drawing differs between two passes' `Drawn` (a superset: a widget's change marks
/// every band the widget may cover). Widgets confined to fixed rows mark only those (note line,
/// counter, Mask counts, segment readout, FFT label, measure readout, top-bar power symbol and
/// Run / Stop / Trig'd marks, AC trigger level marker, About panel, the menu bar's uptime / Segment
/// items); any other change marks every band (the chrome spans the screen: channel / trigger
/// markers, cursors, REF lines, a page or panel change).
pub fn dirty(old: &Drawn, new: &Drawn) -> crate::BandMask {
    use crate::{ALL_BANDS, band_mask};
    let rows = |r: (i32, i32)| band_mask(r.0, r.1);
    let mut m = 0;
    if old.note != new.note {
        m |= band_mask(note::BAND.y0, note::BAND.y1); // drawn last on every page
    }
    if old.page != new.page {
        return ALL_BANDS;
    }
    if new.page.is_test_screen() {
        return m; // a fixed picture + the note
    }
    if old.power != new.power {
        m |= rows(TOP_BAR_ROWS); // the top bar's power symbol (fresh pages)
    }
    // An overlay menu (its path, values, panels) redraws the page; a bar-only change (minute) the
    // bar rows; a segment count or time its readout row
    match new.menu.drawn_change(&old.menu) {
        menu::MenuChange::Same => {}
        menu::MenuChange::Bar => m |= rows(MENU_ROWS),
        menu::MenuChange::Seg { bar } => {
            m |= rows(readouts::SEG_ROWS) | if bar { rows(MENU_ROWS) } else { 0 };
        }
        menu::MenuChange::All => return ALL_BANDS,
    }
    m |= match (old.overlay, new.overlay) {
        (a, b) if a == b => 0,
        (Overlay::About(_), Overlay::About(_)) => band_mask(about::PANEL.y0, about::PANEL.y1),
        _ => return ALL_BANDS,
    };
    if let Page::Dmm | Page::Gen = new.page {
        let page_changed = if new.page == Page::Dmm {
            old.dmm_ui != new.dmm_ui || old.dmm_stats != new.dmm_stats
        } else {
            old.gen != new.gen || old.gen_ui != new.gen_ui || old.arb_count != new.arb_count
        };
        let overlay_user = (old.menu.is_open() || new.menu.is_open()) && old.user != new.user;
        return if page_changed || overlay_user { ALL_BANDS } else { m };
    }
    if old.shown != new.shown
        || old.split != new.split
        || old.tb != new.tb
        || old.cursors != new.cursors
        || old.cursor_focus != new.cursor_focus
        || old.fft.map(|k| k.block) != new.fft.map(|k| k.block)
        || old.refs != new.refs
        || old.user != new.user
        || old.fft_items != new.fft_items
        || old.ets != new.ets
    // the HOR cell's ETS tag (a rare change: fill -> lock -> timeout)
    {
        return ALL_BANDS;
    }
    m |= fft_text_bands(old, new);
    if old.trig_mean != new.trig_mean {
        // `main_screen::live` reads the mean only for the level marker's row (shown, so the level's
        // pixels, are equal here); the marker is inside the bands of its old and new row
        let (Some(a), Some(b)) = (old.trig_mean, new.trig_mean) else { return ALL_BANDS };
        let level = new.shown.trig_level_px;
        m |=
            main_screen::level_marker_bands(a + level) | main_screen::level_marker_bands(b + level);
    }
    if old.running != new.running || old.held != new.held || old.triggered != new.triggered {
        // the Run / Stop / Trig'd marks are drawn by the look's top bar only (fresh top_strip:
        // MainView mode / pill / running); proven per band by `dirty_covers_every_changed_band_*`
        m |= rows(TOP_BAR_ROWS);
    }
    if old.decode != new.decode {
        m |= band_mask(decode_view::ROW_TOP, decode_view::ROW_BOTTOM);
        // the event list table (shown in both: a user change returned ALL_BANDS above)
        if new.user.decode_list() && new.user.decode().on {
            m |= band_mask(event_list::PANEL.y0, event_list::PANEL.y1);
        }
    }
    if old.counter != new.counter || old.mask != new.mask {
        m |= rows(readouts::COUNTER_ROWS);
    }
    let stamp_new = old.stamp != new.stamp;
    if (stamp_new && new.trend_labels == TrendLabels::Measure)
        || old.trend_labels != new.trend_labels
    {
        m |= rows(measure_view::TREND_ROWS);
    }
    if old.meas != new.meas || (stamp_new && new.user.show() == 2) {
        // the menu is unchanged here (else All above): one readout place only the lines shown (the
        // larger of the old and new type count), not the 6-type panel
        let lines = readout_lines(old).max(readout_lines(new));
        if lines > 0 {
            m |= rows(measure_view::rows_lines(meas_bottom(&new.menu), lines));
        }
    }
    m
}

/// Text lines the measure readout of `d` occupies: 0 = nothing drawn (Show Off / no type), Stats
/// two per chosen type, All the six rows of its two columns, On one per chosen type (at most
/// `SHOWN_MAX`, as the draw functions).
fn readout_lines(d: &Drawn) -> i32 {
    let n = d.user.measures_shown().count_ones().min(measure_view::SHOWN_MAX) as i32;
    match d.user.show() {
        0 => 0,
        3 => measure_view::SHOWN_MAX as i32,
        2 => 2 * n,
        _ => n,
    }
}
