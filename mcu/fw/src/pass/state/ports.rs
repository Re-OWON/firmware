//! The application layer's way into the acquisition owner: the engine ports of a command
//! (`AppPorts`) and the views of `AcqState` that lend them.
use super::AcqState;
use crate::pass::screen::ScanPage;
use crate::{acquire, take_run};
use app::acquisition::StartRefused;
use fpgamap::adc_side::AdcSide;
use fpgamap::take_run::MathMeas;
use scope_core::chan_math::OpChoice;
use scope_core::channel::ChannelId;

/// The engine ports of the application layer (app::command::Ports): the acquisition engine and the
/// take loop's FFT view, borrowed from AcqState for one command.
pub(crate) struct AppPorts<'p, 'q, B: fpgamap::Bus> {
    pub(crate) ac: &'p mut acquire::Acquire,
    pub(crate) take_run: &'p mut take_run::TakeRunner,
    pub(crate) bus: &'p mut B,
    /// The page a start shows before a scan, not before the check of a stored phase; None = the
    /// scan runs without it (the console, a key that cancels a Self-cal).
    pub(crate) scan_page: Option<&'p mut ScanPage<'q>>,
}

impl<B: fpgamap::Bus> app::command::FftView for AppPorts<'_, '_, B> {
    fn fft_view(&self) -> Option<scope_core::fft::Fft> {
        self.take_run.fft_view_cfg()
    }
    fn set_fft_view(&mut self, view: &scope_core::fft::Fft) {
        self.take_run.set_fft_view(view);
    }
    fn depth(&self) -> Option<scope_core::acq::Depth> {
        self.take_run.depth()
    }
}

impl<B: fpgamap::Bus> app::command::Ports for AppPorts<'_, '_, B> {
    /// The one caller of the engine's start is App::start_shown (app/src/acquisition.rs).
    type Outcome = acquire::Outcome;
    fn start(&mut self, setup: &scope_core::setup::Setup) -> acquire::Outcome {
        if self.scan_page.is_some() && self.ac.engine.phase().state().is_none() {
            self.ac.engine.pause_before_scan();
        }
        loop {
            let outcome = self.ac.start(&mut *self.bus, setup);
            match &mut self.scan_page {
                Some(page) if matches!(outcome, acquire::Outcome::ScanDue) => {
                    page.show(&mut *self.bus);
                }
                _ => return outcome,
            }
        }
    }
    fn refused(outcome: &acquire::Outcome) -> Option<StartRefused> {
        match outcome {
            acquire::Outcome::Started => None,
            acquire::Outcome::NotClean { .. } => Some(StartRefused::Image),
            acquire::Outcome::NoCal => Some(StartRefused::Calibration),
            acquire::Outcome::AdcDown(why) => Some(StartRefused::AdcDown(*why)),
            acquire::Outcome::ScanDue => Some(StartRefused::ScanDue),
        }
    }
    fn pan(
        &mut self,
        shown: &scope_core::setup::Setup,
        user: &scope_core::setup::Setup,
    ) -> Option<i64> {
        self.ac.engine.pan(&mut *self.bus, shown, user)
    }
    fn view(&mut self, shown: &scope_core::setup::Setup, tb: scope_core::timebase::Tb) -> bool {
        self.ac.engine.view(&mut *self.bus, shown, tb)
    }
    fn record(&self) -> scope_core::record_view::RecordView {
        self.ac.engine.record()
    }
    fn force(&mut self) {
        self.ac.engine.force(&mut *self.bus);
    }
    fn trig_means(&self) -> app::controls::Means {
        self.ac.engine.trig_means()
    }
    fn held(&mut self, shown: &scope_core::setup::Setup) -> bool {
        self.ac.engine.held_or_stopping(&mut *self.bus, shown)
    }
    fn adc_down(&self) -> Option<StartRefused> {
        self.ac.fw.adc.down().map(StartRefused::AdcDown)
    }
    fn retry_adc(&mut self) {
        self.ac.fw.adc.retry();
    }
    fn run_stop(&mut self, shown: &scope_core::setup::Setup) {
        self.ac.engine.run_stop(&mut *self.bus, shown);
    }
    /// A Console claim (it preempts the take loop's run, as RTAKE / RDUMP do; the record generation
    /// bump of the step would end that run anyway), then `Acquire::select_segment`.
    #[inline(never)] // rare: kept out of the frame and the fast flash of App::apply_inner
    fn select_segment(&mut self, shown: &scope_core::setup::Setup, k: u8) -> bool {
        let (take_run, fpga) = (&mut *self.take_run, &mut *self.bus);
        match self
            .ac
            .readout()
            .claim_preempting(scope_core::readout::Holder::Console, |_| take_run.abort(&mut *fpga))
        {
            Ok(mut claim) => self.ac.engine.select_segment(fpga, shown, k, &mut claim),
            Err(_) => false,
        }
    }
    fn gen_cal(&self) -> Option<scope_core::gen::GenCal> {
        self.ac.gen_cal()
    }
    fn gen_ready(&mut self) -> Result<(), app::command::GenError> {
        self.ac.gen_ready(&mut *self.bus)
    }
    fn set_gen(&mut self, g: Option<&scope_core::gen::Gen>) -> Result<(), app::command::GenError> {
        self.ac.set_gen(&mut *self.bus, g)
    }
    fn retune_gen(&mut self, g: &scope_core::gen::Gen) -> Result<(), app::command::GenError> {
        self.ac.retune_gen(&mut *self.bus, g).map(|_| ())
    }
    fn drawn_peaks<'a>(
        &'a self,
        live: &'a scope_core::setup::Setup,
    ) -> (scope_core::fft::Fft, &'a scope_core::setup::Setup, &'a scope_core::fft_peaks::ShownPeaks)
    {
        let (view, shown) = self.take_run.drawn_view(live);
        (view, shown, self.take_run.fft_shown_peaks())
    }
    fn arb_loading(&self) -> bool {
        self.ac.arb_loading()
    }
    fn cal_master(&self) -> Option<scope_core::fe::Cal> {
        self.ac.master()
    }
    fn set_correction(&mut self, c: &scope_core::selfcal::Correction) {
        self.ac.set_correction(c);
    }
}

impl AcqState {
    /// The Math option (None = Off) and the probe factors of CH1 / CH2 as the menu has them now.
    #[inline]
    pub(in crate::pass) fn math_choice(&self) -> (Option<OpChoice>, [u16; 2]) {
        let u = self.app.settings();
        (OpChoice::of(u.math_packed()), ChannelId::each(|c| u.probe(c).factor()))
    }

    /// The Math measure result of the shown record of acquisition `setup`; None = no such run, the
    /// Math option or a probe changed since its start, or a console loop hold keeps the engine
    /// still.
    pub(in crate::pass) fn math_take(&self, setup: &scope_core::setup::Setup) -> Option<&MathMeas> {
        let (op, probe) = self.math_choice();
        self.take_run
            .latest_math(Some(setup), self.acquire.engine.record(), op, probe)
            .filter(|_| !self.loop_hold.held())
    }

    /// The application state and its engine ports; `bus` is the bus the port writes through.
    #[inline]
    pub(crate) fn app_view<'p, B: fpgamap::Bus>(
        &'p mut self,
        bus: &'p mut B,
    ) -> (&'p mut app::command::App, AppPorts<'p, 'static, B>) {
        let (ac, take_run) = (&mut self.acquire, &mut self.take_run);
        (&mut self.app, AppPorts { ac, take_run, bus, scan_page: None })
    }

    /// `app_view` for work that can start the acquisition: its start shows `page` before a scan.
    pub(crate) fn app_view_paged<'p, 'q, B: fpgamap::Bus>(
        &'p mut self,
        bus: &'p mut B,
        page: &'p mut ScanPage<'q>,
    ) -> (&'p mut app::command::App, AppPorts<'p, 'q, B>) {
        let (ac, take_run) = (&mut self.acquire, &mut self.take_run);
        (&mut self.app, AppPorts { ac, take_run, bus, scan_page: Some(page) })
    }
}
