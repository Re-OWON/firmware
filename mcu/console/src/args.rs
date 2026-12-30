//! Argument parsing of the console grammar (an argument word matches in either case, `same`): the
//! one number parser (`dec`, `signed`), name arguments (`channel`, `window`), hex, and the argument
//! parsers of SHADOW FFT, FFT 1 and SCAL SET with their argument types.

use super::*;
#[cfg(feature = "debug-cmds")]
use scope_core::channel::ChannelId;
#[cfg(feature = "debug-cmds")]
use scope_core::fft::{Fft, FftRequest, Mode, Source, Unit, Window};
#[cfg(feature = "debug-cmds")]
use scope_core::take::{FftSize, FftSource, FftTake};

/// The word `w` of an argument is `word`, in either case (the one rule for every argument word).
pub(crate) fn same(w: &[u8], word: &[u8]) -> bool {
    w.eq_ignore_ascii_case(word)
}

/// `line` behind `key`: the command word (up to the first space) as it stands, the words behind it
/// in either case.
pub(crate) fn behind<'a>(line: &'a [u8], key: &[u8]) -> Option<&'a [u8]> {
    let (head, rest) = line.split_at_checked(key.len())?;
    let command = key.iter().position(|&b| b == b' ').unwrap_or(key.len());
    (head[..command] == key[..command] && same(&head[command..], &key[command..])).then_some(rest)
}

/// The value of one hex digit; None for any other byte.
pub(crate) fn nibble(d: u8) -> Option<u8> {
    Some(match d {
        b'0'..=b'9' => d - b'0',
        b'a'..=b'f' => d - b'a' + 10,
        b'A'..=b'F' => d - b'A' + 10,
        _ => return None,
    })
}

/// Unsigned hex of 1..=8 digits (no prefix); anything else = None.
pub(crate) fn hex(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 8 {
        return None;
    }
    s.iter().try_fold(0, |v, &d| Some((v << 4) | u32::from(nibble(d)?)))
}

/// The shared argument reader of the grammar: the words of an argument, split at each space.
/// `strict` keeps empty words (two spaces = an empty word, which no number or name takes:
/// `SHADOWM?`); `loose` skips them. One non-generic reader for every multi-word argument
/// (a `split` closure at every call site would be one more iterator copy in flash).
#[derive(Clone)]
pub(crate) struct Words<'a> {
    rest: Option<&'a [u8]>,
    skip_empty: bool,
}

impl<'a> Words<'a> {
    pub(crate) fn strict(s: &'a [u8]) -> Self {
        Words { rest: Some(s), skip_empty: false }
    }
    #[cfg(feature = "debug-cmds")]
    pub(crate) fn loose(s: &'a [u8]) -> Self {
        Words { rest: Some(s), skip_empty: true }
    }
    /// The next word as a decimal number in `lo..=hi`.
    #[cfg(feature = "debug-cmds")]
    pub(crate) fn num(&mut self, lo: u32, hi: u32) -> Option<u32> {
        dec(self.next()?).filter(|v| (lo..=hi).contains(v))
    }
    /// The rest of the argument unsplit (`splitn(2, ..)`'s second part).
    pub(crate) fn tail(&mut self) -> Option<&'a [u8]> {
        self.rest.take()
    }
    /// True when no word is left (the argument ends); it takes none.
    #[cfg(feature = "debug-cmds")]
    pub(crate) fn end(&self) -> bool {
        self.clone().next().is_none()
    }
}

impl<'a> Iterator for Words<'a> {
    type Item = &'a [u8];
    fn next(&mut self) -> Option<&'a [u8]> {
        loop {
            let s = self.rest?;
            let (word, rest) = match s.iter().position(|&b| b == b' ') {
                Some(i) => (&s[..i], Some(&s[i + 1..])),
                None => (s, None),
            };
            self.rest = rest;
            if !(self.skip_empty && word.is_empty()) {
                return Some(word);
            }
        }
    }
}

/// `<addr> <len>`: hex numbers separated by one space.
pub(crate) fn crc_range(s: &[u8]) -> Option<(u32, u32)> {
    let mut words = Words::strict(s);
    Some((hex(words.next()?)?, hex(words.tail()?)?))
}

/// `<8|16> <1|2> <RECT|HANN|FLAT> [RAW]`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn take_run_fft(s: &[u8]) -> Option<FftRequest> {
    let mut it = Words::loose(s);
    let size = match it.next()? {
        l if same(l, lit!(b"8")) => FftSize::K8,
        l if same(l, lit!(b"16")) => FftSize::K16,
        _ => return None,
    };
    let source = FftSource::channel(channel(it.next()?)? == ChannelId::Ch2);
    let window = window(it.next()?)?;
    let raw = match it.next() {
        None => false,
        Some(l) if same(l, lit!(b"RAW")) => true,
        Some(_) => return None,
    };
    it.end().then_some(FftRequest { take: FftTake { size, source }, window, raw })
}

/// The correction cell names of `selfcal_cell` (a named static: cold rodata, see `lit!`).
#[cfg(feature = "debug-cmds")]
static SELFCAL_CELLS: [[u8; 2]; 5] = [*b"LO", *b"HI", *b"BW", *b"AD", *b"MI"];

/// A correction cell name: LO = 0, HI = 1, BW = 2 (the 20 MHz limit cell), AD = 3 (the match of the
/// ADC halves; query only), MI = 4 (the centre), any case.
#[cfg(feature = "debug-cmds")]
pub(crate) fn selfcal_cell(name: &[u8]) -> Option<scope_core::selfcal::Cell> {
    let i = SELFCAL_CELLS.iter().position(|n| same(name, n))?;
    scope_core::selfcal::Cell::from_number(i as u8)
}

/// `SCAL SET` arguments: `<1|2> <range 0..15> <LO|HI|BW|MI> <code>`, code signed (-4096..4096; the
/// legal limit per cell is the fw's check).
#[cfg(feature = "debug-cmds")]
pub(crate) fn selfcal_set(s: &[u8]) -> Option<SelfcalCmd> {
    let mut it = Words::loose(s);
    let ch = channel(it.next()?)?;
    let range = it.num(0, 15)? as u8;
    // AD is measured only
    let end = selfcal_cell(it.next()?).filter(|&e| e != scope_core::selfcal::Cell::Half)?;
    let code = signed(it.next()?, 4096)? as i16;
    it.end().then_some(SelfcalCmd::Set { ch, range, end, code })
}

/// `FFT 1..` arguments as the view config: window, source 1 CH1 / 2 CH2 / 3 Math / 4 CH1+CH2 (CH1
/// takes the first turn), size code 0..4 (4 = 16K), zoom, start bin 0..8191, mode N / A / M, avg_k,
/// linear, marker, ref_code, gain.
#[cfg(feature = "debug-cmds")]
pub(crate) fn fft_view(s: &[u8]) -> Option<Fft> {
    let mut it = Words::loose(s);
    let window = window(it.next()?)?;
    let src = it.num(1, 4)?;
    let source = match src {
        1 => Source::Ch1,
        2 => Source::Ch2,
        3 => Source::Math,
        _ => Source::Both { next_ch2: false },
    };
    let (size, zoom, start) = (
        scope_core::fft::Size::from_code(it.num(0, 4)? as u8)?,
        it.num(0, 3)? as u8,
        it.num(0, 8191)? as u16,
    );
    let mode = match it.next()? {
        l if same(l, lit!(b"N")) => Mode::Normal,
        l if same(l, lit!(b"A")) => Mode::Average,
        l if same(l, lit!(b"M")) => Mode::MaxHold,
        _ => return None,
    };
    let (avg_k, linear, marker) = (it.num(0, 7)? as u8, it.num(0, 1)? == 1, it.num(0, 1)? == 1);
    let (ref_code, gain) = (it.num(0, 4095)? as u16, it.num(0, 0x1_FFFF)?);
    it.end().then_some(Fft {
        on: true,
        window,
        source,
        size,
        zoom,
        marker,
        mode,
        avg_k,
        unit: if linear { Unit::Linear } else { Unit::Db },
        start_bin: start,
        ref_code,
        gain,
        peaks: false,
    })
}

/// The data of a `RAMLOADW` line: 2..=2 * RAMLOADW_MAX hex digits, an even count (`ram_load_write`
/// makes no other).
#[derive(Clone, Copy)]
pub struct RamLoadData<'a>(&'a [u8]);

impl RamLoadData<'_> {
    /// Decodes the bytes into `out` and returns them.
    pub fn decode<'o>(&self, out: &'o mut [u8; RAMLOADW_MAX]) -> &'o [u8] {
        let mut n = 0;
        for (o, digits) in out.iter_mut().zip(self.0.as_chunks::<2>().0) {
            *o = digits.iter().fold(0, |byte, &d| byte << 4 | nibble(d).unwrap_or(0));
            n += 1;
        }
        &out[..n]
    }
}

/// `RAMLOADW` arguments `<hex offset> <2..256 hex digits>`: the next line of the image, `offset` in
/// bytes. In every build (the RAM loader is the rescue feature).
pub(crate) fn ram_load_write(s: &[u8]) -> Option<RamLoadCmd<'_>> {
    let i = s.iter().position(|&b| b == b' ')?;
    let (off, data) = (hex(&s[..i])?, &s[i + 1..]);
    let whole_bytes = !data.is_empty() && data.len() % 2 == 0 && data.len() <= 2 * RAMLOADW_MAX;
    (whole_bytes && data.iter().all(u8::is_ascii_hexdigit))
        .then_some(RamLoadCmd::Write { off, data: RamLoadData(data) })
}

/// `REG` arguments `<register 0..255> <value 0..65535>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn reg_write(s: &[u8]) -> Option<ProbeCmd> {
    let mut w = Words::strict(s);
    let register = w.num(0, 255)? as u8;
    let value = w.num(0, 65535)? as u16;
    w.end().then_some(ProbeCmd::RegWrite { register, value })
}

/// `KEY` arguments `<name>` or `<name> HOLD <1..10000 ms>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn key_press(s: &[u8]) -> Option<KeyCmd> {
    let mut w = Words::strict(s);
    let key = scope_core::key::Key::from_name(w.next()?)?;
    let Some(hold) = w.tail() else { return Some(KeyCmd::Press(key)) };
    let (word, ms) = hold.split_at_checked(5)?;
    let ms = dec(ms).filter(|ms| same(word, lit!(b"HOLD ")) && (1..=10000).contains(ms))?;
    Some(KeyCmd::Hold(key, ms))
}

/// `SCAL?` arguments `<1|2> <cell>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn selfcal_query(s: &[u8]) -> Option<CellQuery> {
    let mut w = Words::strict(s);
    Some(CellQuery { ch: channel(w.next()?)?, cell: selfcal_cell(w.tail()?)? })
}

/// `SHADOWM?` arguments `<1|2>` or `<1|2> stats <0|1>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn take_run_meas(s: &[u8]) -> Option<TakeRunCmd> {
    let mut w = Words::strict(s);
    let ch = channel(w.next()?)?;
    match w.tail() {
        None => Some(TakeRunCmd::Meas(ch)),
        Some(t) if same(t, lit!(b"stats 0")) => Some(TakeRunCmd::MeasStats { ch, page: 0 }),
        Some(t) if same(t, lit!(b"stats 1")) => Some(TakeRunCmd::MeasStats { ch, page: 1 }),
        Some(_) => None,
    }
}

/// `RDUMP?` arguments `<1|2> H|W|R <page>|D <page>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn record_dump(s: &[u8]) -> Option<RecordCmd> {
    let mut it = Words::loose(s);
    let lane = channel(it.next()?)?;
    let what = match it.next()? {
        l if same(l, lit!(b"H")) => Dump::Header,
        l if same(l, lit!(b"W")) => Dump::Written,
        l if same(l, lit!(b"R")) => Dump::Record(it.num(0, DUMP_PAGES_MAX)? as u16),
        l if same(l, lit!(b"D")) => Dump::Display(it.num(0, DUMP_PAGES_MAX)? as u16),
        _ => return None,
    };
    it.end().then_some(RecordCmd::Dump { lane, what })
}

/// `RTAKE?` arguments `<1|2|12> <1..4>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn record_takes(s: &[u8]) -> Option<RecordCmd> {
    let mut it = Words::loose(s);
    let lanes = match it.next()? {
        l if same(l, lit!(b"1")) => [true, false],
        l if same(l, lit!(b"2")) => [false, true],
        l if same(l, lit!(b"12")) => [true, true],
        _ => return None,
    };
    let reps = it.num(1, 4)? as u8;
    it.end().then_some(RecordCmd::Takes { lanes, reps })
}

/// `SREAD?` arguments `<sector> <page>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn sector_read(s: &[u8]) -> Option<FlashCmd> {
    let mut it = Words::loose(s);
    let sector = it.num(0, SREAD_SECTORS - 1)? as u16;
    let page = it.num(0, SREAD_PAGES - 1)? as u8;
    it.end().then_some(FlashCmd::SectorRead { sector, page })
}

/// The one number parser of the grammar: unsigned decimal of 1..=10 digits that fits a u32, else
/// None (checked, no wrap). Every caller bounds the value itself.
pub(crate) fn dec(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 10 || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    s.iter().try_fold(0u32, |v, &d| v.checked_mul(10)?.checked_add(u32::from(d - b'0')))
}

/// Signed argument: `[-|+]<digits>` with |value| <= `max`.
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
#[cfg(feature = "debug-cmds")]
pub(crate) fn signed(s: &[u8], max: u32) -> Option<i32> {
    let (neg, digits) = match s {
        [b'-', d @ ..] => (true, d),
        [b'+', d @ ..] => (false, d),
        d => (false, d),
    };
    let v = i32::try_from(dec(digits).filter(|&v| v <= max)?).ok()?;
    Some(if neg { -v } else { v })
}

/// Channel argument `1` | `2`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn channel(w: &[u8]) -> Option<ChannelId> {
    match w {
        l if same(l, lit!(b"1")) => Some(ChannelId::Ch1),
        l if same(l, lit!(b"2")) => Some(ChannelId::Ch2),
        _ => None,
    }
}

/// Window argument `RECT` | `HANN` | `FLAT`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn window(w: &[u8]) -> Option<Window> {
    match w {
        l if same(l, lit!(b"RECT")) => Some(Window::Rect),
        l if same(l, lit!(b"HANN")) => Some(Window::Hann),
        l if same(l, lit!(b"FLAT")) => Some(Window::FlatTop),
        _ => None,
    }
}

#[cfg(test)]
#[cfg(feature = "debug-cmds")]
mod word_tests {
    use super::{Words, hex, nibble, signed};

    #[test]
    fn a_byte_that_is_no_hex_digit_has_no_value() {
        assert_eq!((nibble(b'7'), nibble(b'b'), nibble(b'F')), (Some(7), Some(11), Some(15)));
        for d in [b'g', b'G', b'/', b':', b'@', b'`', b' ', 0, 0xFF] {
            assert_eq!((d, nibble(d)), (d, None));
        }
        assert_eq!((hex(lit!(b"1F0")), hex(lit!(b"1G0")), hex(&[])), (Some(0x1F0), None, None));
    }

    /// Every argument word matches in either case, a command word only as it stands.
    #[test]
    fn an_argument_word_matches_in_either_case() {
        use crate::{Action, Reply, parse::parse_line};
        let taken = |l: &[u8]| !matches!(parse_line(l), Action::Reply(Reply::Text(_)));
        let lines = [
            lit!(b"SHADOWM? 1 STATS 0"),
            lit!(b"SHADOW FFT 8 1 HANN RAW"),
            lit!(b"SHADOW LOOP FFT 16 2 RECT"),
            lit!(b"SHADOW LOOP END"),
            lit!(b"FFT 1 FLAT 1 0 0 0 M 0 0 0 0 0"),
            lit!(b"BAT FORCE OFF"),
            lit!(b"PIX? 12"),
            lit!(b"RDUMP? 1 H"),
            lit!(b"SCAL SET 1 9 MI 5"),
            lit!(b"SCREENSHOT FLASH"),
            lit!(b"RELOAD B"),
            lit!(b"KEY F1 HOLD 100"),
        ];
        for upper in lines {
            assert!(taken(upper));
            let mut l = upper.to_vec();
            let command = l.iter().position(|&b| b == b' ').unwrap();
            l[command..].make_ascii_lowercase();
            assert_eq!((&l, taken(&l)), (&l, true));
            l.make_ascii_lowercase();
            assert_eq!((&l, taken(&l)), (&l, false));
        }
    }

    #[test]
    fn asking_for_the_end_takes_no_word() {
        let mut w = Words::strict(lit!(b"A B"));
        assert!(!w.end() && !w.end());
        assert_eq!((w.next(), w.next()), (Some(lit!(b"A")), Some(lit!(b"B"))));
        assert!(w.end());
    }

    #[test]
    fn a_signed_number_beyond_i32_is_refused() {
        assert_eq!(signed(lit!(b"-5"), 5), Some(-5));
        assert_eq!(signed(lit!(b"4294967295"), u32::MAX), None);
    }
}
