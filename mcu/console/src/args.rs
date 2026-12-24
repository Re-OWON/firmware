//! Argument parsing of the console grammar: the one number parser (`dec`, `signed`), name arguments (`channel`, `window`), hex, and the
//! argument parsers of GEN / GEN MOD, SHADOW FFT, XW, FFT 1 and SCAL SET with their argument types.

use super::*;

pub(crate) fn nibble(d: u8) -> u8 {
    match d {
        b'0'..=b'9' => d - b'0',
        b'a'..=b'f' => d - b'a' + 10,
        b'A'..=b'F' => d - b'A' + 10,
        _ => 0,
    }
}

/// Unsigned hex of 1..=8 digits (no prefix); anything else = None.
pub(crate) fn hex(s: &[u8]) -> Option<u32> {
    if s.is_empty() || s.len() > 8 || !s.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    Some(s.iter().fold(0, |v, &d| (v << 4) | u32::from(nibble(d))))
}

/// The shared argument reader of the grammar: the words of an argument, split at each space. `strict` keeps empty
/// words (two spaces = an empty word, which no number or name takes: `GEN`, `GEN MOD`, `SHADOWM?`); `loose` skips
/// them. One non-generic reader for every multi-word argument (each `split` closure was its own iterator copy).
pub(crate) struct Words<'a> {
    rest: Option<&'a [u8]>,
    skip_empty: bool,
}

impl<'a> Words<'a> {
    pub(crate) fn strict(s: &'a [u8]) -> Self {
        Words { rest: Some(s), skip_empty: false }
    }
    pub(crate) fn loose(s: &'a [u8]) -> Self {
        Words { rest: Some(s), skip_empty: true }
    }
    /// The next word as a decimal number in `lo..=hi`.
    #[inline(never)]
    pub(crate) fn num(&mut self, lo: u32, hi: u32) -> Option<u32> {
        dec(self.next()?).filter(|v| (lo..=hi).contains(v))
    }
    /// The rest of the argument unsplit (`splitn(2, ..)`'s second part).
    pub(crate) fn tail(&mut self) -> Option<&'a [u8]> {
        self.rest.take()
    }
    /// True when no word is left (the argument ends).
    pub(crate) fn end(&mut self) -> bool {
        self.next().is_none()
    }
}

impl<'a> Iterator for Words<'a> {
    type Item = &'a [u8];
    #[inline(never)]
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

/// Two hex numbers separated by one space.
#[inline(never)]
pub(crate) fn two_hex(s: &[u8]) -> Option<(u32, u32)> {
    let i = s.iter().position(|&b| b == b' ')?;
    Some((hex(&s[..i])?, hex(&s[i + 1..])?))
}

/// `GenArgs::shape` of file slot 1 (`FILE1`); slot n = `GEN_FILE_BASE + n - 1` (above the bit patterns 20..).
pub const GEN_FILE_BASE: u8 = 32;

/// Console generator setting (fw maps it to fpgamap::gen::Gen; amplitude / offset at the load).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GenArgs {
    /// 0 sine, 1 square, 2 ramp, 3 pulse (50 % duty / symmetry, sharp pulse edges), 4 + k = built-in arb k (ARB0..ARB15),
    /// 20 + p = decode test bit pattern p (`BITS<p>`, scope_core::decode_patterns::PATTERNS; patterns 0, 1, 3 are also the GEN
    /// Types UART / LIN / CAN and the SCPI `:FUNCtion` names; not in the usage text), `GEN_FILE_BASE - 1 + n` = file slot n (`FILE1..FILE8`, the file
    /// ARB<n>.CSV; `ARB<n>` stays the built-in arb n).
    pub shape: u8,
    /// Frequency in micro-Hz (`<Hz>` takes up to 6 decimals: `1.5`, `0.000001` is below the 1 Hz minimum), 1..=30 MHz.
    pub f_uhz: u64,
    pub mvpp: u32,
    pub offset_mv: i32,
    /// Load in ohm, 0 = High Z.
    pub load_ohm: u16,
    /// Ramp symmetry in permille (`SYM`, default 500; only the ramp takes it).
    pub symmetry: u16,
    /// Pulse width in permille of the period (`DUTY`, default 500; only the pulse takes it).
    pub duty: u16,
    /// Pulse rise / fall time in ns (`RISE` / `FALL`, default 0 = sharp edge; only the pulse takes them).
    pub rise_ns: u32,
    pub fall_ns: u32,
}

impl GenArgs {
    /// The generator setting the console command sets (the fw `console_gen` and `uirender --gen` both map through this):
    /// SQU has no duty argument (50 %), the ramp takes `SYM`, the pulse `DUTY` / `RISE` / `FALL`.
    pub fn gen(&self) -> fpgamap::gen::Gen {
        use fpgamap::gen::{Gen, Load, Shape};
        Gen {
            shape: match self.shape {
                0 => Shape::Sine,
                1 => Shape::Square { duty: 500 },
                2 => Shape::Ramp { symmetry: self.symmetry },
                3 => Shape::Pulse { duty: self.duty, rise_ns: self.rise_ns, fall_ns: self.fall_ns },
                k @ 4..=19 => Shape::Arb(fpgamap::gen::Arb::ALL[usize::from(k - 4)]),
                k @ GEN_FILE_BASE..=39 => Shape::File(k - GEN_FILE_BASE + 1), // `GEN FILE<n>`: ARB<n>.CSV
                k => Shape::Bits(k - 20), // decode test bit pattern (console `GEN BITS<p>`, p checked by the parser)
            },
            f_uhz: self.f_uhz,
            ampl_mv: self.mvpp,
            offset_mv: self.offset_mv,
            load: if self.load_ohm == 0 { Load::HighZ } else { Load::Ohm(self.load_ohm) },
        }
    }
}

/// Largest `RISE` / `FALL` the console takes (ns); the screen clamps it to its own limit for the period.
pub const GEN_EDGE_NS_MAX: u32 = 1_000_000_000;

/// `<Hz>`: whole Hz with an optional fraction of 1..=6 digits (`1`, `1.5`, `0.000001`) in micro-Hz.
#[inline(never)]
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
    /// `SWEEP <stop Hz 1..30000000> <time ms 100..100000> [LIN|LOG]`.
    Sweep {
        stop_hz: u32,
        time_ms: u32,
        log: bool,
    },
    /// `AM <depth 0..1000 (0.1 %)> <rate 1..100 (0.1 Hz)>`.
    Am {
        depth_pm: u16,
        rate_dhz: u16,
    },
    /// `FM <deviation Hz 1..30000000> <rate 1..100 (0.1 Hz)>`.
    Fm {
        dev_hz: u32,
        rate_dhz: u16,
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
    pub fn apply(self, m: &mut fpgamap::gen_settings::GenMod, f_uhz: u64) {
        use fpgamap::gen_settings::ModMode;
        match self {
            GenModCmd::Off => m.mode = ModMode::Off,
            GenModCmd::Sweep { stop_hz, time_ms, log } => {
                m.mode = ModMode::Sweep;
                m.set_f2_hz(i64::from(stop_hz));
                m.set_sweep_time_ms(i64::from(time_ms));
                m.set_log(log);
            }
            GenModCmd::Am { depth_pm, rate_dhz } => {
                m.mode = ModMode::Am;
                m.set_depth(i64::from(depth_pm));
                m.set_rate_dhz(i64::from(rate_dhz));
            }
            GenModCmd::Fm { dev_hz, rate_dhz } => {
                m.mode = ModMode::Fm;
                m.set_f2_hz(i64::from(dev_hz));
                m.set_rate_dhz(i64::from(rate_dhz));
            }
            GenModCmd::Burst { cycles, period_us } => {
                m.set_count(i64::from(cycles), f_uhz);
                m.mode = ModMode::Burst;
                m.set_manual(period_us.is_none());
                if let Some(us) = period_us {
                    m.set_burst_period_us(i64::from(us), f_uhz);
                }
            }
        }
    }
}

#[inline(never)]
pub(crate) fn gen_mod_cmd(s: &[u8]) -> Option<GenModCmd> {
    use fpgamap::gen_settings as gs;
    let mut a = Words::strict(s);
    let rate = |a: &mut Words| {
        a.num(u32::from(gs::RATE_DHZ_MIN), u32::from(gs::RATE_DHZ_MAX)).map(|r| r as u16)
    };
    let cmd = match a.next()? {
        l if l == lit!(b"OFF") => GenModCmd::Off,
        l if l == lit!(b"SWEEP") => {
            let stop_hz = a.num(1, gs::F2_HZ_MAX)?;
            let time_ms = a.num(gs::SWEEP_MS_MIN, gs::SWEEP_MS_MAX)?;
            let log = match a.next() {
                None => false,
                Some(l) if l == lit!(b"LIN") => false,
                Some(l) if l == lit!(b"LOG") => true,
                Some(_) => return None,
            };
            GenModCmd::Sweep { stop_hz, time_ms, log }
        }
        l if l == lit!(b"AM") => {
            let depth_pm = a.num(0, u32::from(gs::DEPTH_MAX))? as u16;
            GenModCmd::Am { depth_pm, rate_dhz: rate(&mut a)? }
        }
        l if l == lit!(b"FM") => {
            let dev_hz = a.num(1, gs::F2_HZ_MAX)?;
            GenModCmd::Fm { dev_hz, rate_dhz: rate(&mut a)? }
        }
        l if l == lit!(b"BURST") => {
            let cycles = a.num(1, u32::from(u16::MAX))? as u16;
            let period_us = match a.next()? {
                l if l == lit!(b"MANUAL") => None,
                w => Some(dec(w).filter(|p| (1..=gs::BURST_US_MAX).contains(p))?),
            };
            GenModCmd::Burst { cycles, period_us }
        }
        _ => return None,
    };
    a.end().then_some(cmd)
}

#[inline(never)]
pub(crate) fn gen_args(s: &[u8]) -> Option<GenArgs> {
    let mut a = Words::strict(s);
    let shape = match a.next()? {
        l if l == lit!(b"SIN") => 0,
        l if l == lit!(b"SQU") => 1,
        l if l == lit!(b"RAMP") => 2,
        l if l == lit!(b"PULS") => 3,
        [b'A', b'R', b'B', d @ ..] => 4 + dec(d).filter(|&k| k < 16)? as u8,
        [b'F', b'I', b'L', b'E', d @ ..] => {
            GEN_FILE_BASE - 1 + dec(d).filter(|&k| (1..=8).contains(&k))? as u8
        }
        [b'B', b'I', b'T', b'S', d @ ..] => {
            20 + dec(d).filter(|&k| (k as usize) < scope_core::decode_patterns::PATTERNS.len())?
                as u8
        }
        _ => return None,
    };
    let f_uhz = dec_uhz(a.next()?).filter(|f| (1_000_000..=30_000_000_000_000).contains(f))?;
    let mvpp = a.num(0, 20_000)?;
    let (mut offset_mv, mut load_ohm) = (None, None);
    let (mut symmetry, mut duty, mut rise_ns, mut fall_ns) = (None, None, None, None);
    for w in a {
        // positional offset, load; after the first keyword only keywords (a shape parameter is taken by its own shape only)
        let permille = |v: &[u8]| dec(v).filter(|&p| p <= 1000).map(|p| p as u16);
        let (name, val) = match w.iter().position(|&b| b == b'=') {
            Some(i) => (&w[..i], &w[i + 1..]),
            None => (w, &[][..]),
        };
        let known = [lit!(b"SYM"), lit!(b"DUTY"), lit!(b"RISE"), lit!(b"FALL")].contains(&name);
        if !known {
            if symmetry.is_some() || duty.is_some() || rise_ns.is_some() || fall_ns.is_some() {
                return None;
            }
            if offset_mv.is_none() {
                offset_mv = Some(signed(w, 20_000)?);
            } else if load_ohm.is_none() {
                load_ohm = Some(if w == lit!(b"HZ") {
                    0
                } else {
                    dec(w).filter(|&r| (1..=10_000).contains(&r))? as u16
                });
            } else {
                return None;
            }
        } else if name == lit!(b"SYM") && shape == 2 && symmetry.is_none() {
            symmetry = Some(permille(val)?);
        } else if shape == 3 && name == lit!(b"DUTY") && duty.is_none() {
            duty = Some(permille(val)?);
        } else if shape == 3 && name == lit!(b"RISE") && rise_ns.is_none() {
            rise_ns = Some(dec(val).filter(|&n| n <= GEN_EDGE_NS_MAX)?);
        } else if shape == 3 && name == lit!(b"FALL") && fall_ns.is_none() {
            fall_ns = Some(dec(val).filter(|&n| n <= GEN_EDGE_NS_MAX)?);
        } else {
            return None;
        }
    }
    Some(GenArgs {
        shape,
        f_uhz,
        mvpp,
        offset_mv: offset_mv.unwrap_or(0),
        load_ohm: load_ohm.unwrap_or(50),
        symmetry: symmetry.unwrap_or(500),
        duty: duty.unwrap_or(500),
        rise_ns: rise_ns.unwrap_or(0),
        fall_ns: fall_ns.unwrap_or(0),
    })
}

/// `<8|16> <1|2> <RECT|HANN|FLAT> [RAW]`.
#[inline(never)]
pub(crate) fn shadow_fft(s: &[u8]) -> Option<ShadowFft> {
    let mut it = Words::loose(s);
    let k16 = match it.next()? {
        l if l == lit!(b"8") => false,
        l if l == lit!(b"16") => true,
        _ => return None,
    };
    let ch2 = channel(it.next()?)? == 1;
    let window = window(it.next()?)?;
    let raw = match it.next() {
        None => false,
        Some(l) if l == lit!(b"RAW") => true,
        Some(_) => return None,
    };
    it.end().then_some(ShadowFft { k16, ch2, window: window as u8, raw })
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

#[inline(never)]
pub(crate) fn bus_write_test(s: &[u8]) -> Option<BusWriteTest> {
    let mut it = Words::loose(s);
    let dset = dec(it.next()?)?;
    let frames = dec(it.next()?)?;
    let mut seed = None;
    let mut mode = XwMode::Plain;
    for w in it.by_ref().take(2) {
        match w {
            l if l == lit!(b"N") && mode == XwMode::Plain => mode = XwMode::Neighbours,
            l if l == lit!(b"D") && mode == XwMode::Plain => mode = XwMode::Dma,
            w if mode == XwMode::Plain && seed.is_none() => {
                seed = Some(dec(w).filter(|&s| s <= 99_999)?);
            }
            _ => return None,
        }
    }
    let seed = seed.unwrap_or(1);
    if !it.end() || !(4..=10).contains(&dset) || !(1..=XW_MAX_FRAMES).contains(&frames) {
        return None;
    }
    Some(BusWriteTest { dset: dset as u8, frames: frames as u8, seed, mode })
}

/// The correction cell names of `selfcal_cell` (a named static: cold rodata, see `lit!`).
static SELFCAL_CELLS: [[u8; 2]; 5] = [*b"LO", *b"HI", *b"BW", *b"AD", *b"MI"];

/// A correction cell name: LO = 0, HI = 1, BW = 2 (selfcal::BW_CELL, the 20 MHz limit cell), AD = 3
/// (selfcal::HALF_CELL, the match of the ADC halves; query only), MI = 4 (selfcal::MID_CELL, the centre), any case.
pub(crate) fn selfcal_cell(name: &[u8]) -> Option<u8> {
    SELFCAL_CELLS.iter().position(|n| name.eq_ignore_ascii_case(n)).map(|i| i as u8)
}

/// `SCAL SET` arguments: `<1|2> <range 0..15> <LO|HI|BW|MI> <code>`, code signed (-4096..4096; the legal limit per cell is
/// the fw's check).
#[inline(never)]
pub(crate) fn selfcal_set(s: &[u8]) -> Option<SelfcalCmd> {
    let mut it = Words::loose(s);
    let ch = channel(it.next()?)?;
    let range = it.num(0, 15)? as u8;
    let end = selfcal_cell(it.next()?).filter(|&e| e != 3)?; // AD is measured only
    let code = signed(it.next()?, 4096)? as i16;
    it.end().then_some(SelfcalCmd::SelfCalSet { ch, range, end, code })
}

/// `FFT 1..` arguments as the view config: window, source 1 CH1 / 2 CH2 / 3 Math (prep) / 4 CH1+CH2
/// (CH1 takes the first turn), size code 0..4 (4 = 16K), zoom, start bin 0..8191, mode N / A / M, avg_k, linear, marker, ref_code, gain.
#[inline(never)]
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
        l if l == lit!(b"N") => Mode::Normal,
        l if l == lit!(b"A") => Mode::Average,
        l if l == lit!(b"M") => Mode::MaxHold,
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
        linear,
        start_bin: start,
        ref_code,
        gain,
        peaks: false,
        dbv: false,
    })
}

/// `S1W` arguments `<hex addr> <2..256 hex digits>`; the data stays in the line
/// (`Console::payload`).
pub(crate) fn s1w(s: &[u8]) -> Option<FlashCmd> {
    let i = s.iter().position(|&b| b == b' ')?;
    let (addr, data) = (hex(&s[..i])?, &s[i + 1..]);
    let whole_bytes = !data.is_empty() && data.len() % 2 == 0 && data.len() <= 2 * S1W_MAX;
    (whole_bytes && data.iter().all(u8::is_ascii_hexdigit)).then_some(FlashCmd::Spi1Write(addr))
}

/// `REG` arguments `<register 0..255> <value 0..65535>`.
pub(crate) fn reg_write(s: &[u8]) -> Option<ProbeCmd> {
    let mut w = Words::strict(s);
    let register = w.num(0, 255)? as u8;
    let value = w.num(0, 65535)? as u16;
    w.end().then_some(ProbeCmd::RegWrite(register, value))
}

/// Why `key_press` takes no key.
pub(crate) enum KeyError {
    /// No key name before the ` HOLD ` or the line end.
    Name,
    /// The hold time is no number in 1..=10000 ms.
    Hold,
}

/// `KEY` arguments `<name>` or `<name> HOLD <1..10000 ms>`.
pub(crate) fn key_press(s: &[u8]) -> Result<KeyCmd, KeyError> {
    let mut w = Words::strict(s);
    let name = w.next().unwrap_or_default();
    let key = scope_core::key::Key::from_name(name).ok_or(KeyError::Name)?;
    match w.tail().map(|t| t.split_at_checked(5)) {
        None => Ok(KeyCmd::Key(key)),
        Some(Some((word, ms))) if word.eq_ignore_ascii_case(lit!(b"HOLD ")) => dec(ms)
            .filter(|ms| (1..=10000).contains(ms))
            .map(|ms| KeyCmd::KeyHold(key, ms))
            .ok_or(KeyError::Hold),
        Some(_) => Err(KeyError::Name),
    }
}

/// `SCAL?` arguments `<1|2> <cell>` as (channel, cell).
pub(crate) fn selfcal_query(s: &[u8]) -> Option<(u8, u8)> {
    let mut w = Words::strict(s);
    Some((channel(w.next()?)?, selfcal_cell(w.tail()?)?))
}

/// `SCAL HALF?` arguments `<1|2> <range> [SWEEP]`.
#[cfg(feature = "debug-deep")]
pub(crate) fn half_gain_probe(s: &[u8]) -> Option<SelfcalCmd> {
    use scope_core::fe::{RANGE_MAX, RANGE_MIN};
    let mut w = Words::strict(s);
    let ch = channel(w.next()?)?;
    let range = w.num(u32::from(RANGE_MIN), u32::from(RANGE_MAX))? as u8;
    match w.next() {
        None => Some(SelfcalCmd::HalfProbe { ch, range }),
        Some(t) if t.eq_ignore_ascii_case(lit!(b"SWEEP")) && w.end() => {
            Some(SelfcalCmd::HalfSweep { ch, range })
        }
        Some(_) => None,
    }
}

/// `SHADOWM?` arguments `<1|2>` or `<1|2> stats <0|1>`.
pub(crate) fn shadow_meas(s: &[u8]) -> Option<ShadowCmd> {
    let mut w = Words::strict(s);
    let ch = channel(w.next()?)?;
    match w.tail() {
        None => Some(ShadowCmd::ShadowMeas(ch)),
        Some(t) if t == lit!(b"stats 0") => Some(ShadowCmd::ShadowMeasStats(ch, 0)),
        Some(t) if t == lit!(b"stats 1") => Some(ShadowCmd::ShadowMeasStats(ch, 1)),
        Some(_) => None,
    }
}

/// `RDUMP?` arguments `<1|2> H|W|R <page>|D <page>`.
pub(crate) fn record_dump(s: &[u8]) -> Option<RecordCmd> {
    let mut it = Words::loose(s);
    let lane = channel(it.next()?)?;
    let what = match it.next()? {
        l if l == lit!(b"H") => Dump::Header,
        l if l == lit!(b"W") => Dump::Written,
        l if l == lit!(b"R") => Dump::Record(it.num(0, DUMP_PAGES_MAX)? as u16),
        l if l == lit!(b"D") => Dump::Display(it.num(0, DUMP_PAGES_MAX)? as u16),
        _ => return None,
    };
    it.end().then_some(RecordCmd::RecordDump { lane, what })
}

/// `RTAKE?` arguments `<1|2|12> <1..4>`.
pub(crate) fn record_takes(s: &[u8]) -> Option<RecordCmd> {
    let mut it = Words::loose(s);
    let lanes = match it.next()? {
        l if l == lit!(b"1") => [true, false],
        l if l == lit!(b"2") => [false, true],
        l if l == lit!(b"12") => [true, true],
        _ => return None,
    };
    let reps = it.num(1, 4)? as u8;
    it.end().then_some(RecordCmd::RecordTakes { lanes, reps })
}

/// `SREAD?` arguments `<sector> <page>`.
pub(crate) fn sector_read(s: &[u8]) -> Option<FlashCmd> {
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
pub(crate) fn signed(s: &[u8], max: u32) -> Option<i32> {
    let (neg, digits) = match s {
        [b'-', d @ ..] => (true, d),
        [b'+', d @ ..] => (false, d),
        d => (false, d),
    };
    let v = dec(digits).filter(|&v| v <= max)? as i32;
    Some(if neg { -v } else { v })
}

/// Channel argument `1` | `2` -> index 0 | 1.
pub(crate) fn channel(w: &[u8]) -> Option<u8> {
    match w {
        l if l == lit!(b"1") => Some(0),
        l if l == lit!(b"2") => Some(1),
        _ => None,
    }
}

/// Window argument `RECT` | `HANN` | `FLAT`.
pub(crate) fn window(w: &[u8]) -> Option<Window> {
    match w {
        l if l == lit!(b"RECT") => Some(Window::Rect),
        l if l == lit!(b"HANN") => Some(Window::Hann),
        l if l == lit!(b"FLAT") => Some(Window::FlatTop),
        _ => None,
    }
}

#[cfg(test)]
mod gen_tests {
    use super::{GEN_FILE_BASE, GenArgs};
    use fpgamap::gen::{Arb, Gen, Load, Shape};

    fn args(shape: u8) -> GenArgs {
        GenArgs {
            shape,
            f_uhz: 1_500_000,
            mvpp: 2000,
            offset_mv: -300,
            load_ohm: 50,
            symmetry: 250,
            duty: 100,
            rise_ns: 40,
            fall_ns: 70,
        }
    }

    /// The one mapping the fw `console_gen` and `uirender --gen` share, per shape, keyword field and load.
    #[test]
    fn gen_maps_each_shape_and_keyword() {
        let shape = |k: u8| args(k).gen().shape;
        assert_eq!(shape(0), Shape::Sine);
        assert_eq!(shape(1), Shape::Square { duty: 500 }); // SQU has no duty argument
        assert_eq!(shape(2), Shape::Ramp { symmetry: 250 }); // SYM
        assert_eq!(shape(3), Shape::Pulse { duty: 100, rise_ns: 40, fall_ns: 70 }); // DUTY / RISE / FALL
        assert_eq!(shape(4), Shape::Arb(Arb::ALL[0]));
        assert_eq!(shape(19), Shape::Arb(Arb::ALL[15]));
        assert_eq!(shape(20), Shape::Bits(0));
        assert_eq!(shape(GEN_FILE_BASE), Shape::File(1));
        assert_eq!(shape(GEN_FILE_BASE + 7), Shape::File(8));
        let g = args(0).gen();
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
        assert_eq!(GenArgs { load_ohm: 0, ..args(0) }.gen().load, Load::HighZ);
    }
}
