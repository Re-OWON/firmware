//! The :DATa:WAVe:SCReen nodes: the screen data frames and the header JSON.
use super::{
    ACQ_TYPE, ByteCount, CH_SRC, COUPLING, DEPMEM, DecodeReply, Instrument, ON_OFF, PROBE, Remote,
    SLOPE, SWEEP, ScreenRead, TRIG_COUPLING, eng_sig, fixed, level_text, status_word, vocab_word,
};
use core::fmt::{self, Write};
use fpgamap::acq::{TB_LABEL, tb_ns};
use fpgamap::fe::PX_PER_DIV;
use fpgamap::measure::{self, Value};
use fpgamap::num::div_round;
use fpgamap::user;
use fpgamap::window::SCREEN_POINTS;
use scpi::{Call, Error, Node, Response};
use ui::menu::Setting;

// ---- waveform data (:DATa:WAVe:SCReen*) ----

/// Sample rate as the HEAD reply prints it: '250KSa/s', '25MSa/s', '125MSa/s' (capital K; up to 2
/// decimals), from milli-Sa/s so slow rates keep their fraction ('250mSa/s', '2.5Sa/s').
pub(crate) fn rate_text(out: &mut dyn Write, milli_sps: u64) -> fmt::Result {
    let (div, prefix) = match milli_sps {
        1_000_000_000_000.. => (1_000_000_000_000, "G"),
        1_000_000_000.. => (1_000_000_000, "M"),
        1_000_000.. => (1_000_000, "K"),
        1_000.. => (1_000, ""),
        _ => (1, "m"),
    };
    write!(out, "{}", milli_sps / div)?;
    let mut frac = (milli_sps % div) * 100 / div;
    if frac != 0 {
        let mut digits = 2;
        while frac % 10 == 0 {
            frac /= 10;
            digits -= 1;
        }
        write!(out, ".{frac:0digits$}")?;
    }
    write!(out, "{prefix}Sa/s")
}

/// The status JSON of the HEAD reply (key order and value kinds as the original firmware sends
/// them). Values = the model (as the matching queries). TIMEBASE SCALE = the s/div label
/// (`TB_LABEL`: '1.0ms', '10us', '1000s'); CHn SCALE at the tip, 3 digits, ' ' for no prefix ('1.00
/// V', '20.0mV'); OFFSET / HOFFSET in pixels (25 per division); FREQUENCE Hz '%.3f' (0 = no value);
/// FULLSCREEN 600 always, DATALEN = 600 too except a running roll record (`Instrument::screen_len`:
/// its written points); SLOWMOVE -1; Trig Level as :TRIGger:EDGe:LEVel? ('0.00V'). IDN / MODEL =
/// the strings of the original firmware ('owon_v1.2', the update tag 'HDS272SE_1') because tools
/// key on them; `:MODel?` / the `*IDN?` version field name the own firmware.
pub(super) fn head_json(i: &Remote, w: &mut dyn Write) -> fmt::Result {
    let menu = i.menu();
    let word = |s: Setting, vocab: &[&'static str]| vocab_word(&menu, s, vocab);
    let shown = &i.meas_setup();
    // one setup for the whole header = the shown acquisition (the one CHn? / FREQUENCE describe, also during an
    // autoset), or the user's when a set of this message is pending (the next acquisition starts with it).
    let setup = i.pending_user().unwrap_or(shown);
    let tb_ns_now = tb_ns(setup.tb as usize) as i64;
    w.write_str("{\"TIMEBASE\":{\"SCALE\":\"")?;
    w.write_str(TB_LABEL[(setup.tb as usize).min(TB_LABEL.len() - 1)])?;
    write!(
        w,
        "\",\"HOFFSET\":{}}},",
        div_round(setup.h_pos_ps.saturating_mul(i64::from(PX_PER_DIV)), tb_ns_now * 1000)
    )?;
    write!(
        w,
        "\"SAMPLE\":{{\"FULLSCREEN\":{n},\"SLOWMOVE\":-1,\"DATALEN\":{len},\"SAMPLERATE\":\"",
        n = SCREEN_POINTS,
        len = i.screen_len()
    )?;
    rate_text(w, setup.acq().rate_milli_sps())?;
    write!(
        w,
        "\",\"TYPE\":\"{}\",\"DEPMEM\":\"{}\"}},\"CHANNEL\":[",
        word(Setting::Acquisition, ACQ_TYPE),
        word(Setting::RecordLength, DEPMEM)
    )?;
    let per_ch = [
        (Setting::Ch1Switch, Setting::Ch1Coupling, Setting::Ch1Probe),
        (Setting::Ch2Switch, Setting::Ch2Coupling, Setting::Ch2Probe),
    ];
    for (c, &(on, coupling, probe)) in per_ch.iter().enumerate() {
        write!(
            w,
            "{}{{\"NAME\":\"CH{}\",\"DISPLAY\":\"{}\",\"COUPLING\":\"{}\",\"PROBE\":\"{}\",\"SCALE\":\"",
            if c == 0 { "" } else { "," },
            c + 1,
            word(on, ON_OFF),
            word(coupling, COUPLING),
            word(probe, PROBE)
        )?;
        eng_sig(
            w,
            i.tip_vdiv_uv_of(setup, c) as i64,
            -6,
            3,
            " ",
            if i.menu()[probe as usize] >= user::PROBE_AMP_FIRST { "A" } else { "V" },
        )?;
        write!(w, "\",\"OFFSET\":{},\"FREQUENCE\":", setup.ch[c].pos)?;
        let freq =
            i.meas()[c].as_ref().and_then(|u| measure::value(u, shown, c, measure::Kind::Freq));
        let mhz = match freq {
            Some(Value::MilliHz(mhz)) => mhz.min(i64::MAX as u64) as i64,
            _ => 0,
        };
        fixed(w, mhz, 1000, 3)?;
        w.write_str("}")?;
    }
    write!(
        w,
        "],\"DATATYPE\":\"SCREEN\",\"RUNSTATUS\":\"{}\",\"IDN\":\"owon_v1.2\",\"MODEL\":\"HDS272SE_1\",",
        status_word(i.facts.status)
    )?;
    write!(
        w,
        "\"Trig\":{{\"Mode\":\"SINGle\",\"Type\":\"Edge\",\"Items\":{{\"Channel\":\"{}\",\"Level\":\"",
        word(Setting::TriggerSource, CH_SRC)
    )?;
    level_text(i, w)?;
    write!(
        w,
        "\",\"Edge\":\"{}\",\"Coupling\":\"{}\",\"Sweep\":\"{}\"}}}}}}",
        word(Setting::TriggerSlope, SLOPE),
        word(Setting::TriggerCoupling, TRIG_COUPLING),
        word(Setting::TriggerMode, SWEEP)
    )
}

/// 4-byte little-endian length + the JSON (no '\n' after it).
fn head_q(i: &mut Remote, call: &mut Call, out: &mut Response) -> Result<(), Error> {
    call.params.done()?;
    let mut n = ByteCount(0); // the length prefix comes before the JSON
    head_json(i, &mut n)?;
    out.raw();
    out.bytes(&(n.0 as u32).to_le_bytes())?;
    head_json(i, out)?;
    Ok(())
}

/// 4-byte little-endian length + the signed screen bytes (the record format of the original
/// firmware: 25 per division, 0 = the screen centre, the trace position included): 600 of them, a
/// running roll record only its written points (the length header = their count, 0 = no data
/// bytes), a held deep record cut by a stop request only its written points (ZIP: whole (max, min)
/// pairs, an even count, `Window::screen_cut`). One fresh read-out of the shown acquisition,
/// cooperative (ScreenRead): the first run suspends the message, the resumed run answers; no record
/// (no source, no READY, e.g. at the slowest timebases, or the acquisition changed meanwhile) =
/// -230 and no reply.
pub(super) fn screen_q<const C: usize>(
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    screen_query(C, i, call, out)
}

/// Shared body of the `screen_q` instances (one body in flash, the stubs only pass the channel).
#[inline(never)]
fn screen_query(
    c: usize,
    i: &mut Remote,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    match i.screen {
        ScreenRead::Unavailable => Err(Error::DATA_STALE),
        ScreenRead::Idle => {
            i.screen_request = Some(c);
            i.decode_reply = DecodeReply::Idle; // the message waits for this record only
            Err(Error::SUSPEND)
        }
        ScreenRead::NoRecord => {
            i.screen = ScreenRead::Idle;
            Err(Error::DATA_STALE)
        }
        ScreenRead::Ready(codes) => {
            i.screen = ScreenRead::Idle; // a later CHn? of the message takes its own record
            out.raw();
            out.bytes(&(codes.len() as u32).to_le_bytes())?;
            // the bytes of the codes (i8 as u8), the first error ends the reply
            for &code in codes {
                out.bytes(&[code as u8])?;
            }
            Ok(())
        }
    }
}

static SCREEN_CHILDREN: [Node<Instrument>; 3] = [
    node!("HEAD", None, Some(head_q)),
    node!("CH1", None, Some(screen_q::<0>)),
    node!("CH2", None, Some(screen_q::<1>)),
];
/// `:DATa:WAVe:SCReen?` = CH1.
static WAVE: [Node<Instrument>; 1] = [node!("SCReen", None, Some(screen_q::<0>), &SCREEN_CHILDREN)];
pub(super) static DATA: [Node<Instrument>; 1] = [branch!("WAVe", &WAVE)];
