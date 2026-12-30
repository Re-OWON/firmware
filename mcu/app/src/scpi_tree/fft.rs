//! `:FFT`: the options of the FFT view, as Measure > FFT shows them, and the peak table.

use super::{Instrument, OFF_ON, Remote, TreeItem, fixed, sci};
use core::fmt::Write;
use scope_core::channel::ChannelId;
use scope_core::fft::{self, MenuItem, Source, Unit};
use scope_core::fft_peaks::{self, PeakTable};
use scpi::{Call, Error, Node, Response};
use ui::fft_label::{FftLabel, level_offset_tenths};

/// A set of a view option: ON / OFF as a boolean, else a word of `vocab` (the option order of the
/// menu).
#[inline(never)]
pub(super) fn fft_set(
    item: MenuItem,
    vocab: &[&str],
    i: &mut Remote,
    call: &mut Call,
) -> Result<(), Error> {
    let option = if item == MenuItem::OnOff {
        u8::from(call.params.boolean()?)
    } else {
        call.params.choice(vocab)? as u8
    };
    call.params.done()?;
    let math_on = i.settings().math() != 0;
    let view = item.choose(i.fft(), option, math_on).ok_or(Error::SETTINGS_CONFLICT)?;
    i.set_fft(view)
}

#[inline(never)]
pub(super) fn fft_query(
    item: MenuItem,
    vocab: &[&str],
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    out.write_str(vocab[usize::from(item.option_of(&i.fft()))])?;
    Ok(())
}

/// `:FFT:PEAK?`: the peak table of the spectrum the screen's table is of, whether the table is
/// shown or not. A view this message changed has no spectrum yet.
fn peak_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let view = i.fft();
    if !view.on {
        return Err(Error::SETTINGS_CONFLICT);
    }
    let shown = i.meas_setup();
    let rate_milli_sps = shown.acq().derive().rate_milli_sps();
    let traces = i.facts().fft_traces;
    let lane = FftLabel::table_lane(&view, [shown.ch[0].on, shown.ch[1].on], traces);
    let table = if view == i.facts().fft {
        fft_peaks::build(&traces[lane], &view, rate_milli_sps)
    } else {
        PeakTable::EMPTY
    };
    let channel = match view.source {
        Source::Math => None, // no volt scale: dBFS
        Source::Both { .. } => Some(ChannelId::of(lane == 1)),
        Source::Ch1 => Some(ChannelId::Ch1),
        Source::Ch2 => Some(ChannelId::Ch2),
    };
    let off_tenths = channel
        .filter(|_| view.unit == Unit::DbV)
        .map_or(0, |c| level_offset_tenths(shown.ch[c.index()].range, i.probe(c)));
    let (start, stop) = fft::range_milli_hz(&view, rate_milli_sps);
    let mut rows = (0..fft_peaks::ROWS).map_while(|n| table.row(n, start, stop)).peekable();
    if rows.peek().is_none() {
        out.write_str("9.91e37,9.91e37")?;
    }
    for (n, peak) in rows.enumerate() {
        if n > 0 {
            out.write_str(",")?;
        }
        sci(out, peak.milli_hz.min(i64::MAX as u64) as i64, -3, 6)?;
        out.write_str(",")?;
        fixed(out, i64::from(peak.tenth_db + off_tenths), 10, 1)?;
    }
    Ok(())
}

macro_rules! fft_node {
    ($kw:expr, $item:ident, $vocab:expr) => {
        item!($kw, TreeItem::Fft(MenuItem::$item, $vocab))
    };
}

pub(super) static FFT: [Node<Instrument>; 7] = [
    fft_node!("DISPlay", OnOff, OFF_ON),
    fft_node!("SOURce", Source, &["CH1", "CH2", "MATH", "BOTH"]),
    fft_node!("WINDow", Window, &["HANN", "RECTangle", "FLATtop"]),
    fft_node!("MODE", Mode, &["NORMal", "AVERage", "MAXHold"]),
    fft_node!("ZOOM", Zoom, &["1", "2", "4", "8"]),
    fft_node!("UNIT", Unit, &["DB", "LINear", "DBV"]),
    node!("PEAK", None, Some(peak_q)),
];
