//! Argument parsing of the console grammar (an argument word matches in either case, `same`): the one number parser (`dec`, `signed`), name arguments (`channel`, `window`), hex, and the
//! argument parsers of GEN / GEN MOD, SHADOW FFT, XW, FFT 1 and SCAL SET with their argument types.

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

/// The shared argument reader of the grammar: the words of an argument, split at each space. `strict` keeps empty
/// words (two spaces = an empty word, which no number or name takes: `GEN`, `GEN MOD`, `SHADOWM?`); `loose` skips
/// them. One non-generic reader for every multi-word argument (each `split` closure was its own iterator copy).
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

/// `<addr> <len> [<expected CRC>]`: hex numbers separated by one space.
pub(crate) fn crc_range(s: &[u8]) -> Option<(u32, u32, Option<u32>)> {
    let mut words = Words::strict(s);
    let (addr, len) = (hex(words.next()?)?, hex(words.next()?)?);
    let expected = match words.tail() {
        Some(crc) => Some(hex(crc)?),
        None => None,
    };
    Some((addr, len, expected))
}

/// Largest `RISE` / `FALL` the console takes (ns); the screen clamps it to its own limit for the period.
#[cfg(feature = "debug-cmds")]
pub const GEN_EDGE_NS_MAX: u32 = 1_000_000_000;

/// `<Hz>`: whole Hz with an optional fraction of 1..=6 digits (`1`, `1.5`, `0.000001`) in micro-Hz.
#[cfg(feature = "debug-cmds")]
pub(crate) fn dec_uhz(s: &[u8]) -> Option<u64> {
    let (int, frac) = match s.iter().position(|&b| b == b'.') {
        Some(i) => (&s[..i], &s[i + 1..]),
        None => (s, &[][..]),
    };
    if frac.len() > 6 || (s.len() != int.len() && frac.is_empty()) {
        return None;
    }
    let f = frac
        .iter()
        .try_fold(0u64, |v, &d| d.is_ascii_digit().then(|| v * 10 + u64::from(d - b'0')))?;
    Some(u64::from(dec(int)?) * 1_000_000 + f * 10u64.pow(6 - frac.len() as u32))
}

/// `GEN MOD <mode>` arguments. Integers only like `GEN`: AM depth in 0.1 %, modulating rates in 0.1 Hz.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenModCmd {
    Off,
    /// `SWEEP <stop Hz 1..30000000> <time ms 1..100000> [LIN|LOG]`.
    Sweep {
        stop_hz: u32,
        time_ms: u32,
        log: bool,
    },
    /// `AM <depth 0..1000 (0.1 %)> <rate 1..200000 (0.1 Hz)>`.
    Am {
        depth_pm: u16,
        rate_dhz: u32,
    },
    /// `FM <deviation Hz 1..30000000> <rate 1..200000 (0.1 Hz)>`.
    Fm {
        dev_hz: u32,
        rate_dhz: u32,
    },
    /// `BURST <cycles 1..65535> <period us | MANUAL>`: `period_us` None = manual start (`GEN TRIG` / `*TRG`).
    Burst {
        cycles: u16,
        period_us: Option<u32>,
    },
}

impl GenModCmd {
    /// The settings change a `GEN MOD <mode> ..` makes (the GenMod setters' clamps, as an SCPI set does): the one mapping of the fw
    /// `console_gen_mod` and the uirender `GENMOD=` read-back. `f_uhz` = the carrier (the burst period's lower limit).
    pub fn apply(self, m: &mut scope_core::gen_settings::GenMod, f_uhz: u64) {
        use scope_core::gen_settings::ModMode;
        match self {
            GenModCmd::Off => m.set_mode(ModMode::Off),
            GenModCmd::Sweep { stop_hz, time_ms, log } => {
                m.set_mode(ModMode::Sweep);
                m.set_stop_hz(stop_hz);
                m.set_sweep_time_ms(time_ms);
                m.set_log(log);
            }
            GenModCmd::Am { depth_pm, rate_dhz } => {
                m.set_mode(ModMode::Am);
                m.set_depth(u32::from(depth_pm));
                m.set_rate_dhz(rate_dhz);
            }
            GenModCmd::Fm { dev_hz, rate_dhz } => {
                m.set_mode(ModMode::Fm);
                m.set_dev_hz(dev_hz);
                m.set_rate_dhz(rate_dhz);
            }
            GenModCmd::Burst { cycles, period_us } => {
                m.set_count(u32::from(cycles), f_uhz);
                m.set_mode(ModMode::Burst);
                m.set_manual(period_us.is_none());
                if let Some(us) = period_us {
                    m.set_burst_period_us(us, f_uhz);
                }
            }
        }
    }
}

#[cfg(feature = "debug-cmds")]
pub(crate) fn gen_mod_cmd(s: &[u8]) -> Option<GenModCmd> {
    use scope_core::gen_settings as gs;
    let mut a = Words::strict(s);
    let rate = |a: &mut Words| a.num(gs::RATE_DHZ_MIN, gs::RATE_DHZ_MAX);
    let cmd = match a.next()? {
        l if same(l, lit!(b"OFF")) => GenModCmd::Off,
        l if same(l, lit!(b"SWEEP")) => {
            let stop_hz = a.num(1, gs::F2_HZ_MAX)?;
            let time_ms = a.num(gs::SWEEP_MS_MIN, gs::SWEEP_MS_MAX)?;
            let log = match a.next() {
                None => false,
                Some(l) if same(l, lit!(b"LIN")) => false,
                Some(l) if same(l, lit!(b"LOG")) => true,
                Some(_) => return None,
            };
            GenModCmd::Sweep { stop_hz, time_ms, log }
        }
        l if same(l, lit!(b"AM")) => {
            let depth_pm = a.num(0, u32::from(gs::DEPTH_MAX))? as u16;
            GenModCmd::Am { depth_pm, rate_dhz: rate(&mut a)? }
        }
        l if same(l, lit!(b"FM")) => {
            let dev_hz = a.num(1, gs::F2_HZ_MAX)?;
            GenModCmd::Fm { dev_hz, rate_dhz: rate(&mut a)? }
        }
        l if same(l, lit!(b"BURST")) => {
            let cycles = a.num(1, u32::from(u16::MAX))? as u16;
            let period_us = match a.next()? {
                l if same(l, lit!(b"MANUAL")) => None,
                w => Some(dec(w).filter(|p| (1..=gs::BURST_US_MAX).contains(p))?),
            };
            GenModCmd::Burst { cycles, period_us }
        }
        _ => return None,
    };
    a.end().then_some(cmd)
}

/// `GEN`: `SIN`, `SQU` (no duty argument: 50 %), `RAMP` (`SYM`), `PULS` (`DUTY` / `RISE` / `FALL`),
/// `ARB0..ARB15` built-in arbs, `FILE1..FILE8` the file ARB<n>.CSV, `BITS<p>` decode test pattern p
/// (`scope_core::decode::patterns::PATTERNS`; not in the usage text); frequency in micro-Hz
/// (`<Hz>` takes up to 6 decimals, 1 Hz..30 MHz); amplitude / offset at the load, `HZ` = High Z.
#[cfg(feature = "debug-cmds")]
pub(crate) fn gen_args(s: &[u8]) -> Option<scope_core::gen::Gen> {
    use scope_core::gen::{Gen, Load, Shape};
    let mut a = Words::strict(s);
    let mut shape = match a.next()? {
        l if same(l, lit!(b"SIN")) => Shape::Sine,
        l if same(l, lit!(b"SQU")) => Shape::Square { duty: 500 },
        l if same(l, lit!(b"RAMP")) => Shape::Ramp { symmetry: 500 },
        l if same(l, lit!(b"PULS")) => Shape::Pulse { duty: 500, rise_ns: 0, fall_ns: 0 },
        l => numbered_shape(l)?,
    };
    let f_uhz = dec_uhz(a.next()?).filter(|f| (1_000_000..=30_000_000_000_000).contains(f))?;
    let mvpp = a.num(0, 20_000)?;
    let (mut offset_mv, mut load_ohm) = (None, None);
    let keywords = [lit!(b"SYM"), lit!(b"DUTY"), lit!(b"RISE"), lit!(b"FALL")];
    let mut taken = [false; 4];
    for w in a {
        // positional offset, load; after the first keyword only keywords, each once and only with the shape that has it
        let permille = |v: &[u8]| dec(v).filter(|&p| p <= 1000).map(|p| p as u16);
        let edge_ns = |v: &[u8]| dec(v).filter(|&n| n <= GEN_EDGE_NS_MAX);
        let (name, val) = match w.iter().position(|&b| b == b'=') {
            Some(i) => (&w[..i], &w[i + 1..]),
            None => (w, &[][..]),
        };
        if let Some(k) = keywords.iter().position(|&n| same(name, n)) {
            if core::mem::replace(&mut taken[k], true) {
                return None;
            }
            match &mut shape {
                Shape::Ramp { symmetry } if k == 0 => *symmetry = permille(val)?,
                Shape::Pulse { duty, .. } if k == 1 => *duty = permille(val)?,
                Shape::Pulse { rise_ns, .. } if k == 2 => *rise_ns = edge_ns(val)?,
                Shape::Pulse { fall_ns, .. } if k == 3 => *fall_ns = edge_ns(val)?,
                _ => return None,
            }
        } else if taken.contains(&true) {
            return None;
        } else if offset_mv.is_none() {
            offset_mv = Some(signed(w, 20_000)?);
        } else if load_ohm.is_none() {
            load_ohm = Some(if same(w, lit!(b"HZ")) {
                0
            } else {
                dec(w).filter(|&r| (1..=10_000).contains(&r))? as u16
            });
        } else {
            return None;
        }
    }
    Some(Gen {
        shape,
        f_uhz,
        ampl_mv: mvpp,
        offset_mv: offset_mv.unwrap_or(0),
        load: match load_ohm.unwrap_or(50) {
            0 => Load::HighZ,
            r => Load::Ohm(r),
        },
    })
}

/// `ARB<0..15>`, `FILE<1..8>` or `BITS<p>`.
#[cfg(feature = "debug-cmds")]
fn numbered_shape(w: &[u8]) -> Option<scope_core::gen::Shape> {
    use scope_core::gen::{Arb, Shape};
    let (name, n) = w.split_at(w.iter().position(u8::is_ascii_digit)?);
    let n = dec(n)?;
    if same(name, lit!(b"ARB")) {
        Some(Shape::Arb(*Arb::ALL.get(n as usize)?))
    } else if same(name, lit!(b"FILE")) {
        (1..=8).contains(&n).then_some(Shape::File(n as u8))
    } else if same(name, lit!(b"BITS")) {
        ((n as usize) < scope_core::decode::patterns::PATTERNS.len())
            .then_some(Shape::Bits(n as u8))
    } else {
        None
    }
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

/// Arguments of `XW` (bus write timing test).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BusWriteTest {
    pub dset: u8,
    pub frames: u8,
    pub seed: u32,
    pub mode: XwMode,
}

/// How `XW` uploads the overlay words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XwMode {
    /// CPU writes, one per word (software-spaced).
    Plain,
    /// `N`: every overlay word followed by a write to an unmapped single-bit neighbour of 0x01.
    Neighbours,
    /// `D`: each band pushed by DMA (bus-adjacent writes) while the CPU reads 32-bit snapshot pairs.
    Dma,
}

/// Longest `XW` frame count per command: 0.78 s per frame (capture-bound, measured on the device), 2 frames = 1.6 s inside the
/// 2 s HEARTBEAT stall limit.
pub const XW_MAX_FRAMES: u32 = 2;

/// Lowest EXMC write data setup in HCLK that `DSET` and `XW` take: the bus write test runs the
/// setting it names.
pub const WRITE_DSET_MIN: u8 = 6;
/// Highest write data setup in HCLK that `DSET` and `XW` take (the write timing of the boot init).
pub const WRITE_DSET_MAX: u8 = 10;

#[cfg(feature = "debug-cmds")]
pub(crate) fn bus_write_test(s: &[u8]) -> Option<BusWriteTest> {
    let mut it = Words::loose(s);
    let dset = dec(it.next()?)?;
    let frames = dec(it.next()?)?;
    let mut seed = None;
    let mut mode = XwMode::Plain;
    for w in it.by_ref().take(2) {
        match w {
            l if same(l, lit!(b"N")) && mode == XwMode::Plain => mode = XwMode::Neighbours,
            l if same(l, lit!(b"D")) && mode == XwMode::Plain => mode = XwMode::Dma,
            w if mode == XwMode::Plain && seed.is_none() => {
                seed = Some(dec(w).filter(|&s| s <= 99_999)?);
            }
            _ => return None,
        }
    }
    let seed = seed.unwrap_or(1);
    if !it.end()
        || !(u32::from(WRITE_DSET_MIN)..=u32::from(WRITE_DSET_MAX)).contains(&dset)
        || !(1..=XW_MAX_FRAMES).contains(&frames)
    {
        return None;
    }
    Some(BusWriteTest { dset: dset as u8, frames: frames as u8, seed, mode })
}

/// The correction cell names of `selfcal_cell` (a named static: cold rodata, see `lit!`).
#[cfg(feature = "debug-cmds")]
static SELFCAL_CELLS: [[u8; 2]; 5] = [*b"LO", *b"HI", *b"BW", *b"AD", *b"MI"];

/// A correction cell name: LO = 0, HI = 1, BW = 2 (the 20 MHz limit cell), AD = 3 (the match of the
/// ADC halves; query
/// only), MI = 4 (the centre), any case.
#[cfg(feature = "debug-cmds")]
pub(crate) fn selfcal_cell(name: &[u8]) -> Option<scope_core::selfcal::Cell> {
    let i = SELFCAL_CELLS.iter().position(|n| same(name, n))?;
    scope_core::selfcal::Cell::from_number(i as u8)
}

/// `SCAL SET` arguments: `<1|2> <range 0..15> <LO|HI|BW|MI> <code>`, code signed (-4096..4096; the legal limit per cell is
/// the fw's check).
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

/// `FFT 1..` arguments as the view config: window, source 1 CH1 / 2 CH2 / 3 Math / 4 CH1+CH2
/// (CH1 takes the first turn), size code 0..4 (4 = 16K), zoom, start bin 0..8191, mode N / A / M, avg_k, linear, marker, ref_code, gain.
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

/// The data of an `S1W` line: 2..=2 * S1W_MAX hex digits, an even count (`s1w` makes no other).
#[derive(Clone, Copy)]
pub struct S1wData<'a>(&'a [u8]);

impl S1wData<'_> {
    /// Decodes the bytes into `out` and returns them.
    pub fn decode<'o>(&self, out: &'o mut [u8; S1W_MAX]) -> &'o [u8] {
        let mut n = 0;
        for (o, digits) in out.iter_mut().zip(self.0.as_chunks::<2>().0) {
            *o = digits.iter().fold(0, |byte, &d| byte << 4 | nibble(d).unwrap_or(0));
            n += 1;
        }
        &out[..n]
    }
}

/// `S1W` arguments `<hex addr> <2..256 hex digits>`.
pub(crate) fn s1w(s: &[u8]) -> Option<FlashCmd<'_>> {
    let i = s.iter().position(|&b| b == b' ')?;
    let (addr, data) = (hex(&s[..i])?, &s[i + 1..]);
    let whole_bytes = !data.is_empty() && data.len() % 2 == 0 && data.len() <= 2 * S1W_MAX;
    (whole_bytes && data.iter().all(u8::is_ascii_hexdigit))
        .then_some(FlashCmd::Spi1Write { addr, data: S1wData(data) })
}

/// `REG` arguments `<register 0..255> <value 0..65535>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn reg_write(s: &[u8]) -> Option<ProbeCmd> {
    let mut w = Words::strict(s);
    let register = w.num(0, 255)? as u8;
    let value = w.num(0, 65535)? as u16;
    w.end().then_some(ProbeCmd::RegWrite { register, value })
}

/// Why `key_press` takes no key.
#[cfg(feature = "debug-cmds")]
pub(crate) enum KeyError {
    /// No key name before the ` HOLD ` or the line end.
    Name,
    /// The hold time is no number in 1..=10000 ms.
    Hold,
}

/// `KEY` arguments `<name>` or `<name> HOLD <1..10000 ms>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn key_press(s: &[u8]) -> Result<KeyCmd, KeyError> {
    let mut w = Words::strict(s);
    let name = w.next().unwrap_or_default();
    let key = scope_core::key::Key::from_name(name).ok_or(KeyError::Name)?;
    match w.tail().map(|t| t.split_at_checked(5)) {
        None => Ok(KeyCmd::Press(key)),
        Some(Some((word, ms))) if same(word, lit!(b"HOLD ")) => dec(ms)
            .filter(|ms| (1..=10000).contains(ms))
            .map(|ms| KeyCmd::Hold(key, ms))
            .ok_or(KeyError::Hold),
        Some(_) => Err(KeyError::Name),
    }
}

/// `SCAL?` arguments `<1|2> <cell>`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn selfcal_query(s: &[u8]) -> Option<CellQuery> {
    let mut w = Words::strict(s);
    Some(CellQuery { ch: channel(w.next()?)?, cell: selfcal_cell(w.tail()?)? })
}

/// `SCAL HALF?` arguments `<1|2> <range> [SWEEP]`.
#[cfg(feature = "debug-cmds")]
pub(crate) fn half_gain_probe(s: &[u8]) -> Option<SelfcalCmd> {
    use scope_core::fe::{RANGE_MAX, RANGE_MIN};
    let mut w = Words::strict(s);
    let ch = channel(w.next()?)?;
    let range = w.num(u32::from(RANGE_MIN), u32::from(RANGE_MAX))? as u8;
    match w.next() {
        None => Some(SelfcalCmd::HalfProbe { ch, range }),
        Some(t) if same(t, lit!(b"SWEEP")) && w.end() => Some(SelfcalCmd::HalfSweep { ch, range }),
        Some(_) => None,
    }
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
pub(crate) fn sector_read(s: &[u8]) -> Option<FlashCmd<'static>> {
    let mut it = Words::loose(s);
    let sector = it.num(0, SREAD_SECTORS - 1)? as u16;
    let page = it.num(0, SREAD_PAGES - 1)? as u8;
    it.end().then_some(FlashCmd::SectorRead { sector, page })
}

/// The one number parser of the grammar: unsigned decimal of 1..=10 digits that fits a u32, else None (checked, no
/// wrap). Every caller bounds the value itself.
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
            lit!(b"GEN SIN 1000 1000 0 HZ"),
            lit!(b"GEN RAMP 1000 1000 0 50 SYM=250"),
            lit!(b"GEN PULS 1000 1000 0 50 DUTY=100 RISE=40 FALL=70"),
            lit!(b"GEN ARB3 1000 1000"),
            lit!(b"GEN FILE8 1000 1000"),
            lit!(b"GEN BITS0 1000 1000"),
            lit!(b"GEN MOD SWEEP 2000 500 LOG"),
            lit!(b"GEN MOD BURST 3 MANUAL"),
            lit!(b"GEN OFF"),
            lit!(b"BAT FORCE OFF"),
            lit!(b"XW 6 1 5 N"),
            lit!(b"RDUMP? 1 H"),
            lit!(b"SCAL SET 1 9 MI 5"),
            lit!(b"SCAL HALF? 1 9 SWEEP"),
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

#[cfg(test)]
#[cfg(feature = "debug-cmds")]
mod gen_tests {
    use super::gen_args;
    use scope_core::gen::{Arb, Gen, Load, Shape};

    fn args(line: &[u8]) -> Gen {
        gen_args(line).unwrap()
    }

    /// The setting the fw `console_gen` and `uirender --gen` share, per shape, keyword field and load.
    #[test]
    fn gen_maps_each_shape_and_keyword() {
        let shape = |line: &[u8]| args(line).shape;
        assert_eq!(shape(lit!(b"SIN 1.5 2000")), Shape::Sine);
        assert_eq!(shape(lit!(b"SQU 1.5 2000")), Shape::Square { duty: 500 }); // SQU has no duty argument
        assert_eq!(
            args(lit!(b"RAMP 1.5 2000 -300 50 SYM=250")).shape,
            Shape::Ramp { symmetry: 250 }
        );
        assert_eq!(
            args(lit!(b"PULS 1.5 2000 -300 50 DUTY=100 RISE=40 FALL=70")).shape,
            Shape::Pulse { duty: 100, rise_ns: 40, fall_ns: 70 }
        );
        assert_eq!(shape(lit!(b"ARB0 1.5 2000")), Shape::Arb(Arb::ALL[0]));
        assert_eq!(shape(lit!(b"ARB15 1.5 2000")), Shape::Arb(Arb::ALL[15]));
        assert_eq!(shape(lit!(b"BITS0 1.5 2000")), Shape::Bits(0));
        assert_eq!(shape(lit!(b"FILE1 1.5 2000")), Shape::File(1));
        assert_eq!(shape(lit!(b"FILE8 1.5 2000")), Shape::File(8));
        let g = args(lit!(b"SIN 1.5 2000 -300 50"));
        assert_eq!(
            g,
            Gen {
                shape: Shape::Sine,
                f_uhz: 1_500_000,
                ampl_mv: 2000,
                offset_mv: -300,
                load: Load::Ohm(50)
            }
        );
        assert_eq!(args(lit!(b"SIN 1.5 2000 -300 HZ")).load, Load::HighZ);
    }
}
