//! One `Screen` fixture: the owned values a `screen::Screen` borrows, with the defaults the host
//! renders and the ui screen tests share (the instrument's power-up state, battery 3.9 V, triggered, no overlay). Built
//! only for ui's own tests and for the host `uirender` (feature `host-fixture`), never in the firmware.
use crate::screen::{Decoded, Overlay, Page, Screen};
use crate::{cursor, gen_screen, main_screen, menu, note, refs};
use fpgamap::start::Setup;

/// The owned state of a screen except the menu and the user's settings (each caller varies those per picture).
pub struct Fixture {
    pub cursors: cursor::Cursors,
    pub shown: Setup,
    pub gen: gen_screen::GenSettings,
    pub gen_ui: gen_screen::GenUi,
    pub arb_table: fpgamap::gen::TablePreview,
    /// Empty unless a caller fills it (`gen_preview.update(&gen)`); empty = the bands sample the curve.
    pub gen_preview: gen_screen::PreviewCache,
    pub dmm_ui: dmm::Session,
    pub meas: (usize, [Option<fpgamap::measure::Value>; fpgamap::measure::Kind::COUNT]),
    pub stats: fpgamap::measure::Stats,
    pub note: note::Note,
}

impl Default for Fixture {
    fn default() -> Self {
        Fixture {
            cursors: cursor::Cursors::default(),
            shown: Setup::default(),
            gen: gen_screen::GenSettings::default(),
            gen_ui: gen_screen::GenUi::default(),
            arb_table: fpgamap::gen::TablePreview::new(),
            gen_preview: gen_screen::PreviewCache::EMPTY,
            dmm_ui: dmm::Session::default(),
            meas: (0, [None; fpgamap::measure::Kind::COUNT]),
            stats: fpgamap::measure::Stats::new(),
            note: note::Note::default(),
        }
    }
}

impl Fixture {
    /// The `Screen` of `page` over this state with `menu` / `user`: running, triggered, counter 1 MHz, no FFT, REF, mask or
    /// decode list, trigger means 0. Callers override single fields by struct update (`Screen { fft_cfg, ..fx.screen(..) }`).
    pub fn screen<'a>(
        &'a self,
        page: Page,
        menu: &'a menu::Menu,
        user: &'a menu::UserSettings,
        overlay: Overlay<'a>,
    ) -> Screen<'a> {
        Screen {
            page,
            menu,
            user,
            cursors: &self.cursors,
            shown: &self.shown,
            running: true,
            cursor_focus: false,
            gen: &self.gen,
            gen_ui: &self.gen_ui,
            arb_table: &self.arb_table,
            gen_preview: &self.gen_preview,
            dmm_ui: &self.dmm_ui,
            counter_freq: Some(1_000_000),
            mask: None,
            meas_values: &self.meas,
            meas_stats: &self.stats,
            power: main_screen::PowerInput {
                battery_mv: Some(3900),
                external: false,
                low_battery_off: false,
            },
            triggered: true,
            trig_means: [0, 0],
            ets: fpgamap::hold::EtsState::Off,
            fft_cfg: None,
            fft_peak: None,
            fft_lanes: [None; 2],
            fft_table: None,
            refs: refs::RefShown::default(),
            overlay,
            note: &self.note,
            decode: Decoded::NONE,
        }
    }
}
