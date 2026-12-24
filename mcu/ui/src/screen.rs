//! The product screen as one value: `Screen` (plain data the firmware fills from its state) and `draw` (the whole
//! frame in its z-order). The host renderer (mcu/host `--product`) draws through the same call, so a host PNG is the
//! screen the unit shows for the same values.

use crate::Frame;
use crate::{
    about, cursor, decode_view, dmm_screen, event_list, fft_label, fpga_image, gen_screen,
    main_screen, measure_view, menu, note, readouts, refs, screens,
};
use fpgamap::fft::Unit;
use fpgamap::measure::{Kind, Source, Value};
use fpgamap::start::Setup;
use fpgamap::user::Probe;

mod drawn;
pub use drawn::{Drawn, FftMemo, OverlayDrawn, dirty};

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

impl Page {
    /// A `SCREEN n` test screen whose index is in `screens::ALL` (the one range rule of `draw`
    /// and `dirty`).
    pub(crate) fn is_test_screen(self) -> bool {
        matches!(self, Page::Test(n) if n < screens::ALL.len())
    }
}

/// The panel over the scope screen's lower right (the About page takes precedence over the image-mismatch panel).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay<'a> {
    None,
    About(about::About<'a>),
    /// Not the app's FPGA image (or none): scope functions refused, this panel says why.
    Image(fpga_image::ImageNote),
}

/// THE page rule (fw `pass::screen::screen_view!` and the note reader `pass::notes::shown_note`): a `SCREEN n` test
/// screen in range (index into `screens::ALL`) beats the mode's page; none or out of range = the mode's live page.
#[inline(never)] // one body for every `screen_view!`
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

/// The frequency counter reading at its last refresh (`app::readout_view` refreshes and keeps it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CounterShown {
    /// When it was refreshed.
    pub at_ms: u32,
    /// The trigger source it is of (0-based).
    pub ch: usize,
    /// None = no reading.
    pub milli_hz: Option<u64>,
}

impl CounterShown {
    pub const NEW: CounterShown = CounterShown { at_ms: 0, ch: 0, milli_hz: None };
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
    let of_source = |s: &Setup| s.trig_source.index() == counter.ch;
    counter.milli_hz.filter(|_| running.is_some_and(of_source))
}

/// Which panel the overlay rule (`overlay_kind`) shows, before the About input is built (only when About shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlayKind {
    None,
    About,
    Image(fpga_image::ImageNote),
}

/// THE overlay rule (fw `pass::image::pass_overlay` and the `SETUP2?` / `SETUP3?` code `pass::image::overlay_code`):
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
    /// The measurement values (drawn while they are of the Source).
    pub meas_values: &'a MeasShown,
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

// Each widget view is built on its own frame, so screen::draw stays in the 1 KB stack frame
// limit (fw stack-frame check)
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
    let trig_sample =
        if held && v.user.decode_list() { v.shown.acq().derive().trig_sample } else { 0 };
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
// Its own stack frame (the fw checks every frame against the 1 KB limit), not folded into the
// fw caller.
#[inline(never)]
pub fn draw(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    let Screen { menu, user, cursors, shown, .. } = *v;
    match v.page {
        Page::Test(n) if v.page.is_test_screen() => (screens::ALL[n].1)(frame),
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
            let stopped = v.running && held;
            let live = scope_live(v, stopped, &mut text, main_screen::TextBlocks::in_band(frame));
            main_screen::draw(frame, &main_screen::MainView { menu_open: menu.is_open(), ..live });
            let cursor_kind = cursor::Kind::from_menu(user);
            // The FFT label (rows 33..56, 33..68 with both spectra; top right) + the range text under M:, before the cursors (drawn last)
            // the range text and the REF info lines stack below the readout box
            let (range_top, ref_top) =
                left_tops(user, cursors, v.fft_cfg.is_some_and(|f| f.on), &v.refs);
            let label = LabelInputs::of(v).and_then(|i| fft_label_of(&i));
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
                cursor::Active::from_menu(user),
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
            let view = measure_view::MeasureView {
                mask: user.measures_shown(),
                ch: src,
                // Values of the other channel (Source just changed) = '-' until the next refresh.
                values: v.meas_values.of(src),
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
                readouts::draw_mask(frame, failed, tested);
            }
            // "Seg k/N" while filling, "k/N +t" while held (nothing with one segment)
            readouts::draw_seg(frame, menu.segments());
            if counter_on(user) {
                // the trigger source's frequency counter (top right); '-' until the next refresh.
                readouts::draw_counter(frame, shown.trig_source.index(), v.counter_freq);
            }
            // The decode bus row (label only while the entry list is empty; feeds it from the held record);
            // not drawn while a menu is open
            draw_decode(frame, v, stopped);
            // the fresh status cells above the menu tray (after cursors, readouts)
            draw_menu_cells(frame, v, stopped);
            draw_menu(frame, v);
            menu.selfcal_running().then(|| menu::selfcal_panel(frame)); // the running Self-cal's panel (any key cancels)
        }
    }
    // About / the image-mismatch panel over every live page: the next key closes it on every page (key_route)
    if !v.page.is_test_screen() {
        match v.overlay {
            Overlay::About(a) => about::draw(frame, &a),
            Overlay::Image(n) => fpga_image::draw(frame, &n),
            Overlay::None => {}
        }
    }
    // the note line last, in every mode (it covers the trigger-time marker while shown)
    v.note.draw(frame);
}

/// The frequency counter is on (menu Counter item: 0 = Off, 1 = On).
pub(crate) fn counter_on(user: &menu::UserSettings) -> bool {
    user.get(menu::Setting::Counter) == 1
}

/// The trigger coupling is AC (menu Coupling item: 0 = DC, 1 = AC).
pub(crate) fn trig_ac(user: &menu::UserSettings) -> bool {
    user.get(menu::Setting::TriggerCoupling) == 1
}

/// The menu bar rows (bar + its boxes, to the screen bottom; fresh: from the menu tab, incl. the status cells it moves).
pub const MENU_ROWS: (i32, i32) = (menu::BAR_TOP, crate::HEIGHT as i32 - 1);
/// The top bar rows (battery / external power symbol).
pub const TOP_BAR_ROWS: (i32, i32) = (0, crate::draw::KEY_AREA.y0 - 1);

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

/// Everything the FFT label is built from. The label functions read nothing else, so `FftMemo`
/// compares this whole value and cannot miss an input.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct LabelInputs {
    /// The view config; a CH1+CH2 source always with the same turn (the turn changes with every take
    /// and is not shown).
    view: fpgamap::fft::Fft,
    /// What the sample rate follows from (`rate_milli_sps`), as the shown setup holds it: the rate
    /// itself is built only when the label is.
    tb: u8,
    depth: fpgamap::acq::Depth,
    ch_on: [bool; 2],
    /// The channels' ranges and probes: the dBV level offset.
    range: [u8; 2],
    probe: [Probe; 2],
    /// `fft_label::shown_peak` of the last finished run.
    peak: (u16, i16),
    /// The peak of each CH1+CH2 view trace.
    lanes: [Option<(u16, i16)>; 2],
    /// The peak table and its lane (`fft_table`); None = the Peaks item is off.
    table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
}

impl LabelInputs {
    /// None = the FFT was never set (`cfg`): no label.
    pub fn new(
        shown: &Setup,
        cfg: Option<fpgamap::fft::Fft>,
        peak: Option<((u16, i16), bool)>,
        lanes: [Option<(u16, i16)>; 2],
        probe: [Probe; 2],
        table: Option<(usize, fpgamap::fft_peaks::PeakTable)>,
    ) -> Option<LabelInputs> {
        use fpgamap::fft::Source;
        let mut view = cfg?;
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
            peak: fft_label::shown_peak(peak),
            lanes,
            table,
        })
    }

    /// The label's inputs of a pass's screen.
    fn of(v: &Screen<'_>) -> Option<LabelInputs> {
        LabelInputs::new(v.shown, v.fft_cfg, v.fft_peak, v.fft_lanes, probes(v.user), v.fft_table)
    }

    /// The sample rate of the shown setup (`AcqDerived::rate_index`: the time base, the depth and
    /// the channels on; the other fields do not enter it).
    fn rate_milli_sps(&self) -> u64 {
        fpgamap::acq::Acq {
            tb: self.tb,
            depth: self.depth,
            ch_on: self.ch_on,
            mode: fpgamap::acq::AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .rate_milli_sps()
    }
}

/// The FFT label values (range text and `FFT?`) of the FFT view config and the last finished FFT
/// run's peak at the shown setup's sample rate; None = FFT off or never set. No finished run of the
/// shown view = no peak (fft_label::shown_peak).
pub fn fft_label(
    shown: &Setup,
    cfg: Option<fpgamap::fft::Fft>,
    peak: Option<((u16, i16), bool)>,
    lanes: [Option<(u16, i16)>; 2],
    probe: [Probe; 2],
) -> Option<fft_label::FftLabel> {
    fft_label_plain(&LabelInputs::new(shown, cfg, peak, lanes, probe, None)?)
}

/// The label without the peak table.
#[inline(never)]
fn fft_label_plain(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    #[cfg(test)]
    fft_label_calls::bump();
    let rate = i.rate_milli_sps();
    let mut l = fft_label::FftLabel::new(&i.view, rate, i.peak.0, i.peak.1)?;
    // A CH1+CH2 view reads one peak per shown spectrum (the channels that are on, CH1 first)
    l.set_lanes(&i.view, rate, i.ch_on, i.lanes);
    if i.view.unit == Unit::DbV {
        dbv_label(&mut l, i);
    }
    Some(l)
}

/// The dBV Unit's level offsets of the shown ranges and probes into `l` (`FftLabel::set_dbv`). Out of line: the label stays in
/// memory in `fft_label_plain` instead of being rebuilt field by field around this step.
#[inline(never)]
fn dbv_label(l: &mut fft_label::FftLabel, i: &LabelInputs) {
    let off = |c: usize| fft_label::level_offset_tenths(i.range[c], i.probe[c]);
    l.set_dbv([off(0), off(1)]);
}

/// The probes of CH1 / CH2 (the dBV level offset of `fft_label`); one body for both label call sites of a pass.
#[inline(never)]
fn probes(user: &menu::UserSettings) -> [Probe; 2] {
    [user.probe(0), user.probe(1)]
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
    Some((
        lane,
        fpgamap::fft_peaks::build(&traces[lane], &c, shown.acq().derive().rate_milli_sps()),
    ))
}

/// The label of a pass: the plain one, or with the peak table when `fft_table` built one (the hot
/// path never enters the cold `fft_label_table`).
#[inline]
pub fn fft_label_of(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    if i.table.is_some() { fft_label_table(i) } else { fft_label_plain(i) }
}

/// `fft_label_plain` with the peak table `fft_table` built.
#[inline(never)] // cold block (memory.x): the caller's hot part is `fft_label_plain`
fn fft_label_table(i: &LabelInputs) -> Option<fft_label::FftLabel> {
    let mut l = fft_label_plain(i)?;
    if let Some((lane, t)) = i.table {
        l.set_table(&i.view, lane, t);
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
        acq_lp: s.seg_lp.lp() != 0,
        ets: if user.ets() { fpgamap::hold::EtsState::Fill } else { fpgamap::hold::EtsState::Off },
        running: run.started && !run.held,
        status: crate::main_screen::Status::of(
            run.started && run.held,
            s.sweep == fpgamap::acq::Sweep::Single,
            s.sweep == fpgamap::acq::Sweep::Auto,
            run.triggered,
            acq.roll(s.sweep, s.xy),
        ),
        roll: acq.roll(s.sweep, s.xy),
        tb_label: fpgamap::acq::TB_LABEL[tb_index(s)],
        ch: [channel(0), channel(1)],
        rate_milli_sps: acq.derive().rate_milli_sps(),
        trig_source: s.trig_channel(),
        rising: s.slope == fpgamap::acq::Slope::Rising,
        trig_level_px: s.trig_level_px,
        trig_ac: trig_ac(user),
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
    cfg.unwrap_or_default().menu_options()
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
