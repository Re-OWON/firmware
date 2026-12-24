//! The product screen as one value: `Screen` (plain data the firmware fills from its state) and `draw` (the whole
//! frame in its z-order). The host renderer (mcu/host `--product`) draws through the same call, so a host PNG is the
//! screen the unit shows for the same values.

use crate::Frame;
use crate::{
    about, cursor, decode_view, dmm_screen, event_list, fft_label, fpga_image, gen_screen,
    main_screen, measure_view, menu, note, refs, screens,
};
use fpgamap::start::Setup;

/// Which screen the pass shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The `SCREEN n` test screen (index into `screens::ALL`; out of range = the live screen of `Page::Scope`).
    Test(usize),
    Dmm,
    Gen,
    /// The scope screen (live values + menu bar).
    Scope,
}

/// The panel over the scope screen's lower right (the About page takes precedence over the image-mismatch panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay<'a> {
    None,
    About(about::About<'a>),
    /// Not the app's FPGA image (or none): scope functions refused, this panel says why.
    Image(fpga_image::ImageNote),
}

/// THE page rule (fw `pass::screen::with_screen` and the note reader `pass::notes::shown_note`): a `SCREEN n` test
/// screen in range (index into `screens::ALL`) beats the mode's page; none or out of range = the mode's live page.
pub fn page(test_screen: Option<usize>, mode: fpgamap::instrument::Mode) -> Page {
    use fpgamap::instrument::Mode;
    match test_screen.filter(|&n| n < screens::ALL.len()) {
        Some(n) => Page::Test(n),
        None => match mode {
            Mode::Dmm => Page::Dmm,
            Mode::Gen => Page::Gen,
            Mode::Osc => Page::Scope,
        },
    }
}

/// Which panel the overlay rule (`overlay_kind`) shows, before the About input is built (only when About shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    None,
    About,
    Image(fpga_image::ImageNote),
}

/// THE overlay rule (fw `pass::screen::with_screen` and the `SETUP2?` / `SETUP3?` code `pass::image::overlay_code`):
/// the About page (key) beats the image-mismatch panel. `image` (the panel of the last image load, None = the app's
/// image) is not asked while About is open.
pub fn overlay_kind(
    about_open: bool,
    image: impl FnOnce() -> Option<fpga_image::ImageNote>,
) -> OverlayKind {
    if about_open {
        OverlayKind::About
    } else {
        image().map_or(OverlayKind::None, OverlayKind::Image)
    }
}

impl OverlayKind {
    /// The console code: 0 none, 1 About, 2 image panel.
    pub fn code(self) -> u8 {
        match self {
            OverlayKind::None => 0,
            OverlayKind::About => 1,
            OverlayKind::Image(_) => 2,
        }
    }

    /// The panel `draw` shows; `about` builds the About input (called only for About).
    pub fn overlay<'a>(self, about: impl FnOnce() -> about::About<'a>) -> Overlay<'a> {
        match self {
            OverlayKind::None => Overlay::None,
            OverlayKind::About => Overlay::About(about()),
            OverlayKind::Image(n) => Overlay::Image(n),
        }
    }
}

/// Everything `draw` reads (the fw fills it from its owners, the host from fixed values).
#[derive(Clone, Copy)]
pub struct Screen<'a> {
    pub page: Page,
    pub menu: &'a menu::Menu,
    /// The user's option values, measures and decode options the menu and the readouts show.
    pub user: &'a menu::UserSettings,
    pub cursors: &'a cursor::Cursors,
    /// The setup the chrome shows: the running one, else the user's (not the defaults while no acquisition runs).
    pub shown: &'a Setup,
    /// An acquisition setup is running (run marker, held state).
    pub running: bool,
    /// The key focus is on the cursors (the active cursor line is drawn solid).
    pub cursor_focus: bool,
    pub gen: &'a gen_screen::GenSettings,
    pub gen_ui: &'a gen_screen::GenUi,
    /// The loaded file table of the GEN preview (fw: files::arb::ArbLoad::preview).
    pub arb_table: &'a fpgamap::gen::TablePreview,
    /// The preview curve of the shown setting, filled before the band draw (fw: UiState::gen_preview,
    /// `PreviewCache::update` each pass); a cache of another setting is not read (the band draw then fills its own).
    pub gen_preview: &'a gen_screen::PreviewCache,
    pub dmm_ui: &'a dmm::Session,
    /// Frequency counter of the trigger source (None = '-': not yet measured, other source, or no acquisition).
    pub counter_freq: Option<u64>,
    /// Hold = Mask running: (failed, tested) for the readout "Mask <failed>/<tested>".
    pub mask: Option<(u32, u32)>,
    /// (source channel of the values, values of its 12 measure kinds)
    pub meas_values: &'a (usize, [Option<fpgamap::measure::Value>; fpgamap::measure::Kind::COUNT]),
    /// The statistics of the Source's 12 kinds (Show = Stats).
    pub meas_stats: &'a fpgamap::measure::Stats,
    pub power: main_screen::PowerInput,
    pub triggered: bool,
    pub trig_means: [i32; 2],
    /// The Acquisition ETS state of the shadow's Hold (Shadow::ets_state; Off while Sample / Peak / HiRes).
    pub ets: fpgamap::hold::EtsState,
    pub fft_cfg: Option<fpgamap::fft::Fft>,
    /// Last finished FFT run's peak ((bin, code), of the shown view).
    pub fft_peak: Option<((u16, i16), bool)>,
    /// The peak of each CH1+CH2 view trace (Shadow::fft_lane_peaks).
    pub fft_lanes: [Option<(u16, i16)>; 2],
    /// The peak table of the label (the lane's channel index, table; `fft_table`); None = the Peaks item is off.
    pub fft_table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
    pub refs: refs::RefShown,
    pub overlay: Overlay<'a>,
    /// The note line, drawn last in every page.
    pub note: &'a note::Note,
    /// The held record's decoded bytes of the shown window, their window samples per plot column x 256
    /// (fpgamap::decode_job::DecodeJob::entries) and the job's change stamp (the bus row's redraw).
    pub decode: Decoded<'a>,
}

/// The decode list the bus row draws (`NONE` = no list: RUN, decode Off, a decode not finished).
#[derive(Clone, Copy, Debug)]
pub struct Decoded<'a> {
    pub entries: &'a [fpgamap::decode_uart::Entry],
    /// Entry indices count from the window's first sample (span first = 0).
    pub per_px_q8: u32,
    pub stamp: u32,
    /// Why the job has no key (the last decode pass; None = it has one): the bus row's reason text.
    pub idle: Option<fpgamap::decode_job::Idle>,
    /// The event list's page (DecodeJob::page; None = no list key or decoding): the table (event_list).
    pub page: Option<fpgamap::decode_job::Page<'a>>,
}

impl Decoded<'_> {
    pub const NONE: Decoded<'static> =
        Decoded { entries: &[], per_px_q8: 256, stamp: 0, idle: None, page: None };
}

// Each widget view is built on its own frame, so screen::draw stays <= 1024 B (fw stack-frame check)
#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_dmm(frame: &mut Frame, v: &Screen<'_>) {
    dmm_screen::draw(
        frame,
        &dmm_screen::view(v.dmm_ui).with_power(main_screen::PowerShown::of(v.power)),
    );
}

#[inline(never)] // own stack frame (fw stack-frame check); cold flash (fw memory.x cold block)
fn draw_gen(frame: &mut Frame, v: &Screen<'_>) {
    // Only the rows of this band are formatted
    // the preview curve from the cache (no gen::Sampler::at in the band draw)
    let view = gen_screen::view_in(v.gen, v.gen_ui, frame, v.menu.is_open())
        .with_power(main_screen::PowerShown::of(v.power));
    gen_screen::draw_cached(frame, &view, v.arb_table, v.gen_preview);
}

#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_decode(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    decode_view::draw(
        frame,
        &decode_view::view(v.menu, v.user, v.decode.entries, v.decode.idle, v.decode.per_px_q8),
    );
    if let Some(l) = list_view(v, held) {
        event_list::draw(frame, &l);
    }
}

/// The event list table's view of `v` (Measure > Decode List on; menu open or closed: its keys are the arrows); `held` =
/// `draw`'s run-and-held state (no table in RUN: event_list::view).
fn list_view<'a>(v: &Screen<'a>, held: bool) -> Option<event_list::ListView<'a>> {
    let trig_sample = if held && v.user.decode_list() { v.shown.acq().trig_sample() } else { 0 };
    event_list::view(
        v.user,
        held,
        v.menu.list_cursor(),
        v.decode.page,
        v.decode.idle == Some(fpgamap::decode_job::Idle::Rate),
        trig_sample,
    )
}

/// The bus row's and the table's redraw key in one word (Drawn::decode): the bus row's entry count (<= MAX_ENTRIES), and
/// with the table shown its selection + 1 and whether its page is done (the job's stamp covers the page's content); 0 = no
/// table (RUN <-> STOP changes the key: the panel bands redraw). `held` = `draw`'s run-and-held state.
fn decode_len_key(v: &Screen<'_>, held: bool) -> usize {
    let list = event_list::drawn_key(&list_view(v, held))
        .map_or(0, |(sel, done)| ((sel as usize + 1) << 1) | usize::from(done.is_some()));
    v.decode.entries.len() | (list << 8)
}

#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_menu(frame: &mut Frame, v: &Screen<'_>) {
    menu::draw(frame, &menu::view(v.menu, v.user, fft_items(v.fft_cfg)));
}

/// The texts of the status cells (the bottom-bar group, whatever rows the cells are drawn on; `TextBlocks::in_band` keys it
/// on the closed-menu rows 223..238).
const CELL_TEXTS: main_screen::TextBlocks =
    main_screen::TextBlocks { top_bar: false, bottom_bar: true };

/// The look's status cells of an open menu (`main_screen::menu_cells`, `MENU_CELLS`) from the same
/// live view as the main screen, rebuilt here so `draw` keeps no MainView over its later stages (stack frame). `held` =
/// `draw`'s run-and-held state.
#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_menu_cells(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    if !main_screen::MENU_CELLS
        || !v.menu.is_open()
        || !frame.rows_hit(menu::BAR_TOP, crate::HEIGHT as i32 - 1)
    {
        return;
    }
    let mut text = main_screen::LiveText::new();
    let live = scope_live(v, held, &mut text, CELL_TEXTS);
    main_screen::menu_cells(frame, &main_screen::MainView { menu_open: true, ..live });
}

/// The live view of the scope screen `v` (`live_input` + `main_screen::live`) with the texts of `blocks` into `text`.
#[inline(always)]
fn scope_live<'a>(
    v: &Screen<'_>,
    held: bool,
    text: &'a mut main_screen::LiveText,
    blocks: main_screen::TextBlocks,
) -> main_screen::MainView<'a> {
    let run = RunMarks { started: v.running, held, triggered: v.triggered };
    let mut inp = live_input(v.menu, v.user, v.shown, run, v.power, v.trig_means);
    // ETS chosen: the shadow's state (Off = not yet started: filling)
    if inp.ets != fpgamap::hold::EtsState::Off && v.ets != fpgamap::hold::EtsState::Off {
        inp.ets = v.ets;
    }
    main_screen::live(&inp, text, blocks)
}

/// The whole screen into `frame` (one band; the caller sweeps the bands). `held` = the record is held (STOP marker).
#[inline(never)] // its own stack frame (the fw checks every frame <= 1024 B), not folded into the fw caller
pub fn draw(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    let Screen { menu, user, cursors, shown, .. } = *v;
    match v.page {
        Page::Test(n) if n < screens::ALL.len() => (screens::ALL[n].1)(frame),
        // The Save / System menu opens over the soft-key rows of the DMM and GEN screens
        Page::Dmm => {
            draw_dmm(frame, v);
            draw_menu(frame, v);
        }
        Page::Gen => {
            draw_gen(frame, v);
            draw_menu(frame, v);
        }
        Page::Test(_) | Page::Scope => {
            let mut text = main_screen::LiveText::new();
            let held = v.running && held;
            let live = scope_live(v, held, &mut text, main_screen::TextBlocks::in_band(frame));
            main_screen::draw(frame, &main_screen::MainView { menu_open: menu.is_open(), ..live });
            let cursor_kind = cursor::Kind::from_menu(user);
            // The FFT label (rows 33..56, 33..68 with both spectra; top right) + the range text under M:, before the cursors (drawn last)
            // the range text and the REF info lines stack below the readout box
            let (range_top, ref_top) =
                left_tops(user, cursors, v.fft_cfg.is_some_and(|f| f.on), &v.refs);
            let label =
                fft_label_of(shown, v.fft_cfg, v.fft_peak, v.fft_lanes, probes(user), v.fft_table);
            fft_label::draw(frame, label.as_ref(), range_top);
            let math_label = math_label(user, shown, v.fft_cfg.is_some_and(|f| f.on));
            fft_label::draw_math(
                frame,
                fpgamap::chan_math::MATH_OPTIONS[user.math() as usize],
                math_label,
                user.probe_amp(0) && user.probe_amp(1),
            );
            // A readout box dodged to the top right starts below the label block's last row
            // the active cursor line solid + labelled, the inactive one dashed
            cursor::draw_stacked(
                frame,
                cursors,
                cursor_kind,
                &cursor_scale(user, shown),
                user.get(menu::Setting::CursorActive),
                v.cursor_focus,
                fft_label::last_row(label.as_ref(), math_label.is_some()),
            );
            // 8.x-REF the REF info lines upper left, below the cursor readout box and the FFT range text
            let refs = &v.refs;
            if refs.mask() != 0 || refs.missing().is_some() {
                main_screen::ref_info(frame, refs, ref_top);
            }
            // automatic measurement readout, lower left, above the menu bar while it is open.
            let src = user.measure_source();
            let (values_ch, values) = v.meas_values;
            let view = measure_view::MeasureView {
                mask: user.measures_shown(),
                ch: src,
                // Values of the other channel (Source just changed) = '-' until the next refresh.
                values: (*values_ch == src).then_some(values),
                probe: user.measure_probe(),
            };
            match user.show() {
                2 => measure_view::draw_stats(frame, &view, v.meas_stats, meas_bottom(menu)),
                3 => measure_view::draw_all(frame, &view, meas_bottom(menu)),
                _ => measure_view::draw(frame, &view, meas_bottom(menu)),
            }
            if user.trend() {
                measure_view::draw_trend_labels(
                    frame,
                    user.measures(),
                    v.meas_stats,
                    user.measure_probe(),
                );
            }
            if let Some((failed, tested)) = v.mask {
                measure_view::draw_mask(frame, failed, tested);
            }
            // "Seg k/N" while filling, "k/N +t" while held (nothing with one segment)
            measure_view::draw_seg(frame, menu.segments());
            if user.get(menu::Setting::Counter) == 1 {
                // the trigger source's frequency counter (top right); '-' until the next refresh.
                measure_view::draw_counter(frame, shown.trig_source as usize & 1, v.counter_freq);
            }
            // The decode bus row (label only while the entry list is empty; feeds it from the held record);
            // not drawn while a menu is open
            draw_decode(frame, v, held);
            draw_menu_cells(frame, v, held); // the fresh status cells above the menu tray (after cursors, readouts)
            draw_menu(frame, v);
            menu::selfcal_panel(frame, menu.selfcal_running()); // the running Self-cal's panel (any key cancels)
        }
    }
    // About / the image-mismatch panel over every live page: the next key closes it on every page (key_route)
    if !matches!(v.page, Page::Test(n) if n < screens::ALL.len()) {
        match v.overlay {
            Overlay::About(a) => about::draw(frame, &a),
            Overlay::Image(n) => fpga_image::draw(frame, &n),
            Overlay::None => {}
        }
    }
    // the note line last, in every mode (it covers the trigger-time marker while shown)
    v.note.draw(frame);
}

/// The menu bar rows (bar + its boxes, to the screen bottom; fresh: from the menu tab, incl. the status cells it moves).
pub const MENU_ROWS: (i32, i32) = (menu::BAR_TOP, crate::HEIGHT as i32 - 1);
/// The top bar rows (battery / external power symbol).
pub const TOP_BAR_ROWS: (i32, i32) = (0, crate::draw::KEY_AREA.y0 - 1);

/// The About panel as `draw` shows it, owned (the strings as a hash, the time to the minute it prints).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayDrawn {
    None,
    About { text: u32, image_id: u16, v3: Option<(u16, u16)>, on_min: u64 },
    Image(fpga_image::ImageNote),
}

/// What a `Screen` drew, owned: every input of `draw` by value (the band sweep keeps the last one and marks the bands
/// `dirty` against the next). Values `draw` reads only in part are kept as that part (the power
/// symbol's bars, the AC trigger mean only while the trigger is AC coupled, the About time to the minute).
/// A view that is a big value (the measure readout, the FFT label with its peak table, the DMM statistics; the S7 Bode and event
/// list views likewise) is kept as a change key of at most 8 B (`Drawn::fft`, `dmm_stats`, `meas`; `key_mix`), not
/// as the value: `Drawn::update` holds two of these on its stack frame (fw stack-frame check, frame <= 960 B).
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
    /// The statistics' change stamp: read while Show = Stats (the readout) or Trend is on (its min / max labels); one
    /// field for both (the user settings, equal when it is compared, say which of them applies).
    stamp: u32,
    /// The top bar's power symbol as shown (bars, USB, low-battery off and warn), so any shown change marks the bar.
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

/// One step of a change key: `x` folded into `h` (a multiply-rotate hash; equal inputs give equal keys, unequal ones
/// differ except for a 2^-64 collision, which would only delay a redraw to the next change).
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

/// The last pass's label inputs and the key they gave, kept beside the kept `Drawn` (`Drawn::update`): building the label
/// (`fft_label`: soft u64 divisions, ui is opt-level z) took ~40 % of an update's instructions in an FFT view at
/// 100 us/div (unit measurement), while the inputs repeat pass after pass. Equal inputs (exact compare, the shown tenths of dB
/// included) give the same key, so the key is taken from here; a changed input rebuilds it. The inputs the label reads are
/// packed once into plain words (`memo_inputs`, the peak table's included), compared and copied as one array (flash: no
/// derived compare chains of the Option / enum inputs). No FFT config = no label = key None, nothing kept.
pub struct FftMemo(Option<MemoState>);

/// What `FftMemo` keeps once a label key was asked for (None until then: a `Sweep` starts with one tag store, not 80 zero bytes).
struct MemoState {
    /// `memo_inputs` of the last built key; all zero = nothing built yet (a packing has `MEMO_VALID` set).
    inputs: [u32; MEMO_WORDS],
    key: Option<u64>,
}

/// Words of `memo_inputs`: 7 of the label's own inputs, then the peak table's.
const MEMO_WORDS: usize = 7 + fpgamap::fft_peaks::PeakTable::WORDS;
/// Set in every packing (word 1): a fresh memo (all zero) never equals one.
const MEMO_VALID: u32 = 1 << 4;

/// Every input `fft_label_of` reads, packed into words (equal words = equal inputs: each value in full width or, an enum /
/// bool, in bits no other value shares). Read by the label (`fft_label`, `fft_label::FftLabel::new` / `set_lanes` /
/// `set_table`, `dbv_label`) and so packed:
/// - shown `Setup`: the sample rate (`Setup::acq().rate_milli_sps()` = `Acq::rate_index` of the time base, the record depth
///   and the channels on, so those raw fields), the channels on (lanes) and their ranges (dBV level offset);
/// - view config: on, window, the source's kind (CH1 / CH2 / Math / CH1+CH2; not the CH1+CH2 turn), size (N), zoom and
///   start bin (span), dBV (marker, mode, averaging, linear, reference, gain and Peaks are not read: the table is its own
///   input);
/// - the shown peak (`fft_label::shown_peak`: all the label takes of the run's peak), the lane peaks (presence kept: the
///   label tests it), the probe factors (dBV level offset), the table's lane (0 = no table; the lane is 0 or 1,
///   `fft_table`) and the table (`PeakTable::words`; zero without one).
#[inline(never)] // one body of plain loads and stores into `out` (inlined into `FftMemo::key`, opt-level z spills the loads)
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
    /// Nothing valid yet: the first `key` builds the label (const: no runtime init code in the sweep).
    pub const fn new() -> Self {
        FftMemo(None)
    }

    /// The FFT label's change key of this pass (None = no label; the whole label is built for it), from the memo when this pass's
    /// label inputs equal the last pass's. The one place the key is built.
    #[inline(never)] // its own stack frame (fw stack-frame check): beside `Drawn::build`, not under `Drawn::update`'s new Drawn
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

    /// `of` with the FFT label's key taken through `memo` (the first pass of a `Sweep`: its memo then holds that pass's inputs).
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

/// The bands whose drawing differs between two passes' `Drawn` (a superset: a widget's change marks every band the
/// widget may cover). Widgets confined to fixed rows mark only those (note line, counter, measure readout, top-bar
/// power symbol and Run / Stop / Trig'd marks, About panel, the menu bar's uptime / update items); any other change marks every band (the chrome
/// spans the screen: channel / trigger markers, cursors, REF lines, a page or panel change).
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
    // An overlay menu (its path, values, panels) redraws the page; a bar-only change (minute) the bar rows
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

/// Text lines the measure readout of `d` occupies: 0 = nothing drawn (Show Off / no type), Stats two per chosen type,
/// All the six rows of its two columns, On one per chosen type (at most `SHOWN_MAX`, as the draw functions).
fn readout_lines(d: &Drawn) -> i32 {
    let n = d.user.measures_shown().count_ones().min(measure_view::SHOWN_MAX) as i32;
    match d.user.show() {
        0 => 0,
        3 => measure_view::SHOWN_MAX as i32,
        2 => 2 * n,
        _ => n,
    }
}

/// The measurement readout's last row (above the open menu bar or, fresh, its tab, else above the trace area bottom).
pub fn meas_bottom(menu: &menu::Menu) -> i32 {
    if menu.is_open() { menu::BAR_TOP - 2 } else { cursor::ROW_MAX - 1 }
}

/// (first row of the FFT range box, first row of the first REF info line) of a screen (main_screen::left_stack of the
/// cursor readout rows, FFT on, the REF lines shown).
pub fn left_tops(
    user: &menu::UserSettings,
    cursors: &cursor::Cursors,
    fft_on: bool,
    refs: &crate::refs::RefShown,
) -> (i32, i32) {
    main_screen::left_stack(
        cursor::readout_rows(cursors, cursor::Kind::from_menu(user)),
        fft_on,
        main_screen::ref_info_lines(refs),
    )
}

/// The Math label's unit: Math on (the trace on span lane 2), the FFT view off (its label
/// holds those rows); None = no label.
pub fn math_label(
    user: &menu::UserSettings,
    shown: &Setup,
    fft_on: bool,
) -> Option<fpgamap::chan_math::Unit> {
    if fft_on { None } else { user.math_unit(shown) }
}

/// The FFT label values (screen label, range text and `FFT?`) of the FFT view config and the last
/// finished FFT run's peak at the shown setup's sample rate; None = FFT off or never set. No finished run of the shown
/// view = no peak (fft_label::shown_peak).
pub fn fft_label(
    shown: &Setup,
    cfg: Option<fpgamap::fft::Fft>,
    peak: Option<((u16, i16), bool)>,
    lanes: [Option<(u16, i16)>; 2],
    probe: [u16; 2],
) -> Option<fft_label::FftLabel> {
    #[cfg(test)]
    fft_label_calls::bump();
    let cfg = cfg?;
    // the dBFS peak, and only from a run of the shown view
    let (peak_bin, peak_code) = fft_label::shown_peak(peak);
    // A CH1+CH2 view reads one peak per shown spectrum (the channels that are on, CH1 first)
    let rate = shown.acq().rate_milli_sps();
    let mut l = fft_label::FftLabel::new(&cfg, rate, peak_bin, peak_code)?;
    l.set_lanes(&cfg, rate, [shown.ch[0].on, shown.ch[1].on], lanes);
    if cfg.dbv {
        dbv_label(&mut l, shown, probe);
    }
    Some(l)
}

/// The dBV Unit's level offsets of the shown ranges and probes into `l` (`FftLabel::set_dbv`). Out of line: the label stays in
/// memory in `fft_label` instead of being rebuilt field by field around this step.
#[inline(never)]
fn dbv_label(l: &mut fft_label::FftLabel, shown: &Setup, probe: [u16; 2]) {
    let off = |c: usize| fft_label::level_offset_tenths(shown.ch[c].range, probe[c]);
    l.set_dbv([off(0), off(1)]);
}

/// The probe factors of CH1 / CH2 (the dBV level offset of `fft_label`); one body for both label call sites of a pass.
#[inline(never)]
fn probes(user: &menu::UserSettings) -> [u16; 2] {
    [user.probe_factor(0), user.probe_factor(1)]
}

/// The label's peak table: the view's Peaks item on -> (lane, table) of the first shown spectrum's trace (CH1's, else CH2's of
/// a CH1+CH2 view; `fft_label::FftLabel::table_lane`) at the shown setup's sample rate. Own frame (fw: built once per
/// pass by `screen_view!`).
#[inline(never)]
pub fn fft_table(
    shown: &Setup,
    cfg: Option<fpgamap::fft::Fft>,
    traces: &[fpgamap::fft_view::Trace; 2],
) -> Option<(usize, fpgamap::fft_peaks::PeakTable)> {
    let c = cfg.filter(|c| c.on && c.peaks)?;
    let lane = fft_label::FftLabel::table_lane(&c, [shown.ch[0].on, shown.ch[1].on], traces);
    Some((lane, fpgamap::fft_peaks::build(&traces[lane], &c, shown.acq().rate_milli_sps())))
}

/// The label of a pass: `fft_label`, with the peak table only when `fft_table` built one (the hot path never enters the cold
/// `fft_label_table`).
#[inline]
pub fn fft_label_of(
    shown: &Setup,
    cfg: Option<fpgamap::fft::Fft>,
    peak: Option<((u16, i16), bool)>,
    lanes: [Option<(u16, i16)>; 2],
    probe: [u16; 2],
    table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
) -> Option<fft_label::FftLabel> {
    if table.is_some() {
        fft_label_table(shown, cfg, peak, lanes, probe, table)
    } else {
        fft_label(shown, cfg, peak, lanes, probe)
    }
}

/// `fft_label` with the peak table `fft_table` built.
#[inline(never)] // cold block (memory.x): the caller's hot part is the plain `fft_label`
pub fn fft_label_table(
    shown: &Setup,
    cfg: Option<fpgamap::fft::Fft>,
    peak: Option<((u16, i16), bool)>,
    lanes: [Option<(u16, i16)>; 2],
    probe: [u16; 2],
    table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
) -> Option<fft_label::FftLabel> {
    let mut l = fft_label(shown, cfg, peak, lanes, probe)?;
    if let (Some(c), Some((lane, t))) = (cfg, table) {
        l.set_table(&c, lane, t);
    }
    Some(l)
}

/// What the run and trigger marks of the scope chrome come from.
#[derive(Clone, Copy)]
pub struct RunMarks {
    /// An acquisition is started (the run marker shows).
    pub started: bool,
    /// The started acquisition is held by RUN/STOP: the marker says stopped.
    pub held: bool,
    pub triggered: bool,
}

/// Main-screen chrome from the shown setup (running, else the user's) + menu.
pub fn live_input(
    menu: &menu::Menu,
    user: &menu::UserSettings,
    s: &Setup,
    run: RunMarks,
    power: main_screen::PowerInput,
    trig_means: [i32; 2],
) -> main_screen::LiveInput {
    use main_screen::LiveChannel;
    let acq = s.acq();
    let win = fpgamap::window::Window::at(&acq, s.h_pos_ps);
    let channel = |c: usize| LiveChannel {
        on: s.ch[c].on,
        coupling: s.ch[c].coupling,
        vdiv_uv: tip_vdiv_uv(user, s, c),
        amp: user.probe_amp(c),
        pos_px: s.ch[c].pos,
    };
    main_screen::LiveInput {
        acq_mode: s.mode,
        acq_lp: s.lp() != 0,
        ets: if user.ets() { fpgamap::hold::EtsState::Fill } else { fpgamap::hold::EtsState::Off },
        running: run.started && !run.held,
        stopped: run.started && run.held,
        auto_sweep: s.sweep == fpgamap::acq::Sweep::Auto,
        single: s.sweep == fpgamap::acq::Sweep::Single,
        triggered: run.triggered,
        roll: acq.roll(s.sweep, s.xy),
        tb_label: fpgamap::acq::TB_LABEL[tb_index(s)],
        ch: [channel(0), channel(1)],
        rate_milli_sps: acq.rate_milli_sps(),
        trig_source: s.trig_channel(),
        rising: s.slope == fpgamap::acq::Slope::Rising,
        trig_level_px: s.trig_level_px,
        trig_ac: user.get(menu::Setting::TriggerCoupling) == 1, // DC, AC
        trig_mean_px: trig_means[s.trig_channel()],
        focus: menu.focus(user),
        h_pos_ps: s.h_pos_ps,
        tb_ps: tb_ps(s),
        record: (s.depth.samples(), win.first(), win.span()),
        power,
    }
}

/// The timebase index of the shown setup, clamped to the table (one rule for the chrome label, the chrome scale and the
/// cursor readouts).
fn tb_index(s: &Setup) -> usize {
    (s.tb as usize).min(fpgamap::acq::TB_LABEL.len() - 1)
}

/// Picoseconds per division of the shown setup's timebase.
fn tb_ps(s: &Setup) -> u64 {
    fpgamap::acq::tb_ns(tb_index(s)) * 1000
}

/// Volts/div of channel `c` at the probe tip in uV: VDIV_UV is at the BNC, x the menu PROBE factor (1X / 10X;
/// as the csv does it in csv_io).
pub fn tip_vdiv_uv(user: &menu::UserSettings, s: &Setup, c: usize) -> u64 {
    let r = (s.ch[c].range as usize).min(fpgamap::fe::VDIV_UV.len() - 1);
    u64::from(fpgamap::fe::VDIV_UV[r]) * u64::from(user.probe_factor(c))
}

/// The Measure > FFT items' options of the FFT view config (no view yet = the power-up view's).
pub fn fft_items(cfg: Option<fpgamap::fft::Fft>) -> fpgamap::fft::MenuOptions {
    fpgamap::fft::MenuItem::options_of(&cfg.unwrap_or_default())
}

/// Cursor readout scale from the shown setup (running, else the user's).
pub fn cursor_scale(user: &menu::UserSettings, s: &Setup) -> cursor::Scale {
    let tb_ps = tb_ps(s);
    let centre = (cursor::ROW_MIN + cursor::ROW_MAX) / 2;
    cursor::Scale {
        tb_ps,
        // the trigger marker's column (T:0 at trace column 150, cursor::TRIG_COL), also off the screen
        trig_col: main_screen::trig_col(s.h_pos_ps, tb_ps),
        vdiv_uv: [tip_vdiv_uv(user, s, 0), tip_vdiv_uv(user, s, 1)],
        zero_row: [centre - s.ch[0].pos, centre - s.ch[1].pos],
        amp: [user.probe_amp(0), user.probe_amp(1)],
    }
}

/// The `fft_label` calls on this thread (host tests: the `FftMemo` keeps repeated passes from building the label).
#[cfg(test)]
pub(crate) mod fft_label_calls {
    extern crate std;
    std::thread_local!(static N: core::cell::Cell<u32> = const { core::cell::Cell::new(0) });
    pub(crate) fn bump() {
        N.with(|n| n.set(n.get() + 1));
    }
    /// The count since the last `take`.
    pub(crate) fn take() -> u32 {
        N.with(|n| n.replace(0))
    }
}
