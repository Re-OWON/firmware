//! Raw console records (`%SETUP ..`, `%SETUP2 ..`, `%SETUP3 ..`, `%GENMOD ..`, console
//! reply/raw.rs) as the text the `--scope` / `GENMOD=` parsers read. `SETUP2` / `SETUP3` are read
//! by the field tables that write them (`table_of_record`); the other word layouts are those of
//! reply/keys.rs `setup` and reply/device.rs `gen_mod`, and become text. Every malformed record
//! (cut with `~`, too few or too many words, a word that is no hex number or out of its enum's
//! range) is an `Err` with a message.
use console::reply::fields::{Fields, of_record};
use std::fmt::Write;

/// `read` of the words of the record `line` (`%<TAG> <words>`, a line end allowed) and its tag;
/// `Err` = the message why it is no record of the unit.
fn read_record<'a, T>(line: &'a str, read: impl FnOnce(&str, &mut Rd<'a>) -> R<T>) -> R<T> {
    let line = line.trim_end_matches(['\r', '\n']);
    let bad = |what: &str| format!("record {line:?}: {what}");
    if line.ends_with('~') {
        return Err(bad("cut at the line limit (ends with the ~ mark)"));
    }
    let body = line.strip_prefix('%').ok_or_else(|| bad("no % mark"))?;
    let (tag, rest) = body.find(' ').map_or((body, ""), |p| body.split_at(p));
    let mut r = Rd { s: rest, i: 0 };
    let value = read(tag, &mut r).map_err(|e| bad(&e))?;
    if r.i == r.s.len() { Ok(value) } else { Err(bad("more words than the record has")) }
}

/// The value of a record of a field table; the caller knows its tag.
pub fn table_of_record<'a, F: Fields<'a>>(line: &'a str) -> R<F> {
    read_record(line, Rd::table)
}

/// The record `line` as its text.
pub fn text_of_record(line: &str) -> R<String> {
    read_record(line, |tag, r| {
        let mut out = String::new();
        match tag {
            "SETUP" => setup(r, &mut out),
            #[cfg(test)]
            "SETUP2" => table_text::setup2(tag, r, &mut out),
            #[cfg(test)]
            "SETUP3" => table_text::setup3(tag, r, &mut out),
            "GENMOD" => genmod(r, &mut out),
            _ => Err("unknown tag (SETUP SETUP2 SETUP3 GENMOD)".into()),
        }?;
        Ok(out)
    })
}

/// The tokens after `%<TAG>`: a token is ` ` + its bytes.
struct Rd<'a> {
    s: &'a str,
    i: usize,
}

type R<T> = Result<T, String>;

/// A `SETUP3` record of 31 words, as saved logs hold them, has the state of an Upgrade menu item
/// at this place, after the six `path` words and the two of `on_ms`; it is not read.
const OLD_SETUP3_UPGRADE_WORD: usize = 8;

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
    /// A word token: signed hex, `-` + magnitude when bit 31 is set (raw.rs `put_word`); the 32
    /// bits.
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
    /// The text fields, `has` and the words of the field table of `tag`.
    fn table<F: Fields<'a>>(tag: &str, r: &mut Rd<'a>) -> R<F> {
        let texts: Vec<&str> = (0..F::TEXTS).map(|_| r.text()).collect::<R<_>>()?;
        let has = r.u32()?;
        let old = tag == "SETUP3" && r.s[r.i..].matches(' ').count() == F::WORDS + 1;
        let mut words: Vec<u32> =
            (0..F::WORDS + usize::from(old)).map(|_| r.u32()).collect::<R<_>>()?;
        if old {
            words.remove(OLD_SETUP3_UPGRADE_WORD);
        }
        of_record(&texts, has, &words)
            .ok_or("not the word count of the table")?
            .map_err(|e| format!("{} {} out of range", e.field, e.value))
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
const MOD_WORD: [&str; 5] = ["OFF", "SWEEP", "AM", "FM", "BURST"]; // fpgamap gen_settings::ModMode

/// `%SETUP <why> <tb run sweep trig lv> <ch1: on range pos> <ch2> <depth hpos(2 words) slope xy
/// mode tac math> <cpl1 cpl2> <probe1 probe2> <dec show meas msrc cnt> <cur type active a b c d>
/// <trend seg>` (console reply/keys.rs `setup`).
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

/// `%GENMOD <mode> <values>` (console reply/device.rs `gen_mod`: Sweep stop time log; AM depth
/// rate; FM dev rate; Burst cycles period manual) as the `GEN MOD ..` reply text.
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

/// An operand of `--scope` / `GENMOD=`: a `%` record becomes its text, anything else is the text
/// itself.
pub fn text_of_operand(op: &str) -> Result<String, String> {
    if op.starts_with('%') { text_of_record(op) } else { Ok(op.to_string()) }
}

/// The text form of the `SETUP2` / `SETUP3` records as the PC decoder `rawrec` writes it into logs.
#[cfg(test)]
mod table_text {
    use super::{R, Rd};
    use console::reply::keys::{Setup2, Setup3};
    use std::fmt::{Display, Write};

    /// The note and box note text limits (characters) of the text form (ui::note::MAX_CHARS, the
    /// box note 32).
    const NOTE_MAX: usize = 44;
    const BOX_NOTE_MAX: usize = 32;

    /// ` <key> <value>`, ` <key> -` for an absent value.
    fn opt(o: &mut String, key: &str, v: Option<impl Display>) {
        let _ = match v {
            Some(v) => write!(o, " {key} {v}"),
            None => write!(o, " {key} -"),
        };
    }

    /// The `%SETUP2` record (console reply/keys.rs `Setup2`) as its text.
    pub fn setup2(tag: &str, r: &mut Rd, o: &mut String) -> R<()> {
        let s: Setup2 = Rd::table(tag, r)?;
        let _ = match s.fft {
            Some(f) => write!(
                o,
                "SETUP2 fft on {} {} {} {} {}",
                f.source, f.window, f.size, f.zoom, f.start_bin
            ),
            None => write!(o, "SETUP2 fft off"),
        };
        for (key, slot) in ["r1", "r2", "r3", "r4"].iter().zip(s.refs) {
            opt(
                o,
                key,
                slot.map(|i| format!("{} {} {} {}", i.source, i.range, i.tb.index(), i.probe)),
            );
        }
        opt(o, "miss", s.missing.map(|(slot, why)| format!("{slot} {}", why.name())));
        let _ = write!(
            o,
            " mask {} inv {} {} hold {} rfr {}",
            u8::from(s.mask),
            s.invert[0],
            s.invert[1],
            s.hold,
            s.refresh
        );
        let h = s.held;
        let [menu, list, seg, selfcal, note] =
            [h.menu, h.list, h.seg, h.selfcal, h.note].map(u8::from);
        let _ = write!(o, " ui {menu} {list} {seg} {} {selfcal} {note}", h.overlay);
        opt(o, "mres", s.mask_counts.map(|m| format!("{} {}", m.failed, m.tested)));
        let peak =
            s.fft_peak.map(|r| format!("{} {} {}", r.peak.bin, r.peak.code, u8::from(r.of_view)));
        opt(o, "pk", peak);
        for (key, lane) in ["ln1", "ln2"].iter().zip(s.fft_lanes) {
            opt(o, key, lane.map(|p| format!("{} {}", p.bin, p.code)));
        }
        let (channel, millihz) = s.counter;
        opt(o, &format!("cf {channel}"), millihz);
        Ok(())
    }

    /// The quoted note of the text form (`"` .. `"`, `"` and `\` escaped, at most `mx` written
    /// characters, a control character as `?`).
    fn quoted(text: &str, mx: usize) -> String {
        let mut o = String::from('"');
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
        o
    }

    /// The `%SETUP3` record (console reply/keys.rs `Setup3`) as its text.
    pub fn setup3(tag: &str, r: &mut Rd, o: &mut String) -> R<()> {
        let s: Setup3 = Rd::table(tag, r)?;
        let mp = s.path.map(|p| p.to_string()).join(" ");
        let g = s.seg;
        let _ = write!(
            o,
            "SETUP3 mp {mp} on {} sg {} {} {} {} {} {}",
            s.on_ms,
            g.count,
            g.max,
            u8::from(g.held),
            g.finished,
            g.k,
            g.ts_clocks
        );
        let about = s.about.map(|a| {
            let v3 = a.v3.map_or("-".into(), |(map_rev, build)| format!("{map_rev} {build}"));
            format!("{} {} {} {v3} {}", a.serial, a.firmware, a.image_id, a.on_ms)
        });
        opt(o, "ab", about);
        let kind = s.image_kind.map_or("-".into(), |k| k.to_string());
        let image = s.image.map(|n| {
            let (missing, expect) = (u8::from(n.missing), n.expect);
            format!(
                "{missing} {} {} {} {} {} {kind}",
                n.ready, n.id, n.map_rev, expect.id, expect.map_rev
            )
        });
        opt(o, "im", image);
        let note = s.note.map(|(error, t)| format!("{} {}", u8::from(error), quoted(t, NOTE_MAX)));
        opt(o, "nt", note);
        opt(o, "ar", s.armed);
        opt(o, "bx", s.item_note.map(|(act, t)| format!("{act} {}", quoted(t, BOX_NOTE_MAX))));
        Ok(())
    }
}

#[cfg(test)]
/// The records pinned by the console crate's tests (reply/keys.rs setup_records_and_worst_case,
/// setup2_records_and_worst_case, setup3_records_and_worst_case; reply/device.rs
/// gen_mod_text_and_worst_case) and the text form of the same values (the CASES of the PC decoder
/// `rawrec`).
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
        "%SETUP2 7ff ffff ffff ffff ffff ffff -dd0001 -dd0001 -dd0001 -dd0001 ff 3 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1",
        "SETUP2 fft on 65535 65535 65535 65535 65535 r1 255 255 34 255 r2 255 255 34 255 r3 255 255 34 255 r4 255 255 34 255 miss 255 ReadError mask 1 inv 255 255 hold 255 rfr 255 ui 1 1 1 255 1 1 mres 4294967295 4294967295 pk 65535 -32768 1 ln1 65535 -32768 ln2 65535 -32768 cf 4294967295 18446744073709551615",
    ),
    (
        "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 0 fde8 0 8 10 1 5 2 1e240 0 1234 1 2 fde8 0 0 1 55 3 1234 4 1 2 b 4",
        "SETUP3 mp 4 1 2 0 255 0 on 65000 sg 8 16 1 5 2 123456 ab 12345 product 4660 1 2 65000 im 0 1 85 3 4660 4 4 nt 1 \"Saved \\\"x\\\"\" ar 2 bx 11 \"Run\\\\ning\"",
    ),
    (
        "%SETUP3 0  0  0  0  0 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 sg 1 1 0 0 0 0 ab - im - nt - ar - bx -",
    ),
    (
        "%SETUP3 0  0  8 a  b \\ c 5 ab\"\"c 28 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"a  b \\\\ c\" ar - bx 1 \"ab\\\"\\\"c\"",
    ),
    (
        "%SETUP3 0  0  3 x?y 6 a??b?c 28 0 0 ff 0 ff 0 0 0 1 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1 0",
        "SETUP3 mp 0 0 255 0 255 0 on 0 sg 1 1 0 0 0 0 ab - im - nt 0 \"x?y\" ar - bx 1 \"a??b?c\"",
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
    fn a_setup3_record_of_31_words_gives_the_text_of_its_30() {
        let mut seen = 0;
        for (rec, text) in CASES.iter().filter(|(rec, _)| rec.starts_with("%SETUP3")) {
            // 22 words follow the place of the old one
            let at = rec.rmatch_indices(' ').nth(21).unwrap().0;
            for state in 0..3 {
                let old = format!("{} {state}{}", &rec[..at], &rec[at..]);
                assert_eq!(text_of_record(&old).as_deref(), Ok(*text), "{old}");
            }
            seen += 1;
        }
        assert_eq!(seen, 4);
    }

    #[test]
    fn cut_short_long_and_out_of_range_records_are_errors() {
        for (rec, _) in CASES {
            // a record cut at the line limit: the `~` mark, with the partial last token or without
            assert!(text_of_record(&format!("{rec}~")).unwrap_err().contains("cut"), "{rec}");
            let words = rec.split(' ').count();
            if words > 1 {
                let short = rec.rsplit_once(' ').unwrap().0;
                assert!(text_of_record(short).is_err(), "one word short: {short}");
                // one more word than a SETUP3 record is the old layout
                let more = if rec.starts_with("%SETUP3") { "1 1" } else { "1" };
                assert!(
                    text_of_record(&format!("{rec} {more}")).unwrap_err().contains("more words"),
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
        assert!(e("%SETUP2 7ff ffff ffff ffff ffff ffff -dd0001 -dd0001 -dd0001 -dd0001 ff a 1 ff ff ff ff 1 1 1 ff 1 1 -1 -1 ffff -8000 1 ffff -8000 ffff -8000 -1 -1 -1").contains("miss reason 10"));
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
