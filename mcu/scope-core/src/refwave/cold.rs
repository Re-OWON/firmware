//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::timebase::Tb;

/// Encode the record of `info` + the words of `spans` (columns 0..COLS; a missing column EMPTY),
/// each with its part in `tips` (`Span::with_tip`; empty = a trace without tips), into `out` (the
/// whole cluster). false = a field or a span is out of range: `out` holds no record.
// Use: key / console path.
#[inline(never)] // never a part of a hot caller
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn encode(info: &Info, spans: &[Span], tips: &[Span], out: &mut [u8; CLUSTER]) -> bool {
    if !info.valid() {
        return false;
    }
    out.fill(0xFF);
    out[0..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    (out[SOURCE_AT], out[RANGE_AT], out[TB_AT], out[PROBE_AT]) =
        (info.source, info.range, info.tb as u8, info.probe);
    for c in 0..COLS {
        let at = |lane: &[Span]| lane.get(c).copied().unwrap_or(crate::spans::EMPTY);
        let w = word(at(spans).with_tip(at(tips)));
        if !word_ok(w) {
            return false;
        }
        out[WORDS_AT + 2 * c..WORDS_AT + 2 * c + 2].copy_from_slice(&w.to_le_bytes());
    }
    let crc = crc(&out[..CRC_AT]);
    out[CRC_AT..RECORD_LEN].copy_from_slice(&crc.to_le_bytes());
    true
}

/// The record in `out` (of `encode`) is of a spectrum of the view `view`.
#[inline(always)] // a part of its one caller, the save
pub fn encode_spectrum(view: &SpectrumView, out: &mut [u8; CLUSTER]) {
    out[SPECTRUM_AT..SPECTRUM_CRC_AT].copy_from_slice(view.stored());
    let crc = crc(&out[..SPECTRUM_CRC_AT]);
    out[SPECTRUM_CRC_AT..SPECTRUM_CRC_AT + 4].copy_from_slice(&crc.to_le_bytes());
}

/// The view of the spectrum a record holds (valid after `decode`); None = a time trace.
#[inline(always)] // a part of its one caller, the load
pub fn spectrum(b: &[u8; CLUSTER]) -> Option<SpectrumView> {
    b[SPECTRUM_AT..].first_chunk().and_then(SpectrumView::of_stored)
}

/// `decode` with the reason: the magic tells a slot never saved from one that was saved and does
/// not read.
// Use: key / console path.
#[inline(never)] // never a part of a hot caller
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn classify(b: &[u8; CLUSTER]) -> Result<Info, Stale> {
    if b[0..4] != MAGIC {
        return Err(Stale::Empty);
    }
    if u16::from_le_bytes([b[4], b[5]]) != VERSION {
        return Err(Stale::OtherFormat);
    }
    let Some(tb) = Tb::from_index(b[TB_AT].into()) else {
        return Err(Stale::Lost);
    };
    let info = Info { source: b[SOURCE_AT], range: b[RANGE_AT], tb, probe: b[PROBE_AT] };
    let sealed =
        |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]) == crc(&b[..at]);
    let ok = sealed(CRC_AT)
        && (b[SPECTRUM_AT] > 1 || sealed(SPECTRUM_CRC_AT))
        && info.valid()
        && words(b).all(word_ok);
    if ok { Ok(info) } else { Err(Stale::Lost) }
}
