//! Raw console records (`%SETUP ..`, `%SETUP2 ..`, `%SETUP3 ..`, `%GENMOD ..`, console reply/raw.rs) as the text the `--scope` / `GENMOD=` parsers read.
//! The text parsers in main.rs stay the only readers of the values, so a record and its text fill the same structs (no second copy of the drawing).
//! The word layouts are those of the console crate (reply/keys.rs `setup`, `setup2`, `setup3`;
//! reply/device.rs `gen_mod`). The text form is the one the PC decoder `rawrec` of the unit tools
//! writes (`_setup`, `_setup2`, `_setup3`, `_genmod`); this file's tests repeat its pinned CASES.
//! Every malformed record (cut with `~`, too few or too many words, a word that is no hex number or out of its enum's range) is an `Err` with a message.
use std::fmt::Write;

/// The record `line` (`%<TAG> <words>`, a line end allowed) as text; `Err` = the message why it is
/// no record of the unit.
pub fn text_of_record(line: &str) -> Result<String, String> {
    let line = line.trim_end_matches(['\r', '\n']);
    let bad = |what: &str| format!("record {line:?}: {what}");
    if line.ends_with('~') {
        return Err(bad("cut at the line limit (ends with the ~ mark)"));
    }
    let body = line.strip_prefix('%').ok_or_else(|| bad("no % mark"))?;
    let (tag, rest) = body.find(' ').map_or((body, ""), |p| body.split_at(p));
    let mut r = Rd { s: rest, i: 0 };
    let mut out = String::new();
    let done = match tag {
        "SETUP" => setup(&mut r, &mut out),
        "SETUP2" => setup2(&mut r, &mut out),
        "SETUP3" => setup3(&mut r, &mut out),
        "GENMOD" => genmod(&mut r, &mut out),
        _ => return Err(bad("unknown tag (SETUP SETUP2 SETUP3 GENMOD)")),
    };
    done.and_then(|()| {
        if r.i == r.s.len() { Ok(()) } else { Err("more words than the record has".to_string()) }
    })
    .map_err(|e| bad(&e))?;
    Ok(out)
}

/// The tokens after `%<TAG>`: a token is ` ` + its bytes.
struct Rd<'a> {
    s: &'a str,
    i: usize,
}

type R<T> = Result<T, String>;

impl<'a> Rd<'a> {
    fn tok(&mut self) -> R<&'a str> {
        if self.s.as_bytes().get(self.i) != Some(&b' ') {
            return Err("too few words".into());
        }
        let from = self.i + 1;
        let to = self.s[from..].find(' ').map_or(self.s.len(), |p| from + p);
        self.i = to;
        if to == from { Err("too few words (empty token)".into()) } else { Ok(&self.s[from..to]) }
    }
    /// A word token: signed hex, `-` + magnitude when bit 31 is set (raw.rs `put_word`); the 32 bits.
    fn u32(&mut self) -> R<u32> {
        let t = self.tok()?;
        let (neg, mag) = t.strip_prefix('-').map_or((false, t), |m| (true, m));
        let v = (!mag.is_empty() && mag.len() <= 8 && mag.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| u32::from_str_radix(mag, 16).ok())
            .flatten()
            .filter(|&m| !neg || m <= 0x8000_0000)
            .ok_or_else(|| format!("{t:?} is no word"))?;
        Ok(if neg { v.wrapping_neg() } else { v })
    }
    fn i32(&mut self) -> R<i32> {
        self.u32().map(|v| v as i32)
    }
    /// Two word tokens: the low word, then the high word (`Rec::w64`).
    fn u64(&mut self) -> R<u64> {
        let lo = self.u32()?;
        Ok(u64::from(lo) | u64::from(self.u32()?) << 32)
    }
    /// A string token (no spaces).
    fn word(&mut self) -> R<&'a str> {
        self.tok()
    }
    /// A text field: its byte length as a word, ` `, the bytes (`Rec::text`).
    fn text(&mut self) -> R<&'a str> {
        let n = self.u32()? as usize;
        if self.s.as_bytes().get(self.i) != Some(&b' ') {
            return Err("too few words (text field)".into());
        }
        let (from, to) = (self.i + 1, self.i + 1 + n);
        let t = self.s.get(from..to).ok_or("text field longer than the record")?;
        self.i = to;
        Ok(t)
    }
}

/// An enum word as its name (console reply::names: the declaration order of the variants).
fn name<'a>(names: &[&'a str], k: u32, what: &str) -> R<&'a str> {
    names
        .get(k as usize)
        .copied()
        .ok_or_else(|| format!("{what} {k} out of range (0..{})", names.len() - 1))
}

const SWEEP: [&str; 3] = ["Auto", "Normal", "Single"]; // fpgamap acq::Sweep
const DEPTH: [&str; 6] = ["K4", "K8", "S8K", "S16K", "K32", "K64"]; // fpgamap acq::Depth
const SLOPE: [&str; 2] = ["Rising", "Falling"]; // fpgamap acq::Slope
const ACQ_MODE: [&str; 3] = ["Sample", "Peak", "HiRes"]; // fpgamap start::AcqMode
const COUPLING: [&str; 3] = ["Dc", "Ac", "Gnd"]; // fpgamap fe::Coupling
const MISSING: [&str; 10] = [
    "Empty",
    "NoDrive",
    "UsbBusy",
    "ReadError",
    "NoLayer",
    "OtherFormat",
    "Lost",
    "DriveError",
    "DriveFull",
    "BadFile",
]; // ui refs::Missing
const MOD_WORD: [&str; 5] = ["OFF", "SWEEP", "AM", "FM", "BURST"]; // fpgamap gen_settings::ModMode
/// The note and box note text limits (characters) of the text form (ui::note::MAX_CHARS, the box note 32).
const NOTE_MAX: usize = 44;
const BOX_NOTE_MAX: usize = 32;

/// `%SETUP <why> <tb run sweep trig lv> <ch1: on range pos> <ch2> <depth hpos(2 words) slope xy mode tac math> <cpl1 cpl2> <probe1 probe2>
/// <dec show meas msrc cnt> <cur type active a b c d> <trend seg>` (console reply/keys.rs `setup`).
fn setup(r: &mut Rd, o: &mut String) -> R<()> {
    let why = r.word()?;
    let (tb, run, sweep, trig, lv) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.i32()?);
    let ch = [(r.u32()?, r.u32()?, r.i32()?), (r.u32()?, r.u32()?, r.i32()?)];
    let (depth, hpos, slope, xy, mode, tac, math) =
        (r.u32()?, r.u64()? as i64, r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let (cpl, probe) = ([r.u32()?, r.u32()?], [r.u32()?, r.u32()?]);
    let (dec, show, meas, msrc, cnt) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let cur = (r.u32()?, r.u32()?, r.i32()?, r.i32()?, r.i32()?, r.i32()?);
    let (trend, seg) = (r.u32()?, r.u32()?);
    let _ = write!(
        o,
        "SETUP tb {tb} running {} sweep {} trig {} lv {lv}",
        run != 0,
        name(&SWEEP, sweep, "sweep")?,
        u64::from(trig) + 1
    );
    for (c, (on, rng, pos)) in ch.iter().enumerate() {
        let _ = write!(o, " ch{} {} r{rng} p{pos}", c + 1, if *on != 0 { "on" } else { "off" });
    }
    let _ = write!(
        o,
        " depth {} hpos {hpos} slope {} xy {xy} mode {} tac {tac} math {math}",
        name(&DEPTH, depth, "depth")?,
        name(&SLOPE, slope, "slope")?,
        name(&ACQ_MODE, mode, "acquisition mode")?
    );
    let _ = write!(
        o,
        " cpl1 {} cpl2 {} probe1 {} probe2 {}",
        name(&COUPLING, cpl[0], "coupling")?,
        name(&COUPLING, cpl[1], "coupling")?,
        probe[0],
        probe[1]
    );
    let _ = write!(
        o,
        " dec {dec} why {why} show {show} meas {meas} msrc {msrc} cnt {cnt} cur {} {} {} {} {} {} trend {trend} seg {seg}",
        cur.0, cur.1, cur.2, cur.3, cur.4, cur.5
    );
    Ok(())
}

/// `%SETUP2 <has> <fft: 5> <r1..r4: one word each> <miss slot why> <mask inv1 inv2 hold rfr> <ui: 6> <mres: 2> <pk: 3> <ln1: 2> <ln2: 2> <cf ch> <cf hz: 2 words>`
/// (console reply/keys.rs `setup2`; `has` bit 0 fft, 1..4 r1..r4, 5 miss, 6 mres, 7 pk, 8 ln1, 9 ln2, 10 cf value).
fn setup2(r: &mut Rd, o: &mut String) -> R<()> {
    let has = r.u32()?;
    let mut fft = [0; 5];
    let mut refs = [0; 4];
    let mut mid = [0; 11];
    for w in fft.iter_mut() {
        *w = r.u32()?;
    }
    for w in refs.iter_mut() {
        *w = r.u32()?;
    }
    let miss = (r.u32()?, r.u32()?);
    for w in mid.iter_mut() {
        *w = r.u32()?;
    }
    let mres = (r.u32()?, r.u32()?);
    let pk = (r.u32()?, r.i32()?, r.u32()?);
    let lanes = [(r.u32()?, r.i32()?), (r.u32()?, r.i32()?)];
    let (cf_ch, hz) = (r.u32()?, r.u64()?);
    let has_bit = |k: u32| has >> k & 1 != 0;
    let _ = write!(o, "SETUP2 fft");
    if has_bit(0) {
        let _ = write!(o, " on {} {} {} {} {}", fft[0], fft[1], fft[2], fft[3], fft[4]);
    } else {
        o.push_str(" off");
    }
    for (k, w) in refs.iter().enumerate() {
        let _ = write!(o, " r{}", k + 1);
        if has_bit(1 + k as u32) {
            let _ = write!(o, " {} {} {} {}", w & 0xff, w >> 8 & 0xff, w >> 16 & 0xff, w >> 24);
        } else {
            o.push_str(" -");
        }
    }
    o.push_str(" miss");
    if has_bit(5) {
        let _ = write!(o, " {} {}", miss.0, name(&MISSING, miss.1, "miss reason")?);
    } else {
        o.push_str(" -");
    }
    let _ = write!(
        o,
        " mask {} inv {} {} hold {} rfr {} ui {} {} {} {} {} {}",
        mid[0], mid[1], mid[2], mid[3], mid[4], mid[5], mid[6], mid[7], mid[8], mid[9], mid[10]
    );
    o.push_str(" mres");
    if has_bit(6) {
        let _ = write!(o, " {} {}", mres.0, mres.1);
    } else {
        o.push_str(" -");
    }
    o.push_str(" pk");
    if has_bit(7) {
        let _ = write!(o, " {} {} {}", pk.0, pk.1, pk.2);
    } else {
        o.push_str(" -");
    }
    for (k, (bin, code)) in lanes.iter().enumerate() {
        let _ = write!(o, " ln{}", k + 1);
        if has_bit(8 + k as u32) {
            let _ = write!(o, " {bin} {code}");
        } else {
            o.push_str(" -");
        }
    }
    let _ = write!(o, " cf {cf_ch}");
    if has_bit(10) {
        let _ = write!(o, " {hz}");
    } else {
        o.push_str(" -");
    }
    Ok(())
}

/// The quoted note of the text form (`"` .. `"`, `"` and `\` escaped, at most `mx` written
/// characters, a control character as `?`).
fn quoted(o: &mut String, text: &str, mx: usize) {
    o.push('"');
    let mut used = 0;
    for c in text.chars() {
        let esc = c == '"' || c == '\\';
        used += 1 + usize::from(esc);
        if used > mx {
            break;
        }
        if esc {
            o.push('\\');
        }
        o.push(if (c as u32) < 0x20 || (0x7f..=0x9f).contains(&(c as u32)) { '?' } else { c });
    }
    o.push('"');
}

/// `%SETUP3 <serial> <fw> <note> <box note: text fields> <has> <mp: 6> <on: 2 words> <up> <sg: 5 + 2 words> <ab id> <rev> <build> <ab ms: 2 words>
/// <im: 6> <tone slot act> <image kind>` (console reply/keys.rs `setup3`; `has` bit 0 ab, 1 rev/build, 2 im, 3 nt, 4 ar, 5 bx, 6 image kind).
fn setup3(r: &mut Rd, o: &mut String) -> R<()> {
    let (serial, fw, note, boxed) = (r.text()?, r.text()?, r.text()?, r.text()?);
    let has = r.u32()?;
    let mut mp = [0; 6];
    for w in mp.iter_mut() {
        *w = r.u32()?;
    }
    let (on, up) = (r.u64()?, r.u32()?);
    let mut sg = [0; 5];
    for w in sg.iter_mut() {
        *w = r.u32()?;
    }
    let sg6 = r.u64()?;
    let (ab_id, rev, build, ab_ms) = (r.u32()?, r.u32()?, r.u32()?, r.u64()?);
    let mut im = [0; 6];
    for w in im.iter_mut() {
        *w = r.u32()?;
    }
    let (tone, slot, act, kind) = (r.u32()?, r.u32()?, r.u32()?, r.u32()?);
    let has_bit = |k: u32| has >> k & 1 != 0;
    let _ = write!(
        o,
        "SETUP3 mp {} {} {} {} {} {} on {on} up {up} sg {} {} {} {} {} {sg6}",
        mp[0], mp[1], mp[2], mp[3], mp[4], mp[5], sg[0], sg[1], sg[2], sg[3], sg[4]
    );
    o.push_str(" ab");
    if has_bit(0) {
        let _ = write!(o, " {serial} {fw} {ab_id}");
        if has_bit(1) {
            let _ = write!(o, " {rev} {build}");
        } else {
            o.push_str(" -");
        }
        let _ = write!(o, " {ab_ms}");
    } else {
        o.push_str(" -");
    }
    o.push_str(" im");
    if has_bit(2) {
        let _ = write!(o, " {} {} {} {} {} {}", im[0], im[1], im[2], im[3], im[4], im[5]);
        if has_bit(6) {
            let _ = write!(o, " {kind}");
        } else {
            o.push_str(" -");
        }
    } else {
        o.push_str(" -");
    }
    o.push_str(" nt");
    if has_bit(3) {
        let _ = write!(o, " {tone} ");
        quoted(o, note, NOTE_MAX);
    } else {
        o.push_str(" -");
    }
    o.push_str(" ar");
    if has_bit(4) {
        let _ = write!(o, " {slot}");
    } else {
        o.push_str(" -");
    }
    o.push_str(" bx");
    if has_bit(5) {
        let _ = write!(o, " {act} ");
        quoted(o, boxed, BOX_NOTE_MAX);
    } else {
        o.push_str(" -");
    }
    Ok(())
}

/// `%GENMOD <mode> <values>` (console reply/device.rs `gen_mod`: Sweep stop time log; AM depth rate; FM dev rate; Burst cycles period manual)
/// as the `GEN MOD ..` reply text.
fn genmod(r: &mut Rd, o: &mut String) -> R<()> {
    let mode = r.u32()?;
    let _ = write!(o, "GEN MOD {}", name(&MOD_WORD, mode, "modulation mode")?);
    match mode {
        1 => {
            let (stop, time, log) = (r.u32()?, r.u32()?, r.u32()?);
            let _ = write!(o, " stop {stop} time {time} {}", if log != 0 { "LOG" } else { "LIN" });
        }
        2 => {
            let (depth, rate) = (r.u32()?, r.u32()?);
            let _ = write!(o, " depth {depth} rate {rate}");
        }
        3 => {
            let (dev, rate) = (r.u32()?, r.u32()?);
            let _ = write!(o, " dev {dev} rate {rate}");
        }
        4 => {
            let (cycles, period, manual) = (r.u32()?, r.u32()?, r.u32()?);
            if manual != 0 {
                let _ = write!(o, " cycles {cycles} period MANUAL");
            } else {
                let _ = write!(o, " cycles {cycles} period {period}");
            }
        }
        _ => {}
    }
    Ok(())
}

/// An operand of `--scope` / `GENMOD=`: a `%` record becomes its text, anything else is the text itself.
pub fn text_of_operand(op: &str) -> Result<String, String> {
    if op.starts_with('%') { text_of_record(op) } else { Ok(op.to_string()) }
}

#[cfg(test)]
/// The records pinned by the console crate's tests (reply/keys.rs setup_records_and_worst_case, setup2_records_and_worst_case,
/// setup3_records_and_worst_case; reply/device.rs gen_mod_text_and_worst_case) and the text form of
/// the same values (the CASES of the PC decoder `rawrec`).
pub const CASES: &[(&str, &str)] = &[
    (
        "%SETUP peak f 1 0 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3",
        "SETUP tb 15 running true sweep Auto trig 1 lv -33 ch1 on r9 p-12 ch2 off r0 p0 depth K8 hpos -2500000 slope Falling xy 0 mode Peak tac 1 math 2 cpl1 Ac cpl2 Dc probe1 10 probe2 1 dec 291 why peak show 2 meas 2053 msrc 2 cnt 1 cur 3 2 60 150 100 220 trend 1 seg 3",
    ),
    (
        "%SETUP inputoff ff 1 1 fe -80000000 1 ff -80000000 1 ff -80000000 3 0 -80000000 1 1 2 1 ff 2 2 ffff ffff ffff 3 fff 2 1 3 2 -64 ef 13f -64 1 4",
        "SETUP tb 255 running true sweep Normal trig 255 lv -2147483648 ch1 on r255 p-2147483648 ch2 on r255 p-2147483648 depth S16K hpos -9223372036854775808 slope Falling xy 1 mode HiRes tac 1 math 255 cpl1 Gnd cpl2 Gnd probe1 65535 probe2 65535 dec 65535 why inputoff show 3 meas 4095 msrc 2 cnt 1 cur 3 2 -100 239 319 -100 trend 1 seg 4",
    ),
    (
        "%SETUP2 5eb 3 2 3 3 fff 10f0900 0 70301 0 3 0 1 1 0 4 1 1 0 1 2 0 1 3 28 4d2 -39 1 a -3 0 0 1 f4434 0",
        "SETUP2 fft on 3 2 3 3 4095 r1 0 9 15 1 r2 - r3 1 3 7 0 r4 - miss 3 Empty mask 1 inv 1 0 hold 4 rfr 1 ui 1 0 1 2 0 1 mres 3 40 pk 1234 -57 1 ln1 10 -3 ln2 - cf 1 1000500",
    ),
    (
        "%SETUP2 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0",
        "SETUP2 fft off r1 - r2 - r3 - r4 - miss - mask 0 inv 0 0 hold 0 rfr 0 ui 0 0 0 0 0 0 mres - pk - ln1 - ln2 - cf 0 -",
    ),
    (
        "%SETUP2 7ff ffff ffff ffff ffff ffff -1 -1 -1 -1 ff 3 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1",
        "SETUP2 fft on 65535 65535 65535 65535 65535 r1 255 255 255 255 r2 255 255 255 255 r3 255 255 255 255 r4 255 255 255 255 miss 255 ReadError mask 1 inv 255 255 hold 255 rfr 255 ui 1 1 1 255 1 1 mres 4294967295 4294967295 pk 65535 -32768 1 ln1 65535 -32768 ln2 65535 -32768 cf 4294967295 18446744073709551615",
    ),
    (
        "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 0 fde8 0 1 8 10 1 5 2 1e240 0 1234 1 2 fde8 0 0 1 55 3 1234 4 1 2 b 4",
        "SETUP3 mp 4 1 2 0 255 0 on 65000 up 1 sg 8 16 1 5 2 123456 ab 12345 product 4660 1 2 65000 im 0 1 85 3 4660 4 4 nt 1 \"Saved \\\"x\\\"\" ar 2 bx 11 \"Run\\\\ning\"",
    ),
    (
        "%SETUP3 0  0  0  0  0 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
    ),
    (
        "%SETUP3 0  0  8 a  b \\ c 5 ab\"\"c 28 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"a  b \\\\ c\" ar - bx 1 \"ab\\\"\\\"c\"",
    ),
    (
        "%SETUP3 0  0  3 x?y 6 a??b?c 28 0 0 ff 0 ff 0 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 up 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"x?y\" ar - bx 1 \"a??b?c\"",
    ),
    ("%GENMOD 0", "GEN MOD OFF"),
    ("%GENMOD 1 2710 3e8 0", "GEN MOD SWEEP stop 10000 time 1000 LIN"),
    ("%GENMOD 1 2710 3e8 1", "GEN MOD SWEEP stop 10000 time 1000 LOG"),
    ("%GENMOD 2 1f4 a", "GEN MOD AM depth 500 rate 10"),
    ("%GENMOD 3 2710 a", "GEN MOD FM dev 10000 rate 10"),
    ("%GENMOD 4 5 f4240 0", "GEN MOD BURST cycles 5 period 1000000"),
    ("%GENMOD 4 5 f4240 1", "GEN MOD BURST cycles 5 period MANUAL"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_give_the_former_text() {
        for (rec, text) in CASES {
            assert_eq!(text_of_record(rec).as_deref(), Ok(*text), "{rec}");
            assert_eq!(
                text_of_record(&format!("{rec}\r\n")).as_deref(),
                Ok(*text),
                "{rec} with its line end"
            );
            assert_eq!(text_of_operand(text).as_deref(), Ok(*text), "a text operand stays");
        }
    }

    #[test]
    fn cut_short_long_and_out_of_range_records_are_errors() {
        for (rec, _) in CASES {
            // a record cut at the line limit: the `~` mark, with the partial last token or without
            assert!(text_of_record(&format!("{rec}~")).unwrap_err().contains("cut"), "{rec}");
            let words = rec.split(' ').count();
            if words > 1 && !rec.starts_with("%SETUP3") {
                let short = rec.rsplit_once(' ').unwrap().0;
                assert!(text_of_record(short).is_err(), "one word short: {short}");
                assert!(
                    text_of_record(&format!("{rec} 1")).unwrap_err().contains("more words"),
                    "{rec}"
                );
                assert!(text_of_record(&format!("{short} ~")).is_err());
            }
        }
        let e = |rec: &str| text_of_record(rec).unwrap_err();
        // a word out of its enum's range, a token that is no word
        assert!(e("%SETUP peak f 1 3 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3").contains("sweep 3 out of range"));
        assert!(e("%SETUP peak f 1 0 0 -21 1 9 -c 0 0 0 6 -2625a0 -1 1 0 1 1 2 1 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3").contains("depth 6"));
        assert!(e("%SETUP peak f 1 0 0 -21 1 9 -c 0 0 0 1 -2625a0 -1 1 0 1 1 2 3 0 a 1 123 2 805 2 1 3 2 3c 96 64 dc 1 3").contains("coupling 3"));
        assert!(e("%SETUP2 7ff ffff ffff ffff ffff ffff -1 -1 -1 -1 ff a 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1").contains("miss reason 10"));
        assert!(e("%GENMOD 5 1 2").contains("modulation mode 5"));
        assert!(e("%GENMOD 1 zz 3e8 0").contains("is no word"));
        assert!(e("%GENMOD 1 100000000 3e8 0").contains("is no word"));
        assert!(e("%GENMOD 1 -80000001 3e8 0").contains("is no word"));
        assert!(e("%GENMOD  1").contains("empty token"));
        assert!(e("%SETUP3 99 12345 0  0  0 0").contains("longer than the record"));
        assert!(e("%SETUP3 3 12é 7 product").contains("longer than the record"));
        assert!(e("%LOOP 1").contains("unknown tag"));
        assert!(e("SETUP tb 15").contains("no % mark"));
    }
}
