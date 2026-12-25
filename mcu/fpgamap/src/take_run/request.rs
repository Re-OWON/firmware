//! What a run of the take-run is asked for (`TakeRunner::start`).

use super::*;

/// The record a run reads.
#[derive(Clone, Copy)]
pub struct RunRecord<'a> {
    /// The acquisition that made the record; None = nothing was started (the run is refused).
    pub setup: Option<&'a Setup>,
    /// The record stands still for the run (acquire::held); false = the run is refused.
    pub held: bool,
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
    /// last result and carry no take.
    pub defer: bool,
    /// The decode read (scope_core::take::Config::decode; the fw loop's runs), dropped when the run
    /// carries the FFT take.
    pub decode: Option<scope_core::take::DecodeTake>,
}
