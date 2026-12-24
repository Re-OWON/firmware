//! What a pass drew, owned (`Drawn`), and which bands the next pass must redraw (`dirty`). The FFT
//! label enters as a change key, kept from pass to pass by `FftMemo`.
use super::*;

/// The About panel as `draw` shows it, owned (the strings as a hash, the time to the minute it
/// prints).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayDrawn {
    None,
    About { text: u32, image_id: u16, v3: Option<(u16, u16)>, on_min: u64 },
    Image(fpga_image::ImageNote),
}

/// What a `Screen` drew, owned: every input of `draw` by value (the band sweep keeps the last one
/// and marks the bands `dirty` against the next). Values `draw` reads only in part are kept as that
/// part (the power symbol's bars, the AC trigger mean only while the trigger is AC coupled, the
/// About time to the minute). A view that is a big value (the measure readout, the FFT label with
/// its peak table, the DMM statistics; the S7 Bode and event list views likewise) is kept as a
/// change key of at most 8 B (`Drawn::fft`, `dmm_stats`, `meas`; `key_mix`), not as the value:
/// `Drawn::update` holds two of these on its stack frame (fw stack-frame check, frame <= 960 B).
#[derive(Clone)]
pub struct Drawn {
    page: Page,
    menu: menu::Menu,
    user: menu::UserSettings,
    /// The Measure > FFT items' options (of the FFT view config).
    fft_items: fpgamap::fft::MenuOptions,
    cursors: cursor::Cursors,
    shown: Setup,
    running: bool,
    /// running && held (the STOP marker).
    held: bool,
    cursor_focus: bool,
    gen: gen_screen::GenSettings,
    gen_ui: gen_screen::GenUi,
    /// The DMM session without its statistics (`dmm_stats`).
    dmm_ui: dmm::Session,
    /// Change key of the DMM Min / Max / Average statistics (`dmm_stats_key`).
    dmm_stats: u64,
    /// (counter source, its value) while Counter is on.
    counter: Option<(usize, Option<u64>)>,
    /// The Mask readout's (failed, tested).
    mask: Option<(u32, u32)>,
    /// Change key of the measure readout's values (None = the other channel's, drawn as '-').
    meas: Option<u64>,
    /// The statistics' change stamp: read while Show = Stats (the readout) or Trend is on (its min
    /// / max labels); one field for both (the user settings, equal when it is compared, say which
    /// of them applies).
    stamp: u32,
    /// The top bar's power symbol as shown (bars, USB, low-battery off and warn), so any shown
    /// change marks the bar.
    power: main_screen::PowerShown,
    triggered: bool,
    /// The ETS state (the HOR cell's tag, `Screen::ets`).
    ets: fpgamap::hold::EtsState,
    /// The AC trigger reference (None = DC trigger: the marker follows the channel position).
    trig_mean: Option<i32>,
    /// Change key of the FFT label with its peak table (`FftLabel::key`; None = no label).
    fft: Option<u64>,
    /// The decode job's change stamp (Decoded::stamp) and the list length (the bus row's bands)
    decode: (u32, usize, Option<&'static str>),
    refs: refs::RefShown,
    overlay: OverlayDrawn,
    note: note::Note,
}

/// One step of a change key: `x` folded into `h` (a multiply-rotate hash; equal inputs give equal
/// keys, unequal ones differ except for a 2^-64 collision, which would only delay a redraw to the
/// next change).
fn key_mix(h: u64, x: u64) -> u64 {
    (h ^ x).wrapping_mul(0x9E37_79B9_7F4A_7C15).rotate_left(29)
}

/// The DMM statistics as shown (on / off and the three values).
fn dmm_stats_key(s: &dmm::Stats) -> u64 {
    let h = key_mix(0, u64::from(s.on));
    match s.values() {
        None => h,
        Some((min, max, avg)) => key_mix(
            key_mix(key_mix(key_mix(h, 1), u64::from(min as u32)), u64::from(max as u32)),
            u64::from(avg as u32),
        ),
    }
}

/// The measure readout's values.
fn meas_key(m: &[Option<fpgamap::measure::Value>; fpgamap::measure::Kind::COUNT]) -> u64 {
    use fpgamap::measure::Value;
    m.iter().fold(0, |h, v| match *v {
        None => key_mix(h, 0),
        Some(Value::Uv(x)) => key_mix(key_mix(h, 1), x as u64),
        Some(Value::Ps(x)) => key_mix(key_mix(h, 2), x),
        Some(Value::MilliHz(x)) => key_mix(key_mix(h, 3), x),
        Some(Value::MilliDb(x)) => key_mix(key_mix(h, 4), x as u64),
        Some(Value::MilliDeg(x)) => key_mix(key_mix(h, 5), x as u64),
        Some(Value::SignedPs(x)) => key_mix(key_mix(h, 6), x as u64),
        Some(Value::Permille(x)) => key_mix(key_mix(h, 7), x as u64),
    })
}

fn fnv(h: u32, s: &str) -> u32 {
    s.bytes().fold(h, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193)) ^ 0xFF
}

/// The last pass's label inputs and the key they gave, kept beside the kept `Drawn`
/// (`Drawn::update`): building the label (`fft_label`: soft u64 divisions, ui is opt-level z) took
/// ~40 % of an update's instructions in an FFT view at 100 us/div (unit measurement), while the
/// inputs repeat pass after pass. Equal inputs (exact compare, the shown tenths of dB included)
/// give the same key, so the key is taken from here; a changed input rebuilds it. The inputs the
/// label reads are packed once into plain words (`memo_inputs`, the peak table's included),
/// compared and copied as one array (flash: no derived compare chains of the Option / enum inputs).
/// No FFT config = no label = key None, nothing kept.
pub struct FftMemo(Option<MemoState>);

/// What `FftMemo` keeps once a label key was asked for (None until then: a `Sweep` starts with one
/// tag store, not 80 zero bytes).
struct MemoState {
    /// `memo_inputs` of the last built key; all zero = nothing built yet (a packing has
    /// `MEMO_VALID` set).
    inputs: [u32; MEMO_WORDS],
    key: Option<u64>,
}

/// Words of `memo_inputs`: 7 of the label's own inputs, then the peak table's.
const MEMO_WORDS: usize = 7 + fpgamap::fft_peaks::PeakTable::WORDS;
/// Set in every packing (word 1): a fresh memo (all zero) never equals one.
const MEMO_VALID: u32 = 1 << 4;

/// Every input `fft_label_of` reads, packed into words (equal words = equal inputs: each value in
/// full width or, an enum / bool, in bits no other value shares). Read by the label (`fft_label`,
/// `fft_label::FftLabel::new` / `set_lanes` / `set_table`, `dbv_label`) and so packed:
/// - shown `Setup`: the sample rate (`Setup::acq().rate_milli_sps()` = `Acq::rate_index` of the
///   time base, the record depth and the channels on, so those raw fields), the channels on (lanes)
///   and their ranges (dBV level offset);
/// - view config: on, window, the source's kind (CH1 / CH2 / Math / CH1+CH2; not the CH1+CH2 turn),
///   size (N), zoom and start bin (span), dBV (marker, mode, averaging, linear, reference, gain and
///   Peaks are not read: the table is its own input);
/// - the shown peak (`fft_label::shown_peak`: all the label takes of the run's peak), the lane
///   peaks (presence kept: the label tests it), the probe factors (dBV level offset), the table's
///   lane (0 = no table; the lane is 0 or 1, `fft_table`) and the table (`PeakTable::words`; zero
///   without one).
// one body of plain loads and stores into `out` (inlined into `FftMemo::key`, opt-level z spills
// the loads)
#[inline(never)]
fn memo_inputs(
    v: &Screen<'_>,
    cfg: &fpgamap::fft::Fft,
    probe: [u16; 2],
    out: &mut [u32; MEMO_WORDS],
) {
    use fpgamap::fft::Source;
    let (s, b) = (v.shown, |x: bool| u32::from(x));
    let source = match cfg.source {
        Source::Ch1 => 0,
        Source::Ch2 => 1,
        Source::Math => 2,
        Source::Both { .. } => 3,
    };
    let pair = |bin: u16, code: i16| u32::from(bin) | u32::from(code as u16) << 16;
    let lane = |l: Option<(u16, i16)>| l.map_or(0, |(bin, code)| pair(bin, code));
    let (peak_bin, peak_code) = fft_label::shown_peak(v.fft_peak);
    let table = match &v.fft_table {
        Some((lane, t)) => {
            if let Some(w) = out.last_chunk_mut() {
                *w = t.words();
            }
            1 + *lane as u32
        }
        None => 0,
    };
    out[0] = u32::from(s.tb)
        | (s.depth as u32) << 8
        | u32::from(s.ch[0].range) << 16
        | u32::from(s.ch[1].range) << 24;
    out[1] = b(s.ch[0].on)
        | b(s.ch[1].on) << 1
        | b(cfg.on) << 2
        | b(cfg.dbv) << 3
        | MEMO_VALID
        | (cfg.window as u32) << 8
        | source << 12
        | (cfg.size as u32) << 16
        | u32::from(cfg.zoom) << 24;
    out[2] = u32::from(cfg.start_bin)
        | table << 16
        | b(v.fft_lanes[0].is_some()) << 24
        | b(v.fft_lanes[1].is_some()) << 25;
    out[3] = pair(peak_bin, peak_code);
    out[4] = lane(v.fft_lanes[0]);
    out[5] = lane(v.fft_lanes[1]);
    out[6] = u32::from(probe[0]) | u32::from(probe[1]) << 16;
}

impl FftMemo {
    /// Nothing valid yet: the first `key` builds the label (const: no runtime init code in the
    /// sweep).
    pub const fn new() -> Self {
        FftMemo(None)
    }

    /// The FFT label's change key of this pass (None = no label; the whole label is built for it),
    /// from the memo when this pass's label inputs equal the last pass's. The one place the key is
    /// built.
    // its own stack frame (fw stack-frame check): beside `Drawn::build`, not under
    // `Drawn::update`'s new Drawn
    #[inline(never)]
    fn key(&mut self, v: &Screen<'_>) -> Option<u64> {
        let probe = probes(v.user);
        let mut inputs = [0; MEMO_WORDS];
        memo_inputs(v, v.fft_cfg.as_ref()?, probe, &mut inputs);
        let m = self.0.get_or_insert(MemoState { inputs: [0; MEMO_WORDS], key: None });
        if inputs != m.inputs {
            m.inputs = inputs;
            m.key = fft_label_of(v.shown, v.fft_cfg, v.fft_peak, v.fft_lanes, probe, v.fft_table)
                .map(|l| l.key());
        }
        m.key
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
    fn build(v: &Screen<'_>, held: bool, fft: Option<u64>) -> Drawn {
        let (menu, user) = (v.menu, v.user);
        let src = user.measure_source();
        let trig_src = v.shown.trig_source as usize & 1;
        Drawn {
            page: v.page,
            menu: menu.clone(),
            user: *v.user,
            fft_items: fft_items(v.fft_cfg),
            cursors: *v.cursors,
            shown: *v.shown,
            running: v.running,
            held: v.running && held,
            cursor_focus: v.cursor_focus,
            gen: *v.gen,
            gen_ui: *v.gen_ui,
            dmm_ui: v.dmm_ui.without_stats(),
            dmm_stats: dmm_stats_key(&v.dmm_ui.stats),
            counter: (user.get(menu::Setting::Counter) == 1).then_some((trig_src, v.counter_freq)),
            mask: v.mask,
            meas: (v.meas_values.0 == src).then(|| meas_key(&v.meas_values.1)),
            stamp: v.meas_stats.shown_stamp(),
            power: main_screen::PowerShown::of(v.power),
            triggered: v.triggered,
            ets: v.ets,
            trig_mean: (user.get(menu::Setting::TriggerCoupling) == 1)
                .then_some(v.trig_means[v.shown.trig_channel()]),
            fft,
            decode: (
                v.decode.stamp,
                decode_len_key(v, v.running && held),
                decode_view::idle_text(v.decode.idle),
            ),
            refs: v.refs,
            overlay: match v.overlay {
                Overlay::None => OverlayDrawn::None,
                Overlay::About(a) => OverlayDrawn::About {
                    text: fnv(fnv(fnv(0x811C_9DC5, a.model), a.serial), a.firmware),
                    image_id: a.image_id,
                    v3: a.v3,
                    on_min: a.on_ms / 60_000,
                },
                Overlay::Image(n) => OverlayDrawn::Image(n),
            },
            note: *v.note,
        }
    }

    /// The FFT label's change key (None = no label); for the tests.
    #[cfg(test)]
    pub(crate) fn fft_key(&self) -> Option<u64> {
        self.fft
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
/// counter, measure readout, top-bar power symbol and Run / Stop / Trig'd marks, About panel, the
/// menu bar's uptime / update items); any other change marks every band (the chrome spans the
/// screen: channel / trigger markers, cursors, REF lines, a page or panel change).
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
    if matches!(new.page, Page::Test(n) if n < screens::ALL.len()) {
        return m; // a fixed picture + the note
    }
    if old.power != new.power {
        m |= rows(TOP_BAR_ROWS); // the top bar's power symbol (fresh pages)
    }
    // An overlay menu (its path, values, panels) redraws the page; a bar-only change (minute) the
    // bar rows
    match new.menu.drawn_change(&old.menu) {
        menu::MenuChange::Same => {}
        menu::MenuChange::Bar => m |= rows(MENU_ROWS),
        menu::MenuChange::All => return ALL_BANDS,
    }
    m |= match (old.overlay, new.overlay) {
        (a, b) if a == b => 0,
        (OverlayDrawn::About { .. }, OverlayDrawn::About { .. }) => {
            band_mask(about::PANEL.y0, about::PANEL.y1)
        }
        _ => return ALL_BANDS,
    };
    if let Page::Dmm | Page::Gen = new.page {
        let page_changed = if new.page == Page::Dmm {
            old.dmm_ui != new.dmm_ui || old.dmm_stats != new.dmm_stats
        } else {
            old.gen != new.gen || old.gen_ui != new.gen_ui
        };
        let overlay_user = (old.menu.is_open() || new.menu.is_open()) && old.user != new.user;
        return if page_changed || overlay_user { ALL_BANDS } else { m };
    }
    if old.shown != new.shown
        || old.cursors != new.cursors
        || old.cursor_focus != new.cursor_focus
        || old.trig_mean != new.trig_mean
        || old.fft != new.fft
        || old.refs != new.refs
        || old.user != new.user
        || old.fft_items != new.fft_items
    {
        return ALL_BANDS;
    }
    if old.ets != new.ets {
        // the HOR cell's ETS tag (fresh look; a rare change: fill -> lock -> timeout)
        return ALL_BANDS;
    }
    if old.running != new.running || old.held != new.held || old.triggered != new.triggered {
        // the Run / Stop / Trig'd marks are drawn by the look's top bar only (fresh top_strip:
        // MainView mode / pill / running); proven per band by `dirty_covers_every_changed_band_*`
        m |= rows(TOP_BAR_ROWS);
    }
    if old.decode != new.decode {
        m |= band_mask(decode_view::ROW_TOP, decode_view::ROW_BOTTOM);
        // the event list table (shown in both: a user change returned ALL_BANDS above)
        if new.user.decode_list() && fpgamap::decode_menu::is_on(new.user.decode()) {
            m |= band_mask(event_list::PANEL.y0, event_list::PANEL.y1);
        }
    }
    if old.counter != new.counter || old.mask != new.mask {
        m |= rows(measure_view::COUNTER_ROWS);
    }
    let stamp_new = old.stamp != new.stamp;
    if stamp_new && new.user.trend() {
        m |= rows(measure_view::TREND_ROWS);
    }
    if old.meas != new.meas || (stamp_new && new.user.show() == 2) {
        // the menu is unchanged here (else All above): one readout place
        // only the lines shown (the larger of the old and new type count), not the 6-type panel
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
