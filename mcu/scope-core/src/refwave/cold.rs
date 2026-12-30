//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::spans::EMPTY;
use crate::timebase::Tb;

/// Encode the record of `info` + the words of `spans` (columns 0..COLS; an EMPTY or missing column
/// is taken from `marked`, EMPTY if it has none) into `out` (the whole cluster). false = a field or
/// a span is out of range: `out` holds no record.
// Use: key / console path.
#[inline(never)] // never a part of a hot caller
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn encode(info: &Info, spans: &[Span], marked: &[Span], out: &mut [u8; CLUSTER]) -> bool {
    if !info.valid() {
        return false;
    }
    out.fill(0xFF);
    out[0..4].copy_from_slice(&MAGIC);
    out[4..6].copy_from_slice(&VERSION.to_le_bytes());
    (out[SOURCE_AT], out[RANGE_AT], out[TB_AT], out[PROBE_AT]) =
        (info.source, info.range, info.tb as u8, info.probe);
    for c in 0..COLS {
        let mut drawn = [spans, marked].into_iter().filter_map(|lane| lane.get(c).copied());
        let w = drawn.find(|&s| s != EMPTY).map_or(EMPTY_RECORD_WORD, word);
        if !word_ok(w) {
            return false;
        }
        out[WORDS_AT + 2 * c..WORDS_AT + 2 * c + 2].copy_from_slice(&w.to_le_bytes());
    }
    let crc = crc(&out[..CRC_AT]);
    out[CRC_AT..RECORD_LEN].copy_from_slice(&crc.to_le_bytes());
    true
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
    let ok = u32::from_le_bytes([b[CRC_AT], b[CRC_AT + 1], b[CRC_AT + 2], b[CRC_AT + 3]])
        == crc(&b[..CRC_AT])
        && info.valid()
        && words(b).all(word_ok);
    if ok { Ok(info) } else { Err(Stale::Lost) }
}
