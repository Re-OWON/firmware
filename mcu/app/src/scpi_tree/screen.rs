//! The :DATa:WAVe:SCReen nodes: the screen data frames and the header JSON.
use super::{
    ACQ_TYPE, CH_SRC, COUPLING, Instrument, Need, OFF_ON, PROBE, Remote, SLOPE, SWEEP, ScreenRead,
    Suspended, TRIG_COUPLING, TRIG_TYPE, TreeItem, eng_sig, fixed, level_text, status_word,
    vocab_word, word,
};
use core::fmt::{self, Write};
use scope_core::acq::{AcqChoice, AcqMode, TrigKind};
use scope_core::channel::ChannelId;
use scope_core::fe::PX_PER_DIV;
use scope_core::measure::{self, Value};
use scope_core::num::cold::{div_round, mul_sat};
use scope_core::text::{Signed, rounded, write_dec};
use scope_core::user;
use scope_core::window::SCREEN_POINTS;
use scpi::{Call, Error, Node, Response, Stop};
use ui::main_screen::record_len;
use ui::menu::Setting;

// ---- waveform data (:DATa:WAVe:SCReen*) ----

/// Sample rate as the HEAD reply prints it: '250KSa/s', '25MSa/s', '125MSa/s' (capital K; up to 2
/// decimals), from milli-Sa/s so slow rates keep their fraction ('250mSa/s', '2.5Sa/s').
pub(crate) fn rate_text(mut out: &mut dyn Write, milli_sps: u64) -> fmt::Result {
    let (div, prefix) = match milli_sps {
        1_000_000_000_000.. => (1_000_000_000_000, "G"),
        1_000_000_000.. => (1_000_000_000, "M"),
        1_000_000.. => (1_000_000, "K"),
        1_000.. => (1_000, ""),
        _ => (1, "m"),
    };
    write_dec(&mut out, milli_sps / div, 0)?;
    let mut frac = (milli_sps % div) * 100 / div;
    if frac != 0 {
        let mut digits = 2;
        while frac % 10 == 0 {
            frac /= 10;
            digits -= 1;
        }
        out.write_char('.')?;
        write_dec(&mut out, frac, digits)?;
    }
    write!(out, "{prefix}Sa/s")
}

/// The status JSON of the HEAD reply (key order and value kinds as the original firmware sends
/// them). Values = the model (as the matching queries). TIMEBASE SCALE = the s/div label
/// (`Tb::label`: '1.0ms', '10us', '1000s'); CHn SCALE at the tip, 3 digits, ' ' for no prefix
/// ('1.00 V', '20.0mV'); OFFSET / HOFFSET in pixels (25 per division); FREQUENCE Hz '%.3f' (0 = no
/// value); FULLSCREEN 600 always, DATALEN = 600 too except a roll record that is not full and a cut
/// deep one (`Instrument::screen_len`: the written points); DEPMEM = the record length as the top
/// bar writes it; SLOWMOVE -1; Trig Level as :TRIGger:EDGe:LEVel? ('0.00V'), Type 'Edge' or the
/// :TRIGger:TYPE? word of another type. IDN = the string of the original firmware
/// ('owon_v1.2') and MODEL = the tag as `:MODel?`, because tools key on them; the `*IDN?` version
/// field names the own firmware.
pub(super) fn head_json(i: &Remote, w: &mut dyn Write) -> fmt::Result {
    let menu = i.menu();
    let shown = &i.meas_setup();
    // one setup for the whole header = the shown acquisition (the one CHn? / FREQUENCE describe,
    // also during an autoset), or the user's when a set of this message is pending (the next
    // acquisition starts with it)
    let setup = i.pending_user().unwrap_or(shown);
    // a held record: the time base of its picture, whose points CHn? returns
    let tb = i.held_record().map_or(setup.tb, |held| held.picture_tb_after(i.user()));
    w.write_str("{\"TIMEBASE\":{\"SCALE\":\"")?;
    w.write_str(tb.label())?;
    w.write_str("\",\"HOFFSET\":")?;
    let h_offset_px =
        div_round(mul_sat(setup.h_pos_ps, i64::from(PX_PER_DIV)), tb.ns() as i64 * 1000);
    rounded(w, h_offset_px, 0, 0)?;
    write!(
        w,
        "}},\"SAMPLE\":{{\"FULLSCREEN\":{n},\"SLOWMOVE\":-1,\"DATALEN\":{len},\"SAMPLERATE\":\"",
        n = SCREEN_POINTS,
        len = i.screen_len()
    )?;
    rate_text(w, setup.acq().derive().rate_milli_sps())?;
    let kind = match setup.mode {
        // Acquisition ETS builds its picture from Sample records
        AcqMode::Sample if i.settings().ets() => AcqChoice::Ets as usize,
        mode => mode as usize,
    };
    write!(w, "\",\"TYPE\":\"{}\",\"DEPMEM\":\"", word(ACQ_TYPE, kind))?;
    record_len(&mut &mut *w, setup.depth.samples())?;
    w.write_str("\"},\"CHANNEL\":[")?;
    for (ch, probe) in ChannelId::BOTH.into_iter().zip([Setting::Ch1Probe, Setting::Ch2Probe]) {
        let c = ch.index();
        write!(
            w,
            "{}{{\"NAME\":\"CH{}\",\"DISPLAY\":\"{}\",\"COUPLING\":\"{}\",\"PROBE\":\"{}\",\"SCALE\":\"",
            if c == 0 { "" } else { "," },
            c + 1,
            word(OFF_ON, setup.ch[c].on.into()),
            word(COUPLING, setup.ch[c].coupling as usize),
            vocab_word(menu, probe, PROBE)
        )?;
        eng_sig(
            w,
            i.tip_vdiv_uv_of(setup, ch) as i64,
            -6,
            3,
            " ",
            if menu[probe as usize] >= user::PROBE_AMP_FIRST { "A" } else { "V" },
        )?;
        write!(w, "\",\"OFFSET\":{},\"FREQUENCE\":", Signed(setup.ch[c].pos))?;
        let freq = i
            .meas()
            .and_then(|m| m[c].as_ref())
            .and_then(|u| measure::value(u, shown, ch, measure::Kind::Freq));
        let mhz = match freq {
            Some(Value::MilliHz(mhz)) => mhz.min(i64::MAX as u64) as i64,
            _ => 0,
        };
        fixed(w, mhz, 1000, 3)?;
        w.write_str("}")?;
    }
    write!(
        w,
        "],\"DATATYPE\":\"SCREEN\",\"RUNSTATUS\":\"{}\",\"IDN\":\"owon_v1.2\",\"MODEL\":\"{}\",",
        status_word(i.facts().status),
        i.inst.model.tag
    )?;
    let kind = match setup.trig_qual.kind {
        TrigKind::Edge => "Edge", // the word of the original firmware
        other => word(TRIG_TYPE, other as usize), // one word per kind
    };
    write!(
        w,
        "\"Trig\":{{\"Mode\":\"SINGle\",\"Type\":\"{kind}\",\"Items\":{{\"Channel\":\"{}\",\"Level\":\"",
        word(CH_SRC, setup.trig_channel().index())
    )?;
    level_text(i, setup, w)?;
    write!(
        w,
        "\",\"Edge\":\"{}\",\"Coupling\":\"{}\",\"Sweep\":\"{}\"}}}}}}",
        word(SLOPE, setup.slope as usize),
        word(TRIG_COUPLING, setup.trig_ac.into()),
        word(SWEEP, setup.sweep as usize)
    )
}

/// 4-byte little-endian length + the JSON (no '\n' after it).
#[inline(never)]
pub(super) fn head_query(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Stop> {
    call.params.done()?;
    i.settle_stop()?;
    Ok(out.counted(|out| Ok(head_json(i, out)?))?)
}

/// Screen codes written at once.
const CODES_PART: usize = 32;

/// 4-byte little-endian length + the signed screen bytes (the record format of the original
/// firmware: 25 per division, 0 = the screen centre, the trace position included): 600 of them, a
/// roll record, running or held, only its written points (the length header = their count, 0 = no
/// data bytes), a held deep record cut by a stop request only its written points (ZIP: whole (max,
/// min) pairs, an even count, `Window::screen_cut`). One fresh read-out of the shown acquisition,
/// cooperative (ScreenRead): the first run suspends the message, the resumed run answers; no record
/// (no source, no READY, e.g. at the slowest timebases, or the acquisition changed meanwhile) =
/// -230 and no reply.
#[inline(never)]
pub(super) fn screen_query(
    c: ChannelId,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Stop> {
    call.params.done()?;
    i.settle_stop()?;
    i.suspended = Suspended::Idle; // the resumed run: its wait ended
    match i.screen {
        ScreenRead::Unchecked if !i.facts().screen_available => Err(Error::DATA_STALE.into()),
        ScreenRead::Unchecked | ScreenRead::Idle => {
            i.suspended = Suspended::Asked(Need::Record { ch: c });
            Err(Stop::Suspended)
        }
        ScreenRead::NoRecord => {
            i.screen = ScreenRead::Idle;
            Err(Error::DATA_STALE.into())
        }
        ScreenRead::Ready(codes) => {
            i.screen = ScreenRead::Idle; // a later CHn? of the message takes its own record
            Ok(out.counted(|out| {
                for part in codes.chunks(CODES_PART) {
                    let mut bytes = [0; CODES_PART];
                    for (byte, &code) in bytes.iter_mut().zip(part) {
                        *byte = code as u8;
                    }
                    out.bytes(&bytes[..part.len()])?;
                }
                Ok(())
            })?)
        }
    }
}

static SCREEN_CHILDREN: [Node<Instrument>; 3] = [
    item!("HEAD", TreeItem::ScreenHead),
    item!("CH1", TreeItem::Screen(ChannelId::Ch1)),
    item!("CH2", TreeItem::Screen(ChannelId::Ch2)),
];
/// `:DATa:WAVe:SCReen?` = CH1.
static WAVE: [Node<Instrument>; 1] =
    [parent!("SCReen", TreeItem::Screen(ChannelId::Ch1), &SCREEN_CHILDREN)];
pub(super) static DATA: [Node<Instrument>; 1] = [branch!("WAVe", &WAVE)];
