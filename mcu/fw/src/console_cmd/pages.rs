//! Console domain handler: paged take-run / FFT dumps (cold: mcu/README.md, flash placement). The
//! reply text is `console::reply::pages` (plain values in, text pinned by the host tests there).
use crate::pass::state::AcqState;
use crate::take_run;
use console::reply::pages as reply;
use console::{Line, PageCmd};
use scope_core::take::{FftSource, FftTake};

const _: () = assert!(reply::SPAN_PAGE_COLS * 30 == scope_core::spans::SPAN_COLS);
const _: () = assert!(reply::FFT_PAGE_COLS * 10 == scope_core::fft_mcu::COLUMNS);

/// Console lines of the paged take-run dumps of the shown run: spans (SHADOWS?), seen (SHADOWC?),
/// raw FFT input (SHADOWR?), FFT result (SHADOWF?).
#[inline(never)]
pub(super) fn console_pages(out: &mut Line, cmd: PageCmd, acq: &AcqState) {
    // the plot columns of a page: lane A top / bottom, lane B top / bottom
    let page_cols = |sp: &[&[scope_core::spans::Span]; 2],
                     page: u8|
     -> [reply::SpanCols; reply::SPAN_PAGE_COLS] {
        core::array::from_fn(|i| {
            let c = usize::from(page) * reply::SPAN_PAGE_COLS + i;
            (sp[0][c].top, sp[0][c].bottom, sp[1][c].top, sp[1][c].bottom)
        })
    };
    match cmd {
        PageCmd::Spans(page) => {
            // only the finished run of the shown record
            match acq
                .take_run
                .current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record())
                .map(|c| c.1)
            {
                None => out.say(reply::none("SHADOWS")),
                Some(gen) => out.say(reply::spans(
                    "SHADOWS",
                    gen,
                    page,
                    &page_cols(&[&acq.take_run.spans()[0], &acq.take_run.spans()[1]], page),
                )),
            }
        }
        PageCmd::Seen(page) => {
            // only the last SHADOW? compare of the shown record (cleared by a take-run start)
            match acq
                .take_run
                .current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record())
                .and_then(|c| acq.take_run.seen(c.1).map(|sp| (c.1, sp)))
            {
                None => out.say(reply::none("SHADOWC")),
                Some((gen, sp)) => {
                    out.say(reply::spans(
                        "SHADOWC",
                        gen,
                        page,
                        &page_cols(&[&sp[0], &sp[1]], page),
                    ));
                }
            }
        }
        PageCmd::Raw(page) => raw_page(out, page, acq),
        PageCmd::Spectrum(page) => fft_page(out, page, acq),
    }
}

/// SHADOWR?: one raw FFT input page of the shown run. Own frame (its page buffer stays out of
/// console_pages's frame).
#[inline(never)]
fn raw_page(out: &mut Line, page: u8, acq: &AcqState) {
    // only the finished RAW run of the shown record
    let gen = acq
        .take_run
        .current(acq.app.acq_setup().as_ref(), acq.acquire.engine.record())
        .map(|c| c.1);
    match gen.zip(acq.take_run.raw_page(page as usize)) {
        None => out.say(reply::none("SHADOWR")),
        Some((g, codes)) => out.say(reply::raw(g, page, &codes)),
    }
}

/// SHADOWF?: the FFT result: the summary (no page) of the newest finished FFT run of the shown
/// record, also while a loop run is Running; the column pages of the shown run (run-bound). Own
/// frame.
#[inline(never)]
fn fft_page(out: &mut Line, page: Option<u8>, acq: &AcqState) {
    let (setup, rec) = (acq.app.acq_setup(), acq.acquire.engine.record());
    let Some(page) = page else {
        return fft_summary_reply(out, acq.take_run.latest_fft(setup.as_ref(), rec).as_ref());
    };
    // only the finished run of the shown record
    let gen = acq.take_run.current(setup.as_ref(), rec).map(|c| c.1);
    fft_page_reply(out, gen.and(acq.take_run.fft()).map(|f| f.cols.as_slice()), page);
}

/// The `src` of the `SHADOWF` line: 1 CH1, 2 CH2, 3 Math (the lane + 1).
const fn summary_src(take: &FftTake) -> u8 {
    match take.source {
        FftSource::Ch1 => 1,
        FftSource::Ch2 => 2,
        FftSource::Math => 3,
    }
}

/// The `SHADOWF` summary line of `latest`; `-` = no finished FFT run of the shown record.
#[inline(never)]
fn fft_summary_reply(out: &mut Line, latest: Option<&take_run::LatestFft>) {
    let Some(l) = latest else { return out.say(reply::none("SHADOWF")) };
    out.say(reply::fft_summary(&reply::FftSummary {
        gen: l.gen,
        n: l.take.size.n() as usize,
        src: summary_src(&l.take),
        window: l.window,
        peak_bin: l.peak_bin_of_take(),
        peak_code: l.peak_code,
        kept: l.kept,
        view: l.view.map(|(c, m)| reply::FftView {
            start_bin: c.start_bin,
            zoom: c.zoom,
            mode: c.mode.wire_code(),
            avg_k: c.avg_k,
            linear: c.unit.is_linear(),
            ref_code: c.ref_code,
            gain: c.gain,
            shown_start: scope_core::fft_mcu::Fold { start: c.start_bin, zoom: c.zoom.min(3) }
                .clamped_start(c.points()),
            marker: m.map(usize::from),
        }),
    }));
}

/// One page of `FFT_PAGE_COLS` display columns of the shown run's FFT; `-` = no finished FFT run of
/// the shown record.
#[inline(never)]
fn fft_page_reply(out: &mut Line, cols: Option<&[i16]>, page: u8) {
    match cols {
        None => out.say(reply::none("SHADOWF")),
        Some(cols) => out.say(reply::fft_columns(
            page,
            cols.iter()
                .skip(usize::from(page) * reply::FFT_PAGE_COLS)
                .take(reply::FFT_PAGE_COLS)
                .copied(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use scope_core::take::FftSize;

    /// The `SHADOWF` `src` names the lane + 1 (it printed 1 for a Math take).
    #[test]
    fn shadowf_src_is_lane_plus_one() {
        let src = |source| summary_src(&FftTake { size: FftSize::K8, source });
        assert_eq!([src(FftSource::Ch1), src(FftSource::Ch2), src(FftSource::Math)], [1, 2, 3]);
    }
}
