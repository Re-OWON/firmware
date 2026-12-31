//! What a pass drew, owned (`Drawn`), and which bands the next pass must redraw (`dirty`). The
//! texts of the spectrum view enter as change counts (`SpectrumTexts`).
use super::spectrum::Changes;
use super::*;
use dmm::stats::Stat;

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
/// `fft_changes`, `dmm_stats`, `decode`), not as the value:
/// `Drawn::update` holds two of these on its stack frame (fw stack-frame check: under 1 KB).
#[derive(Clone)]
pub struct Drawn {
    page: Page,
    menu: menu::Menu,
    user: menu::UserSettings,
    /// The Measure > FFT items' options (of the FFT view config).
    fft_items: scope_core::fft::MenuOptions,
    cursors: cursor::Cursors,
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
    /// The markers of the plot follow it.
    plot: main_screen::Plot,
    /// The FFT label's block (None = no label): the texts of the left side are placed by it.
    fft_block: Option<fft_label::Block>,
    /// Every FFT run may change the texts of the spectrum view.
    fft_changes: Changes,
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
#[inline(never)] // a 64-bit product, one copy
fn key_mix(h: u64, x: u64) -> u64 {
    (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)
}

/// The DMM statistics as shown (on / off and the three values, each with its own unit and decimals:
/// a change of the unit alone redraws).
fn dmm_stats_key(s: &dmm::Stats) -> u64 {
    let h = key_mix(0, u64::from(s.on));
    s.shown().iter().fold(h, |h, v| match v {
        Stat::Empty => key_mix(h, 1),
        Stat::Overload => key_mix(h, 2),
        Stat::Value(v) => {
            let shape =
                u64::from(v.unit as u8) << 16 | u64::from(v.exp) << 8 | u64::from(v.negative);
            key_mix(key_mix(key_mix(h, 3), u64::from(v.count)), shape)
        }
    })
}

/// The FFT label and the readout box of the cursor lines on the spectrum, where their texts differ
/// (`dirty`: everything else of the scope page is equal).
fn fft_text_bands(old: &Drawn, new: &Drawn) -> crate::BandMask {
    use crate::band_mask;
    let mut m = 0;
    // both have the same block, else every band is drawn
    if let Some(block) = new.fft_block {
        if old.fft_changes.label != new.fft_changes.label {
            m |= band_mask(fft_label::AXIS_TOP, block.last_row().max(fft_label::AXIS_LAST));
        } else if old.fft_changes.body != new.fft_changes.body {
            m |= band_mask(block.body_row(), block.last_row());
        }
    }
    if old.fft_changes.ranks != new.fft_changes.ranks {
        m |= old.fft_changes.rank_bands | new.fft_changes.rank_bands;
    }
    if old.fft_changes.readout != new.fft_changes.readout {
        if let Some(place) = left_texts(new).readout {
            m |= band_mask(place.rows.0, place.rows.1);
        }
    }
    m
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

impl Drawn {
    /// The owned copy of what `draw(frame, v, held)` shows.
    #[inline(never)] // its own stack frame (fw stack-frame check)
    pub fn of(v: &Screen<'_>, held: bool) -> Drawn {
        let (menu, user) = (v.menu, v.user);
        let src = user.measure_source();
        Drawn {
            page: v.page,
            menu: menu.clone(),
            user: *v.user,
            fft_items: fft_items(v.fft.cfg()),
            cursors: *v.cursors,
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
            plot: v.fft.plot(user, v.shown),
            fft_block: v.fft.label().block(),
            fft_changes: v.fft.changes(),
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

    /// Become what `draw(frame, v, held)` shows; the bands that differ from before (`dirty`).
    #[inline(never)] // one new Drawn on its own frame (fw stack-frame check)
    pub fn update(&mut self, v: &Screen<'_>, held: bool) -> crate::BandMask {
        let new = Drawn::of(v, held);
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
        || old.plot != new.plot
        || old.fft_block != new.fft_block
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
        m |= if new.plot == main_screen::Plot::Xy && new.shown.trig_channel() == ChannelId::Ch1 {
            rows(crate::main_chrome::XY_MARKER_ROWS)
        } else {
            main_screen::level_marker_bands(a + level) | main_screen::level_marker_bands(b + level)
        };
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
        let lines = left_texts(old).measure_lines.max(left_texts(new).measure_lines);
        if lines > 0 {
            m |= rows(measure_view::rows_lines(meas_bottom(&new.menu), lines));
        }
    }
    m
}

/// The places of the texts of `d`. Without the Math label, which can only take lines from the
/// measurements: the rows of a change are never too few.
fn left_texts(d: &Drawn) -> main_screen::LeftTexts {
    main_screen::left_texts(
        (&d.user, &d.shown),
        &d.cursors,
        d.fft_block,
        &d.refs,
        meas_bottom(&d.menu),
    )
}
