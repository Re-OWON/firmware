//! What a run of the take-run is asked for (`TakeRunner::start`).

use super::*;

/// The record a run reads: finished, or standing still for the run (the caller checks it).
#[derive(Clone, Copy)]
pub struct RunRecord<'a> {
    /// The acquisition that made the record; None = nothing was started (the run is refused).
    pub setup: Option<&'a Setup>,
    pub view: RecordView,
}

/// The reads of a run beside its display and measure reads.
#[derive(Clone, Copy, Default)]
pub struct RunReads {
    /// The run FFT: source, window, RAW (no compute steps, see `TakeRunner::raw_page`).
    pub fft: Option<fft::FftRequest>,
    /// FFT pacing (loop runs paced by scope_core::take::FftPacer): the run skips the `fft` take and
    /// keeps the last result when that is finished, non-RAW, of the same acquisition setup and
    /// record generation, FFT take + window, and no FFT view change restarted the trace since
    /// (equality by construction); otherwise the run carries the take.
    pub may_keep: bool,
    /// Deferred FFT compute (loop runs): an 8K take while the last result is keepable is deferred
    /// (FFT_NEXT, the last result stays shown); while one is pending, runs of its config keep the
    /// last result and either skip the take (the pacer) or defer theirs behind the pending one
    /// (`FftWait`, `fft_pace`).
    pub defer: bool,
    /// The decode read (scope_core::take::Config::decode; the fw loop's runs), dropped when the run
    /// carries the FFT take.
    pub decode: Option<scope_core::take::DecodeTake>,
}

/// The Math choice of the fw (`TakeRunner::set_math`): the option (None = Off) and the menu probe
/// factors of CH1 / CH2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct MathChoice {
    pub(super) op: Option<OpChoice>,
    pub(super) probe: [u16; 2],
}

impl MathChoice {
    /// The math of a run on `setup`; None = no op, or a channel is off.
    pub(super) fn of_run(&self, setup: &Setup) -> Option<scope_core::chan_math::Math> {
        let op = self.op.filter(|_| setup.ch[0].on && setup.ch[1].on)?;
        Some(op.math(setup, self.probe))
    }
}

impl TakeRunner<'_> {
    /// The record depth override of `SHADOW DEPTH` (None = the menu's depth, always without
    /// `debug-cmds`).
    pub fn depth(&self) -> Option<Depth> {
        #[cfg(feature = "debug-cmds")]
        let depth = self.depth;
        #[cfg(not(feature = "debug-cmds"))]
        let depth = None;
        depth
    }

    /// `SHADOW DEPTH`: the record depth override, None = the menu's depth (the caller re-applies
    /// the menu and restarts the acquisition).
    #[cfg(feature = "debug-cmds")]
    pub fn set_depth(&mut self, depth: Option<Depth>) {
        self.depth = depth;
    }
}
