//! What the application needs from the firmware: the acquisition engine, the generator and the take
//! loop's FFT view, as traits the fw implements over its bus.
use crate::acquisition::StartRefused;
use crate::controls::Means;
use scope_core::acq::Depth;
use scope_core::fft::Fft;
use scope_core::fft_peaks::ShownPeaks;
use scope_core::gen::Gen;
use scope_core::record_view::RecordView;
use scope_core::setup::Setup;
use scope_core::timebase::Tb;

/// Why a generator write is refused (nothing is written).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenError {
    /// no generator calibration / no usable master record
    NoCalibration,
    /// the loaded image is not the one of this firmware's register map; `id` = its image id
    OtherImage { id: u16 },
}

/// The take loop's FFT view as the application sees it (fw: take_run::TakeRunner).
pub trait FftView {
    /// The view config (None = no view set yet).
    fn fft_view(&self) -> Option<Fft>;
    /// A new view config (a start change restarts the trace).
    fn set_fft_view(&mut self, view: &Fft);
    /// The record depth override (console SHADOW DEPTH), None = the menu's.
    fn depth(&self) -> Option<Depth>;
}

/// The fw's take-run holds the view config and the depth override (its impl is here, beside the
/// trait: orphan rule).
impl FftView for fpgamap::take_run::TakeRunner<'_> {
    fn fft_view(&self) -> Option<Fft> {
        self.fft_view_cfg()
    }
    fn set_fft_view(&mut self, view: &Fft) {
        fpgamap::take_run::TakeRunner::set_fft_view(self, view);
    }
    fn depth(&self) -> Option<Depth> {
        fpgamap::take_run::TakeRunner::depth(self)
    }
}

/// The acquisition engine and the take loop as the application sees them (fw: acquire::Acquire over
/// `&FpgaBus` + take_run::TakeRunner); the FFT view is the `FftView` supertrait.
pub trait Ports: FftView {
    /// The engine's start result (fw: acquire::Outcome; replies name its variants).
    type Outcome;
    /// Write `setup` and start the acquisition (fw: Acquire::start). Called by `start_shown` only.
    fn start(&mut self, setup: &Setup) -> Self::Outcome;
    /// Why nothing started; None = the acquisition runs.
    fn refused(outcome: &Self::Outcome) -> Option<StartRefused>;
    /// A horizontal-position-only change on a held record: pan the shown record (fw: Acquire::pan)
    /// to the h_pos_ps returned; None = running, the caller restarts.
    fn pan(&mut self, shown: &Setup, user: &Setup) -> Option<i64>;
    /// Look at the `held` record of `shown` with the time base `tb`; false = the picture stays (the
    /// record runs, or `tb` is outside its limits: `Window::view_fits`).
    fn view(&mut self, shown: &Setup, tb: Tb) -> bool;
    /// The shown record as its readers see it: its split, the time base of its picture.
    fn record(&self) -> RecordView;
    /// The peaks of the spectrum on the screen with the view and the setup it is drawn with; with
    /// no spectrum there no peaks, the set view and `live`.
    fn drawn_peaks<'a>(&'a self, live: &'a Setup) -> (Fft, &'a Setup, &'a ShownPeaks);
    /// Force a trigger on the started acquisition (fw: the register write of `fpgamap::start`, on
    /// the port's bus).
    fn force(&mut self);
    /// The running means of the trigger sources (AC trigger level reference).
    fn trig_means(&self) -> Means;
    /// The shown record is held (stopped or a finished Single), or RUN/STOP waits to hold it.
    fn held(&mut self, shown: &Setup) -> bool;
    /// Why the ADC sends no samples (fw: `fpgamap::adc_side`): a start is refused, and a held
    /// record must not run on. None = it sends them.
    fn adc_down(&self) -> Option<StartRefused> {
        None
    }
    /// The start of an ADC that has given up begins again (fw: `AdcSide::retry`).
    fn retry_adc(&mut self) {}
    /// RUN/STOP on a started acquisition (running -> stopped, held -> running).
    fn run_stop(&mut self, shown: &Setup);
    /// Show segment `k` of the held segmented record `shown` (fw: `Acquire::select_segment` with a
    /// Console claim that preempts the take loop run). False = nothing written (not held, not
    /// segmented, `k` not finished).
    fn select_segment(&mut self, shown: &Setup, k: u8) -> bool;
    /// The generator calibration's open-circuit limit (None = no calibration).
    fn gen_cal(&self) -> Option<scope_core::gen::GenCal>;
    /// Whether the generator can be switched on; Err = why `set_gen` refuses it.
    fn gen_ready(&mut self) -> Result<(), GenError>;
    /// Generator output: Some = configure and switch on, None = off. Err = the reason
    /// (`gen_result`).
    fn set_gen(&mut self, g: Option<&Gen>) -> Result<(), GenError>;
    /// Generator output on the same table: new frequency / level only.
    fn retune_gen(&mut self, g: &Gen) -> Result<(), GenError>;
    /// An arbitrary-wave file load runs (fw: files::arb `Link::running`). `GenSettings` edits that
    /// only write settings are refused meanwhile (`scope_core::gen_settings::load_gate`).
    fn arb_loading(&self) -> bool {
        false
    }
    /// The calibration master record (None = it does not parse): the Self-cal model's reference.
    fn cal_master(&self) -> Option<scope_core::fe::Cal>;
    /// The Self-cal correction in force (the next start applies it on top of the master).
    fn set_correction(&mut self, c: &scope_core::selfcal::Correction);
}
