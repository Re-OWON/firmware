//! The product screen as one value: `Screen` (plain data the firmware fills from its state) and
//! `draw` (the whole frame in its z-order). The host renderer (mcu/host `--product`) draws through
//! the same call, so a host PNG is the screen the unit shows for the same values.

use crate::Frame;
use crate::band_work::{BandWork, Direct};
use crate::{
    about, cursor, decode_view, dmm_screen, event_list, fft_label, fpga_image, gen_screen,
    main_screen, measure_view, menu, note, readouts, refs, screens,
};
use core::cell::Cell;
use scope_core::channel::ChannelId;
use scope_core::fft::{Peak, RunPeak, Unit};
use scope_core::hold::MaskCounts;
use scope_core::measure::{Kind, Source, Value};
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use scope_core::user::Probe;

mod drawn;
pub use drawn::{Drawn, FftMemo, dirty};

mod cold;
use cold::{draw_dmm, draw_gen, fft_label_table};

/// Which screen the pass shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The `SCREEN n` test screen (index into `screens::ALL`; out of range = the live screen of
    /// `Page::Scope`).
    Test(usize),
    Dmm,
    Gen,
    /// The scope screen (live values + menu bar).
    Scope,
}

impl Page {
    /// A `SCREEN n` test screen whose index is in `screens::ALL` (the one range rule of `draw` and
    /// `dirty`).
    pub(crate) fn is_test_screen(self) -> bool {
        matches!(self, Page::Test(n) if n < screens::ALL.len())
    }
}

/// The panel over the scope screen's lower right (the About page takes precedence over the
/// image-mismatch panel). `A` = what is kept of the About page: nothing where only the choice
/// counts (`overlay_choice`), its input for `draw`, its change key in `Drawn`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay<A> {
    None,
    About(A),
    /// Not the app's FPGA image (or none): scope functions refused, this panel says why.
    Image(fpga_image::ImageNote),
}

impl<A> Overlay<A> {
    /// The console code: 0 none, 1 About, 2 image panel.
    pub fn code(&self) -> u8 {
        match self {
            Overlay::None => 0,
            Overlay::About(_) => 1,
            Overlay::Image(_) => 2,
        }
    }

    /// The same panel with `of` of the About value (called only for About).
    pub fn map<B>(self, of: impl FnOnce(A) -> B) -> Overlay<B> {
        match self {
            Overlay::None => Overlay::None,
            Overlay::About(a) => Overlay::About(of(a)),
            Overlay::Image(n) => Overlay::Image(n),
        }
    }
}

/// THE page rule (fw `pass::screen::screen_view!` and the note reader `pass::notes::shown_note`): a
/// `SCREEN n` test screen in range (index into `screens::ALL`) beats the mode's page; none or out
/// of range = the mode's live page.
#[inline(never)] // one body for every `screen_view!`
pub fn page(test_screen: Option<usize>, mode: scope_core::instrument::Mode) -> Page {
    use scope_core::instrument::Mode;
    match test_screen.filter(|&n| n < screens::ALL.len()) {
        Some(n) => Page::Test(n),
        None => match mode {
            Mode::Dmm => Page::Dmm,
            Mode::Gen => Page::Gen,
            Mode::Osc => Page::Scope,
        },
    }
}

/// The frequency counter reading at its last refresh (`app::readout_view` refreshes and keeps it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterShown {
    /// Time of the last refresh.
    pub at_ms: u32,
    /// The trigger source it is of.
    pub ch: ChannelId,
    /// None = no reading.
    pub milli_hz: Option<u64>,
}

impl CounterShown {
    pub const NEW: CounterShown = CounterShown { at_ms: 0, ch: ChannelId::Ch1, milli_hz: None };
}

/// The measurement values at their last refresh (`app::readout_view` refreshes and keeps them).
pub struct MeasShown {
    /// When the shown kinds were refreshed.
    pub at_ms: u32,
    /// The Source they are of.
    pub source: Source,
    /// One value per kind (`Kind::index`); None = no value.
    pub values: [Option<Value>; Kind::COUNT],
}

impl MeasShown {
    pub const NEW: MeasShown =
        MeasShown { at_ms: 0, source: Source::CH1, values: [None; Kind::COUNT] };

    /// The values if they are of `source` (it may have changed since the last refresh).
    pub fn of(&self, source: Source) -> Option<&[Option<Value>; Kind::COUNT]> {
        (self.source == source).then_some(&self.values)
    }
}

/// The frequency counter's value to show (`Screen::counter_freq`): only while an acquisition runs
/// and only of its trigger source.
#[inline(never)] // one body for every `screen_view!`
pub fn counter_freq(counter: &CounterShown, running: Option<&Setup>) -> Option<u64> {
    let of_source = |s: &Setup| s.trig_source == counter.ch;
    counter.milli_hz.filter(|_| running.is_some_and(of_source))
}

/// THE overlay rule (fw `pass::image::pass_overlay` and the `SETUP2?` / `SETUP3?` code
/// `pass::image::overlay_code`): the About page (key) beats the image-mismatch panel. `image` (the
/// panel of the last image load, None = the app's image) is not asked while About is open.
pub fn overlay_choice(
    about_open: bool,
    image: impl FnOnce() -> Option<fpga_image::ImageNote>,
) -> Overlay<()> {
    if about_open { Overlay::About(()) } else { image().map_or(Overlay::None, Overlay::Image) }
}

/// Everything `draw` reads (the fw fills it from its owners, the host from fixed values).
#[derive(Clone)]
pub struct Screen<'a> {
    pub page: Page,
    pub menu: &'a menu::Menu,
    /// The user's option values, measures and decode options the menu and the readouts show.
    pub user: &'a menu::UserSettings,
    pub cursors: &'a cursor::Cursors,
    /// The setup the chrome shows: the running one, else the user's (not the defaults while no
    /// acquisition runs).
    pub shown: &'a Setup,
    /// The split of the shown record (`RecordView::split`), of the setup's h_pos while none runs.
    pub split: i16,
    /// The time base of the picture (`RecordView::picture_tb`; `shown.tb` but for a held record
    /// looked at closer).
    pub tb: Tb,
    /// An acquisition setup is running (run marker, held state).
    pub running: bool,
    /// The key focus is on the cursors (the active cursor line is drawn solid).
    pub cursor_focus: bool,
    pub gen: &'a gen_screen::GenSettings,
    pub gen_ui: &'a gen_screen::GenUi,
    /// The loaded file table of the GEN preview (fw: files::arb::ArbLoad::preview).
    pub arb_table: &'a scope_core::gen::TablePreview,
    /// The preview curve of the shown setting, filled before the band draw (fw:
    /// UiState::gen_preview, `PreviewCache::update` each pass); a cache of another setting is not
    /// read (the band draw then fills its own).
    pub gen_preview: &'a gen_screen::PreviewCache,
    pub dmm_ui: &'a dmm::Session,
    /// Frequency counter of the trigger source in millihertz (None = '-': not yet measured, other
    /// source, or no acquisition).
    pub counter_freq: Option<u64>,
    /// Hold = Mask running: the readout "Mask <failed>/<tested>".
    pub mask: Option<MaskCounts>,
    /// The measurement values (drawn while they are of the Source).
    pub meas_values: &'a MeasShown,
    /// The statistics of the Source's 12 kinds (Show = Stats).
    pub meas_stats: &'a scope_core::measure::Stats,
    /// The label of the Bode plot while it owns the Trend lane (`App::bode_label`), in the place of
    /// the measure Trend's "Mx:" / "Mn:" labels.
    pub bode_label: Option<scope_core::bode::Label>,
    pub power: main_screen::PowerInput,
    pub triggered: bool,
    pub trig_means: [i32; 2],
    /// The Acquisition ETS state of the take-run's Hold (TakeRunner::ets_state; Off while Sample /
    /// Peak / HiRes).
    pub ets: scope_core::hold::EtsState,
    pub fft: FftShown,
    pub refs: refs::RefShown,
    pub overlay: Overlay<about::About<'a>>,
    /// The note line, drawn last in every page.
    pub note: &'a note::Note,
    /// The held record's decoded bytes of the shown window, their window samples per plot column x
    /// 256 (scope_core::decode::job::DecodeJob::entries) and the job's change stamp (the bus row's
    /// redraw).
    pub decode: Decoded<'a>,
}

/// The FFT view and what its label is made from.
#[derive(Clone, Default)]
pub struct FftShown {
    /// None = the FFT has never been set.
    pub cfg: Option<scope_core::fft::Fft>,
    /// The peak of the last finished run.
    pub peak: Option<RunPeak>,
    /// The peak of each CH1+CH2 view trace (TakeRunner::fft_lane_peaks).
    pub lanes: [Option<Peak>; 2],
    /// `fft_read`; None = the Peaks item is off.
    pub table: Option<LaneTable>,
    /// `fft_read`; None = no cursor lines on the spectrum.
    pub cursors: Option<cursor::Readings>,
    /// The shown record can have no FFT (`scope_core::fft::view_lacks_fft`, computed once per
    /// picture by the fw): the label says why.
    pub no_fft: bool,
    /// The width of the drawn peak table, kept over the bands of a frame (`fft_label::draw`); None
    /// = no band has drawn it.
    pub table_width: Cell<Option<i32>>,
}

impl FftShown {
    /// The FFT view is on.
    pub fn is_on(&self) -> bool {
        self.cfg.is_some_and(|f| f.on)
    }
}

/// The peak table of the label and the trace it is of.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LaneTable {
    /// The trace's index (`fft_label::FftLabel::table_lane`).
    pub lane: usize,
    pub table: scope_core::fft_peaks::PeakTable,
}

/// The peak table of the label (Peaks item On) and what the cursor lines on the spectrum read
/// (Cursor Type FFT, the FFT view on), both of the first shown spectrum's trace (CH1's, else CH2's
/// of a CH1+CH2 view). One table for both, built only when one of them is shown.
#[inline(never)] // its own frame in the pass
pub fn fft_read(
    user: &menu::UserSettings,
    cursors: &cursor::Cursors,
    shown: &Setup,
    cfg: Option<scope_core::fft::Fft>,
    traces: &[scope_core::fft_view::Trace; 2],
) -> (Option<LaneTable>, Option<cursor::Readings>) {
    let Some(f) = cfg.filter(|f| f.on) else { return (None, None) };
    let on_lines = cursor::Kind::from_menu(user) == cursor::Kind::Freq;
    if !(f.peaks || on_lines) {
        return (None, None);
    }
    let lane = fft_label::FftLabel::table_lane(&f, [shown.ch[0].on, shown.ch[1].on], traces);
    let (trace, rate) = (&traces[lane], shown.acq().derive().rate_milli_sps());
    let table = LaneTable { lane, table: scope_core::fft_peaks::build(trace, &f, rate) };
    let read = on_lines.then(|| cursor::Readings {
        lines: cursor::Reading::of_lines(cursors, &table.table, trace, &f, rate),
        channel: f.source.is_both().then_some(ChannelId::of(lane == 1)),
    });
    (f.peaks.then_some(table), read)
}

/// The decode list the bus row draws (`NONE` = no list: RUN, decode Off, a decode not finished).
#[derive(Clone, Copy, Debug)]
pub struct Decoded<'a> {
    pub entries: &'a [scope_core::decode::uart::Entry],
    /// Entry indices count from the window's first sample (span first = 0).
    pub per_px_q8: u32,
    pub stamp: u32,
    /// Why the job has no key (the last decode pass; None = it has one): the bus row's reason text.
    pub idle: Option<scope_core::decode::job::Idle>,
    /// The event list's page (DecodeJob::page; None = no list key or decoding): the table
    /// (event_list).
    pub page: Option<scope_core::decode::job::Page<'a>>,
}

impl Decoded<'_> {
    pub const NONE: Decoded<'static> =
        Decoded { entries: &[], per_px_q8: 256, stamp: 0, idle: None, page: None };
}

#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_decode(frame: &mut Frame, v: &Screen<'_>, held: bool, work: impl BandWork) {
    decode_view::draw(
        frame,
        &decode_view::view(v.menu, v.user, v.decode.entries, v.decode.idle, v.decode.per_px_q8),
    );
    if let Some(l) = list_view(v, held) {
        event_list::draw(frame, &l, work);
    }
}

/// The event list table's view of `v` (Measure > Decode List on; menu open or closed: its keys are
/// the arrows); `held` = `draw`'s run-and-held state (no table in RUN: event_list::view).
fn list_view<'a>(v: &Screen<'a>, held: bool) -> Option<event_list::ListView<'a>> {
    let trig_sample = if held && v.user.decode_list() {
        v.shown.record_acq(v.split).derive().trig_sample
    } else {
        0
    };
    event_list::view(
        v.user,
        held,
        v.menu.list_cursor(),
        v.decode.page,
        v.decode.idle == Some(scope_core::decode::job::Idle::Rate),
        trig_sample,
    )
}

/// The bus row's and the table's redraw key in one word (Drawn::decode): the bus row's entry count
/// (<= MAX_ENTRIES), and with the table shown its selection + 1 and whether its page is done (the
/// job's stamp covers the page's content); 0 = no table (RUN <-> STOP changes the key: the panel
/// bands redraw). `held` = `draw`'s run-and-held state.
fn decode_len_key(v: &Screen<'_>, held: bool) -> usize {
    // the entry count takes the low 8 bits of the key
    const _: () =
        assert!(scope_core::decode::list::MAX_ENTRIES < 256, "the key keeps the count in 8 bits");
    let list = event_list::drawn_key(&list_view(v, held))
        .map_or(0, |(sel, done)| ((sel as usize + 1) << 1) | usize::from(done.is_some()));
    v.decode.entries.len() | (list << 8)
}

#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_menu(frame: &mut Frame, v: &Screen<'_>) {
    menu::draw(frame, &menu::view(v.menu, v.user, fft_items(v.fft.cfg)));
}

/// The texts of the status cells (the bottom-bar group, whatever rows the cells are drawn on;
/// `TextBlocks::in_band` keys it on the closed-menu rows 223..238).
const CELL_TEXTS: main_screen::TextBlocks =
    main_screen::TextBlocks { top_bar: false, bottom_bar: true };

/// The look's status cells of an open menu (`main_screen::menu_cells`, `MENU_CELLS`) from the same
/// live view as the main screen, rebuilt here so `draw` keeps no MainView over its later stages
/// (stack frame). `held` = `draw`'s run-and-held state.
#[inline(never)] // own stack frame (fw stack-frame check)
fn draw_menu_cells(frame: &mut Frame, v: &Screen<'_>, held: bool, work: impl BandWork) {
    if !main_screen::MENU_CELLS
        || !v.menu.is_open()
        || !frame.rows_hit(menu::BAR_TOP, crate::HEIGHT as i32 - 1)
    {
        return;
    }
    let mut text = main_screen::LiveText::new();
    let live = scope_live(v, held, &mut text, CELL_TEXTS, work);
    main_screen::menu_cells(frame, &main_screen::MainView { menu_open: true, ..live });
}

/// The live view of the scope screen `v` (`live_input` + `main_screen::live_through`) with the
/// texts of `blocks` into `text`.
#[inline(always)]
fn scope_live<'a>(
    v: &Screen<'_>,
    held: bool,
    text: &'a mut main_screen::LiveText,
    blocks: main_screen::TextBlocks,
    work: impl BandWork,
) -> main_screen::MainView<'a> {
    let run = RunMarks { started: v.running, held, triggered: v.triggered };
    let mut inp = live_input(v.menu, v.user, (v.shown, v.split, v.tb), run, v.power, v.trig_means);
    // ETS chosen: the take-run's state (Off = not yet started: filling)
    if inp.ets != scope_core::hold::EtsState::Off && v.ets != scope_core::hold::EtsState::Off {
        inp.ets = v.ets;
    }
    main_screen::live_through(&inp, text, blocks, work)
}

/// The whole screen into `frame` (one band; the caller sweeps the bands). `held` = the record is
/// held (STOP marker).
// Its own stack frame (the fw checks every frame against the 1 KB limit), not folded into the fw
// caller.
#[inline(never)]
pub fn draw(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    draw_through(frame, v, held, Direct);
}

/// `draw` with its costly steps taken through `work`.
pub(crate) fn draw_through(frame: &mut Frame, v: &Screen<'_>, held: bool, work: impl BandWork) {
    let Screen { menu, user, cursors, shown, .. } = *v;
    match v.page {
        Page::Test(n) if v.page.is_test_screen() => (screens::ALL[n].1)(frame),
        // The Save / System menu opens over the soft-key rows of the DMM and GEN screens
        Page::Dmm => {
            draw_dmm(frame, v);
            draw_menu(frame, v);
        }
        Page::Gen => {
            draw_gen(frame, v, work);
            draw_menu(frame, v);
        }
        Page::Test(_) | Page::Scope => {
            let mut text = main_screen::LiveText::new();
            let stopped = v.running && held;
            let live =
                scope_live(v, stopped, &mut text, main_screen::TextBlocks::in_band(frame), work);
            main_screen::draw(frame, &main_screen::MainView { menu_open: menu.is_open(), ..live });
            let cursor_kind = cursor::Kind::from_menu(user);
            let label = LabelInputs::of(v).and_then(|i| fft_label_of(&i));
            let math_label = math_label(user, shown, v.fft.is_on());
            let block = fft_label::Block::shown(label.as_ref(), math_label.is_some());
            let mut scale = cursor_scale(user, shown, v.tb);
            scale.spectrum = v.fft.cursors.zip(label.as_ref().map(|l| l.marker_scale()));
            // the active cursor line solid + labelled, the inactive one dashed
            cursor::draw_stacked(
                frame,
                cursors,
                cursor_kind,
                (&scale, work),
                cursor::Active::from_menu(user),
                v.cursor_focus,
                block,
            );
            let (range_top, ref_top) = left_tops(cursor_kind, cursors, block, &v.refs);
            // The label block (top right) and the range text (top left) lie over the cursor lines:
            // a line through a digit makes it another one
            fft_label::draw(frame, label.as_ref(), range_top, &v.fft.table_width, work);
            fft_label::draw_math(
                frame,
                scope_core::chan_math::MATH_OPTIONS[user.math() as usize],
                math_label,
                user.math_level_unit(),
                work,
            );
            // REF: the REF info lines upper left, below the cursor readout box and the FFT range
            // text
            if v.refs.mask() != 0 || v.refs.missing().is_some() {
                main_screen::ref_info_through(frame, &v.refs, ref_top, work);
            }
            // automatic measurement readout, lower left, above the menu bar while it is open.
            let src = user.measure_source();
            let view = measure_view::MeasureView {
                mask: user.measures_shown(),
                ch: src,
                // Values of the other channel (Source just changed) = '-' until the next refresh.
                values: v.meas_values.of(src),
                unit: user.level_unit(),
            };
            match user.show() {
                2 => measure_view::draw_stats(frame, &view, v.meas_stats, meas_bottom(menu), work),
                3 => measure_view::draw_all(frame, &view, meas_bottom(menu), work),
                _ => measure_view::draw(frame, &view, meas_bottom(menu), work),
            }
            match TrendLabels::of(user, v.bode_label) {
                TrendLabels::Off => {}
                TrendLabels::Bode(label) => measure_view::draw_bode_label(frame, label, work),
                TrendLabels::Measure => measure_view::draw_trend_labels(
                    frame,
                    user.measures(),
                    v.meas_stats,
                    user.level_unit(),
                    work,
                ),
            }
            if let Some(counts) = v.mask {
                readouts::draw_mask(frame, counts.failed, counts.tested, work);
            }
            // "Seg k/N" while filling, "k/N +t" while held (nothing with one segment)
            readouts::draw_seg(frame, menu.segments(), work);
            if counter_on(user) {
                // the trigger source's frequency counter (top right); '-' until the next refresh.
                readouts::draw_counter(frame, shown.trig_source, v.counter_freq, work);
            }
            // The decode bus row (label only while the entry list is empty; feeds it from the held
            // record); not drawn while a menu is open
            draw_decode(frame, v, stopped, work);
            // the fresh status cells above the menu tray (after cursors, readouts)
            draw_menu_cells(frame, v, stopped, work);
            draw_menu(frame, v);
        }
    }
    if !v.page.is_test_screen() {
        draw_panels(frame, v);
    }
    // the note line last, in every mode (it covers the trigger-time marker while shown)
    v.note.draw(frame);
}

/// The panels above the menu on every live page; the next key ends each of them on every page
/// (key_route).
fn draw_panels(frame: &mut Frame, v: &Screen<'_>) {
    // a Self-cal run started on the DMM or GEN page goes on (loophold.rs)
    if v.menu.selfcal_running() {
        menu::selfcal_panel(frame);
    }
    match v.overlay {
        Overlay::About(a) => about::draw(frame, &a),
        Overlay::Image(n) => fpga_image::draw(frame, &n),
        Overlay::None => {}
    }
}

/// What the rows of the Trend labels show (`measure_view::TREND_ROWS`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TrendLabels {
    Off,
    /// The statistics' maximum and minimum of the measure Trend.
    Measure,
    /// The Bode plot owns the lane.
    Bode(scope_core::bode::Label),
}

impl TrendLabels {
    fn of(user: &menu::UserSettings, bode: Option<scope_core::bode::Label>) -> TrendLabels {
        match bode {
            _ if !user.trend() => TrendLabels::Off,
            Some(label) => TrendLabels::Bode(label),
            None => TrendLabels::Measure,
        }
    }
}

/// The frequency counter is on (menu Counter item: 0 = Off, 1 = On).
pub(crate) fn counter_on(user: &menu::UserSettings) -> bool {
    user.get(menu::Setting::Counter) == 1
}

/// The trigger coupling is AC (menu Coupling item: 0 = DC, 1 = AC).
pub(crate) fn trig_ac(user: &menu::UserSettings) -> bool {
    user.get(menu::Setting::TriggerCoupling) == 1
}

/// The menu bar rows (bar + its boxes, to the screen bottom; fresh: from the menu tab, incl. the
/// status cells it moves).
pub const MENU_ROWS: (i32, i32) = (menu::BAR_TOP, crate::HEIGHT as i32 - 1);
/// The top bar rows (battery / external power symbol).
pub const TOP_BAR_ROWS: (i32, i32) = (0, crate::draw::KEY_AREA.y0 - 1);

/// The measurement readout's last row (above the open menu bar or, fresh, its tab, else above the
/// trace area bottom).
pub fn meas_bottom(menu: &menu::Menu) -> i32 {
    if menu.is_open() { menu::BAR_TOP - 2 } else { cursor::ROW_MAX - 1 }
}

/// (first row of the FFT range box, first row of the first REF info line) of a screen
/// that shows the label block `label` (None = no block): main_screen::left_stack of the cursor
/// readout rows. The readout box of the FFT cursors is at the right, not in this stack.
pub fn left_tops(
    kind: cursor::Kind,
    cursors: &cursor::Cursors,
    label: Option<fft_label::Block>,
    refs: &crate::refs::RefShown,
) -> (i32, i32) {
    main_screen::left_stack(
        cursor::readout_rows(cursors, kind, label).filter(|_| kind != cursor::Kind::Freq),
        label.is_some_and(fft_label::Block::is_fft),
        main_screen::ref_info_lines(refs),
    )
}

/// The Math label's unit: Math on (the trace on span lane 2), the FFT view off (its label holds
/// those rows); None = no label.
pub fn math_label(
    user: &menu::UserSettings,
    shown: &Setup,
    fft_on: bool,
) -> Option<scope_core::chan_math::Unit> {
    if fft_on { None } else { user.math_unit(shown) }
}

/// Everything the FFT label is built from. The label functions read nothing else, so `FftMemo`
/// compares this whole value and cannot miss an input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LabelInputs {
    /// The view config; a CH1+CH2 source always with the same turn (the turn changes with every
    /// take and is not shown).
    view: scope_core::fft::Fft,
    /// What the sample rate follows from (`rate_milli_sps`), as the shown setup holds it: the rate
    /// itself is built only when the label is.
    tb: Tb,
    depth: scope_core::acq::Depth,
    ch_on: [bool; 2],
    /// The channels' ranges and probes: the dBV level offset.
    range: [u8; 2],
    probe: [Probe; 2],
    /// `fft_label::shown_peak` of the last finished run.
    peak: Option<Peak>,
    /// The peak of each CH1+CH2 view trace.
    lanes: [Option<Peak>; 2],
    /// `fft_read`; None = the Peaks item is off.
    table: Option<LaneTable>,
    /// `FftShown::no_fft`.
    no_fft: bool,
}

impl LabelInputs {
    /// The label's inputs at the shown setup and probes; None = the FFT has never been set: no
    /// label.
    pub fn new(shown: &Setup, probe: [Probe; 2], fft: &FftShown) -> Option<LabelInputs> {
        use scope_core::fft::Source;
        let mut view = fft.cfg?;
        if view.source.is_both() {
            view.source = Source::Both { next_ch2: false };
        }
        Some(LabelInputs {
            view,
            tb: shown.tb,
            depth: shown.depth,
            ch_on: [shown.ch[0].on, shown.ch[1].on],
            range: [shown.ch[0].range, shown.ch[1].range],
            probe,
            peak: fft_label::shown_peak(fft.peak),
            lanes: fft.lanes,
            table: fft.table,
            no_fft: fft.no_fft,
        })
    }

    /// The label's inputs of a pass's screen.
    fn of(v: &Screen<'_>) -> Option<LabelInputs> {
        LabelInputs::new(v.shown, probes(v.user), &v.fft)
    }

    /// The sample rate of the shown setup (`AcqDerived::rate_index`: the time base, the depth and
    /// the channels on; the other fields do not enter it).
    fn rate_milli_sps(&self) -> u64 {
        scope_core::acq::Acq {
            tb: self.tb,
            depth: self.depth,
            ch_on: self.ch_on,
            mode: scope_core::acq::AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps()
    }
}

/// The label without the peak table.
fn fft_label_plain(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    let rate = i.rate_milli_sps();
    let mut l = fft_label::FftLabel::new(&i.view, rate, i.peak)?;
    l.no_fft = i.no_fft;
    // A CH1+CH2 view reads one peak per shown spectrum (the channels that are on, CH1 first)
    l.set_lanes(&i.view, rate, i.ch_on, i.lanes);
    if i.view.unit == Unit::DbV {
        dbv_label(&mut l, i);
    }
    Some(l)
}

/// The dBV Unit's level scales of the shown ranges and probes into `l` (`FftLabel::set_dbv`). Out
/// of line: the label stays in memory in `fft_label_plain` instead of being rebuilt field by field
/// around this step.
#[inline(never)]
fn dbv_label(l: &mut fft_label::FftLabel, i: &LabelInputs) {
    let scale = |c: usize| fft_label::LevelScale::of(i.range[c], i.probe[c]);
    l.set_dbv([scale(0), scale(1)]);
}

/// The probes of CH1 / CH2 (the dBV level offset of `fft_label`); one body for both label call
/// sites of a pass.
#[inline(never)]
fn probes(user: &menu::UserSettings) -> [Probe; 2] {
    ChannelId::each(|c| user.probe(c))
}

/// The FFT label of a pass (label, range text and `FFT?`); None = FFT off. The plain one, or with
/// the peak table when `fft_read` built one (the hot path never enters the cold
/// `fft_label_table`).
#[inline]
pub fn fft_label_of(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    if i.table.is_some() { fft_label_table(i) } else { fft_label_plain(i) }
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

impl RunMarks {
    /// RUN of the top bar.
    #[inline]
    pub fn running(self) -> bool {
        self.started && !self.held
    }
}

/// Main-screen chrome from the shown setup (running, else the user's), its record's split, the time
/// base of the picture and the menu.
pub fn live_input(
    menu: &menu::Menu,
    user: &menu::UserSettings,
    (s, split, tb): (&Setup, i16, Tb),
    run: RunMarks,
    power: main_screen::PowerInput,
    trig_means: [i32; 2],
) -> main_screen::LiveInput {
    use main_screen::LiveChannel;
    let acq = s.record_acq(split);
    let roll = acq.roll(s.sweep, s.xy);
    let win = scope_core::window::Window::viewed(&acq, tb, s.h_pos_ps);
    let channel = |c: ChannelId| {
        let front = &s.ch[c.index()];
        LiveChannel {
            on: front.on,
            coupling: front.coupling,
            vdiv_uv: tip_vdiv_uv(user, s, c),
            amp: user.probe(c).amp(),
            pos_px: front.pos,
        }
    };
    main_screen::LiveInput {
        acq_mode: s.mode,
        acq_lp: s.seg_lp.lp() != 0,
        ets: if user.ets() {
            scope_core::hold::EtsState::Fill
        } else {
            scope_core::hold::EtsState::Off
        },
        running: run.running(),
        status: crate::main_screen::Status::of(scope_core::instrument::StatusFacts {
            stopped: run.started && run.held,
            single: s.sweep == scope_core::acq::Sweep::Single,
            auto_sweep: s.sweep == scope_core::acq::Sweep::Auto,
            triggered: run.triggered,
            roll,
        }),
        roll,
        tb_label: tb.label(),
        ch: ChannelId::each(channel),
        rate_milli_sps: acq.derive().rate_milli_sps(),
        trig_source: s.trig_channel(),
        rising: s.slope == scope_core::acq::Slope::Rising,
        trig_level_px: s.trig_level_px,
        trig_ac: trig_ac(user),
        trig_mean_px: trig_means[s.trig_channel().index()],
        focus: menu.focus(user),
        h_pos_ps: s.h_pos_ps,
        tb_ps: tb_ps(tb),
        record: main_screen::RecordWindow {
            samples: s.depth.samples(),
            first: win.first(),
            shown: win.span(),
        },
        power,
    }
}

/// Picoseconds per division of the time base `tb`.
fn tb_ps(tb: Tb) -> u64 {
    tb.ns() * 1000
}

/// Volts/div of channel `c` at the probe tip in uV: VDIV_UV is at the BNC, x the probe factor of
/// the channel's menu PROBE option (`user.probe(c).factor()`: voltage and current probes).
pub fn tip_vdiv_uv(user: &menu::UserSettings, s: &Setup, c: ChannelId) -> u64 {
    let r = (s.ch[c.index()].range as usize).min(scope_core::fe::VDIV_UV.len() - 1);
    u64::from(scope_core::fe::VDIV_UV[r]) * u64::from(user.probe(c).factor())
}

/// The Measure > FFT items' options of the FFT view config (no view yet = the power-up view's).
pub fn fft_items(cfg: Option<scope_core::fft::Fft>) -> scope_core::fft::MenuOptions {
    cfg.unwrap_or_default().menu_options()
}

/// Cursor readout scale from the shown setup (running, else the user's) and the time base of the
/// picture.
pub fn cursor_scale(user: &menu::UserSettings, s: &Setup, tb: Tb) -> cursor::Scale {
    let tb_ps = tb_ps(tb);
    let centre = (cursor::ROW_MIN + cursor::ROW_MAX) / 2;
    cursor::Scale {
        tb_ps,
        // the trigger marker's column (T:0 at trace column 150, cursor::TRIG_COL), also off the
        // screen
        trig_col: main_screen::trig_col(s.h_pos_ps, tb_ps),
        vdiv_uv: ChannelId::each(|c| tip_vdiv_uv(user, s, c)),
        zero_row: [centre - s.ch[0].pos, centre - s.ch[1].pos],
        amp: ChannelId::each(|c| user.probe(c).amp()),
        spectrum: None,
    }
}
