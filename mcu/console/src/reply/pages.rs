//! Paged take-run dumps: `SHADOWS?`, `SHADOWC?` (span pages), `SHADOWR?` (raw FFT input),
//! `SHADOWF?` (FFT summary / columns).
use super::line;
use crate::ReplyText;
use core::fmt::Write;
use scope_core::text::Signed;

/// One plot column of the span pages: lane A top / bottom, lane B top / bottom.
pub type SpanCols = (i8, i8, i8, i8);

/// Plot columns of one `SHADOWS?` / `SHADOWC?` page (the grammar bound 0..29 in `parse/table.rs`).
pub const SPAN_PAGE_COLS: usize = 10;
/// Display columns of one `SHADOWF? <p>` page (the grammar bound 0..9 in `parse/table.rs`).
pub const FFT_PAGE_COLS: usize = 30;

/// `<label> -` (no finished run of the shown record), label `SHADOWS` / `SHADOWC` / `SHADOWR` /
/// `SHADOWF`.
pub fn none(label: &str) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "{label} -");
    })
}

/// `<label> gen <g> <page> <top>/<bottom>,<top>/<bottom> ..` (label `SHADOWS` / `SHADOWC`; 10
/// columns per page).
pub fn spans<'a>(label: &'a str, gen: u32, page: u8, cols: &'a [SpanCols]) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "{} gen {} {}", label, gen, u32::from(page));
        for c in cols {
            let _ = write!(
                out,
                " {}/{},{}/{}",
                Signed(c.0.into()),
                Signed(c.1.into()),
                Signed(c.2.into()),
                Signed(c.3.into())
            );
        }
    })
}

/// `SHADOWR gen <g> <page> <codes as 2 hex digits each>`.
pub fn raw(gen: u32, page: u8, codes: &[i8]) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(out, "SHADOWR gen {} {} ", gen, u32::from(page));
        let _ = out.put_hex(codes.iter().map(|&c| c as u8));
    })
}

/// The FFT view part of the `SHADOWF` summary (scope_core::fft::Fft of the run + the marker
/// column).
pub struct FftView {
    pub start_bin: u16,
    pub zoom: u8,
    pub mode: u8,
    pub avg_k: u8,
    pub linear: bool,
    pub ref_code: u16,
    pub gain: u32,
    /// The clamped start bin shown (`Fold::clamped_start`).
    pub shown_start: u16,
    pub marker: Option<usize>,
}

/// The values of the `SHADOWF` summary line.
pub struct FftSummary {
    pub gen: u32,
    pub n: usize,
    /// 1-based source channel.
    pub src: u8,
    pub window: scope_core::fft::Window,
    pub peak_bin: u16,
    pub peak_code: i16,
    pub kept: bool,
    pub view: Option<FftView>,
}

pub fn fft_summary(f: &FftSummary) -> impl ReplyText + '_ {
    line(move |out| {
        let _ = write!(
            out,
            "SHADOWF gen {} n {} src {} win {} peak {} {}",
            f.gen,
            f.n as u32,
            u32::from(f.src),
            super::names::window_name(f.window),
            u32::from(f.peak_bin),
            Signed(f.peak_code.into())
        );
        // FFT pacing: a result kept from an earlier loop run (gen = its record)
        if f.kept {
            let _ = out.put(lit!(b" kept 1"));
        }
        // FFT view: view settings, the clamped start shown, marker column
        match &f.view {
            Some(v) => {
                let _ = write!(
                    out,
                    " view start {} zoom {} mode {} k {} lin {} ref {} gain {} fstart {} marker ",
                    u32::from(v.start_bin),
                    u32::from(v.zoom),
                    u32::from(v.mode),
                    u32::from(v.avg_k),
                    u32::from(v.linear),
                    u32::from(v.ref_code),
                    v.gain,
                    u32::from(v.shown_start),
                );
                let _ = match v.marker {
                    Some(m) => write!(out, "{}", m as u32),
                    None => out.write_str("-"),
                };
            }
            None => {
                let _ = out.put(lit!(b" view -"));
            }
        }
    })
}

/// `SHADOWF <p> <30 power codes>` (columns 30p..30p+29).
pub fn fft_columns<'a>(page: u8, cols: impl Iterator<Item = i16> + 'a) -> impl ReplyText + 'a {
    line(move |out| {
        let _ = write!(out, "SHADOWF {}", u32::from(page));
        for c in cols {
            let _ = write!(out, " {}", Signed(c.into()));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reply::text;

    #[test]
    fn page_texts_and_worst_case() {
        assert_eq!(text(none("SHADOWS")), "SHADOWS -\r\n");
        let cols = [(1i8, -2i8, 3i8, -4i8); 10];
        assert_eq!(
            text(spans("SHADOWS", 5, 2, &cols)),
            "SHADOWS gen 5 2 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4 1/-2,3/-4\r\n"
        );
        text(spans("SHADOWC", u32::MAX, 29, &[(i8::MIN, i8::MIN, i8::MIN, i8::MIN); 10]));
        assert_eq!(text(raw(3, 4, &[0, -1, 127, -128])), "SHADOWR gen 3 4 00ff7f80\r\n");
        // SHADOWR? page: 128 codes (RAW FFT input), 2 hex digits each
        text(raw(u32::MAX, 127, &[-1i8; 128]));
    }

    #[test]
    fn fft_texts_and_worst_case() {
        let mut f = FftSummary {
            gen: 9,
            n: 8192,
            src: 2,
            window: scope_core::fft::Window::Hann,
            peak_bin: 100,
            peak_code: -64,
            kept: false,
            view: None,
        };
        assert_eq!(
            text(fft_summary(&f)),
            "SHADOWF gen 9 n 8192 src 2 win Hann peak 100 -64 view -\r\n"
        );
        f.kept = true;
        f.view = Some(FftView {
            start_bin: 0,
            zoom: 1,
            mode: 2,
            avg_k: 3,
            linear: true,
            ref_code: 7,
            gain: 9,
            shown_start: 5,
            marker: Some(12),
        });
        assert_eq!(
            text(fft_summary(&f)),
            "SHADOWF gen 9 n 8192 src 2 win Hann peak 100 -64 kept 1 view start 0 zoom 1 mode 2 k 3 lin 1 ref 7 gain 9 fstart 5 marker 12\r\n"
        );
        f.view = Some(FftView {
            start_bin: u16::MAX,
            zoom: u8::MAX,
            mode: u8::MAX,
            avg_k: u8::MAX,
            linear: true,
            ref_code: u16::MAX,
            gain: u32::MAX,
            shown_start: u16::MAX,
            marker: None,
        });
        text(fft_summary(&f));
        assert_eq!(text(fft_columns(2, [1i16, -2, 3].into_iter())), "SHADOWF 2 1 -2 3\r\n");
        text(fft_columns(9, [i16::MIN; 30].into_iter()));
    }
}
