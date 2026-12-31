//! One `Screen` fixture: the owned values a `screen::Screen` borrows, with the defaults the host
//! renders and the ui screen tests share (the instrument's power-up state, battery at 3 bars,
//! triggered, no overlay). Built only for ui's own tests and for the host `uirender` (feature
//! `test-support`), never in the firmware.
use crate::main_screen::{
    Coupling, LiveChannel, LiveInput, LiveText, PowerInput, Status, TextBlocks, draw, live,
};
use crate::screen::{Decoded, Overlay, Page, Screen};
use crate::{Frame, cursor, gen_screen, main_screen, menu, note, refs};
use scope_core::channel::ChannelId;
#[cfg(test)]
use scope_core::gen_settings::Field;
use scope_core::setup::Setup;

/// The counter reading of the fixture, 1 kHz.
pub const COUNTER_MILLIHZ: u64 = 1_000 * 1_000;

/// The owned state of a screen except the menu and the user's settings (each caller varies those
/// per picture).
pub struct Fixture {
    pub cursors: cursor::Cursors,
    pub shown: Setup,
    pub gen: gen_screen::GenSettings,
    pub gen_ui: gen_screen::GenUi,
    pub generator: Option<scope_core::model::Generator>,
    pub arb_table: scope_core::gen::TablePreview,
    /// Empty unless a caller fills it (`gen_preview.update(&gen)`); empty = the bands sample the
    /// curve.
    pub gen_preview: gen_screen::PreviewCache,
    /// The FFT never set unless a caller fills it (`SpectrumTexts::update`).
    pub fft: crate::screen::SpectrumTexts,
    pub dmm_ui: dmm::Session,
    pub meas: crate::screen::MeasShown,
    pub stats: scope_core::measure::Stats,
    pub note: note::Note,
}

impl Default for Fixture {
    fn default() -> Self {
        Fixture {
            cursors: cursor::Cursors::default(),
            shown: Setup::default(),
            gen: gen_screen::GenSettings::default(),
            gen_ui: gen_screen::GenUi::default(),
            generator: scope_core::model::TOP_GENERATOR,
            arb_table: scope_core::gen::TablePreview::new(),
            gen_preview: gen_screen::PreviewCache::EMPTY,
            fft: crate::screen::SpectrumTexts::default(),
            dmm_ui: dmm::Session::default(),
            meas: crate::screen::MeasShown::NEW,
            stats: scope_core::measure::Stats::new(),
            note: note::Note::default(),
        }
    }
}

/// The texts of `fft` at `shown`, probes 1X, for a `Screen` that a test function makes.
#[cfg(test)]
pub(crate) fn fft_texts(
    shown: &Setup,
    fft: &crate::screen::FftShown,
) -> &'static crate::screen::SpectrumTexts {
    extern crate std;
    let mut t = std::boxed::Box::new(crate::screen::SpectrumTexts::default());
    t.update(shown, [scope_core::user::Probe::X1; 2], fft);
    std::boxed::Box::leak(t)
}

/// The peak (`bin`, dBFS `code`) of a finished run of the shown view.
pub fn run_peak(bin: u16, code: i16) -> Option<scope_core::fft::RunPeak> {
    Some(scope_core::fft::RunPeak {
        peak: scope_core::fft::Peak { bin, code, fine: 0 },
        of_view: true,
    })
}

impl Fixture {
    /// The `Screen` of `page` over this state with `menu` / `user`: running, triggered, counter
    /// `COUNTER_MILLIHZ`, no FFT, REF, mask or decode list, trigger means 0. Callers override
    /// single fields by struct update (`Screen { fft, ..fx.screen(..) }`).
    pub fn screen<'a>(
        &'a self,
        page: Page,
        menu: &'a menu::Menu,
        user: &'a menu::UserSettings,
        overlay: Overlay<crate::about::About<'a>>,
    ) -> Screen<'a> {
        Screen {
            page,
            menu,
            user,
            cursors: &self.cursors,
            shown: &self.shown,
            split: self.shown.acq().split_i16(),
            tb: self.shown.tb,
            running: true,
            cursor_focus: false,
            gen: &self.gen,
            gen_ui: &self.gen_ui,
            generator: self.generator,
            arb_table: &self.arb_table,
            gen_preview: &self.gen_preview,
            dmm_ui: &self.dmm_ui,
            counter_freq: Some(COUNTER_MILLIHZ),
            mask: None,
            meas_values: &self.meas,
            meas_stats: &self.stats,
            bode_label: None,
            power: main_screen::PowerInput {
                battery_bars: Some(3),
                external: false,
                low_battery_off: false,
            },
            triggered: true,
            trig_means: [0, 0],
            ets: scope_core::hold::EtsState::Off,
            fft: &self.fft,
            refs: refs::RefShown::default(),
            overlay,
            note: &self.note,
            decode: Decoded::NONE,
        }
    }
}

/// The generator with the output on: shape `kind` at `f_uhz` with the values `rows` of its rows,
/// the rest at power-up.
#[cfg(test)]
pub(crate) fn generator_on(
    kind: scope_core::gen_settings::Kind,
    f_uhz: i64,
    rows: &[(Field, i64)],
) -> gen_screen::GenSettings {
    let mut s = gen_screen::GenSettings::new();
    s.set_kind(kind);
    s.set(Field::Freq, f_uhz);
    for &(field, value) in rows {
        s.set(field, value);
    }
    s.on = true;
    s
}

/// The rows of a pulse of 40 % duty with a 20 us rise and a 50 us fall.
#[cfg(test)]
pub(crate) const PULSE_ROWS: &[(Field, i64)] =
    &[(Field::Duty, 400), (Field::Rise, 20_000), (Field::Fall, 50_000)];

/// The Type row at the file slot ARB3.
#[cfg(test)]
pub(crate) const FILE_3: &[(Field, i64)] =
    &[(Field::Type, scope_core::gen_settings::FILE_FIRST as i64 + 2)];

/// The main screen with the arrow focus `focus`: CH2 at +2 div, trigger level +1 div, 500 us/div;
/// the demo scene of `uirender --focus`.
pub fn focus_demo(f: &mut Frame, focus: scope_core::focus::Focus) {
    let ch =
        LiveChannel { on: true, coupling: Coupling::Dc, vdiv_uv: 1_000_000, amp: false, pos_px: 0 };
    let inp = LiveInput {
        acq_mode: scope_core::setup::AcqMode::Sample,
        acq_lp: false,
        ets: scope_core::hold::EtsState::Off,
        running: true,
        status: Status::Auto,
        roll: false,
        tb_label: "500us",
        ch: [ch, LiveChannel { coupling: Coupling::Ac, vdiv_uv: 500_000, pos_px: 50, ..ch }],
        rate_milli_sps: 250_000_000,
        trig_source: ChannelId::Ch1,
        rising: true,
        trig_level_px: 25,
        trig_ac: false,
        trig_mean_px: 0,
        focus,
        h_pos_ps: 0,
        tb_ps: 500_000_000,
        record: crate::main_screen::RecordWindow {
            samples: 4000,
            first: 499,
            shown: 3000,
            trig: 2000,
        },
        power: PowerInput { battery_bars: Some(2), external: false, low_battery_off: false },
    };
    let mut t = LiveText::new();
    draw(f, &live(&inp, &mut t, TextBlocks::ALL));
}
