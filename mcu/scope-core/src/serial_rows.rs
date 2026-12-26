//! The serial-trigger row values of a decode setup: from the decode options
//! (`decode::menu::DecodeOptions`) and the value to trigger on (`SerialValue`), the numbers the
//! FPGA's serial trigger (type 6) is programmed with: pattern, mask, cfg, bit period and slope.
//! Pure table work on `decode::menu` + the `decode::patterns` const fns; no bus access (the writes
//! are the trigger setup's).
//!
//! Row layout (the rows are declared in `fpga/hds307s` module `rows_trigser`, row `ser_cfg` and its
//! neighbours, and generated into `regs`): 0x40-0x43 `ser_pattern` and
//! 0x44-0x47 `ser_mask` (64 bits each, low word first), 0x48 `ser_cfg` ([5:0] N - 1, [7:6] mode 0
//! async / 1 I2C / 2 SPI, [8] SPI clock edge (1 = falling), [12:9] idle count K, [14:13] framing 0
//! plain / 1 CAN / 2 UART byte pair), `trig_time` (0x39 / 0x3A) = the bit period in 8 ns clocks,
//! 0x3F [2:0] = 6 = serial; N = 2 .. 64. The combinations written here are the ones listed below.
//!
//! Bit order: the samples are taken in time order after the start edge; the first sample lands at
//! pattern bit N - 1, the last at bit 0 (so an MSB-first byte compares as the byte itself). Unused
//! high bits and masked bits: pattern 0, mask 0.
//!
//! What is compared, per protocol (the samples start AT the start edge, so sample 0 is the start
//! bit / SOF / the first address bit):
//! - UART: start bit, 7 or 8 data bits LSB first, the parity bit when set, one stop bit (frame F =
//!   9 .. 11), slope falling; `id` = the data byte (7-bit: the low 7 bits). K = 1 (the stop bit).
//!   With `data` (byte 2): byte 1 frame + byte 2 frame (N = 2 F), framing UART pair: the engine
//!   waits after each byte for the next start edge (any gap) and compares the latest two bytes at
//!   each byte end, so a pair matches anywhere in the data, also inside a back-to-back burst (bytes
//!   are framed from the first idle gap). Without byte 2 the rows stay the one-frame ones, not a
//!   pair with byte 2 masked: that would hit one frame late and hold a lone byte until the next
//!   one.
//! - LIN: the protected-ID byte (start, 8 bits LSB first, stop; N = 10), `id` = the 6-bit ID,
//!   parity bits added. The break / sync are not compared (the engine frames single bytes): any
//!   byte equal to the PID after an idle bit also matches. Always 8 bits no parity (the LIN frame),
//!   whatever the UART Bits / Parity items say.
//! - CAN: CAN_H levels (dominant = high), slope rising, framing CAN (the engine starts a frame
//!   after 6 idle bits, more than the 5 recessive bits stuffing allows inside a frame); `id` = the
//!   standard or extended ID. The engine removes the stuff bits, the samples are the logical bits:
//!   standard SOF, ID 11, RTR, IDE = 0, r0, DLC 4 (N = 19), + data byte 1 (N = 27); extended SOF,
//!   ID 11 (`id` [28:18]), SRR = 1, IDE = 1, ID 18 ([17:0]), RTR (N = 33), + r1, r0, DLC 4, data
//!   byte 1 (N = 47). r0 / r1 / DLC are masked; RTR is masked without a data byte and compared as 0
//!   (data frame) with one. Each recessive-to-dominant edge of the frame restarts the bit grid, so
//!   the clock error is checked at +-3 % (about 5 % ideal).
//! - I2C: the 7-bit address MSB first, the R/W bit (compared only when `rw` is set) at the clock
//!   rising edges (N = 8); with `data`: + ACK (masked) + data byte MSB first (N = 17). Start = SDA
//!   falls while SCL high (slope falling); mode 1, no period, no K. The ACK of the address alone is
//!   never compared.
//! - SPI: one 8 bit word on the data lane at the clock edge of the SPI Edge item, in the SPI Order
//!   item's order. Mode 2, no period, no K. Start = the first such edge after a pause, also inside
//!   a word. The engine measures the clock itself: a pause is longer than 4 clock periods, the
//!   decoder's rule (`decode::spi`), or longer than 8.4 ms. After a settings write the 8.4 ms count
//!   from the write, and alone until two edges have shown the period. Words with shorter pauses
//!   between them are one burst: only its first word can trigger. A clock below about 120 Hz never
//!   triggers.
//! - DMX, Modbus, 1-Wire, NEC: the UART byte rows; `data` / `ext` / `rw` are ignored there and for
//!   LIN / SPI.
//!
//! `source_ch2` is the channel the trigger source is set to: the decode input for the one-lane
//! protocols, the DATA lane for I2C / SPI (CH2 unless the lanes are swapped; the other channel is
//! the clock).
use crate::decode::lin::protected_id;
use crate::decode::menu::{self as menu, DecodeOptions};
use crate::decode::uart::{Bits, Parity};
use crate::measure::CLOCK_HZ;

// The rows 0x40 / 0x44 / 0x48 are the generated `regs::SER_PATTERN` / `SER_MASK` / `SER_CFG`
// (`fpga/hds307s` module `rows_trigser`).
/// `trig_type` value of the serial trigger (reg 0x3F [2:0]).
pub const TRIG_TYPE_SERIAL: u8 = 6;
/// `ser_cfg` [7:6].
pub const MODE_ASYNC: u16 = 0;
pub const MODE_I2C: u16 = 1;
pub const MODE_SPI: u16 = 2;
const BYTE_IDLE_K: u16 = 1;
/// `ser_cfg` [14:13]: N samples one bit period apart.
pub const FRAMING_PLAIN: u16 = 0;
/// `ser_cfg` [14:13]: CAN bit stuffing, bit grid restarted at every start edge, a frame starts
/// after 6 idle bits (the idle count of `ser_cfg` is not used).
pub const FRAMING_CAN: u16 = 1;
/// `ser_cfg` [14:13]: two UART bytes of N / 2 bits with any gap, compared at every byte end.
pub const FRAMING_UART_PAIR: u16 = 2;
/// The shortest bit period the engine takes, in 8 ns clocks (the engine's minimum period).
pub const MIN_PERIOD: u32 = 16;
// no bit rate of the menus gives a shorter bit period (I2C and SPI write no period)
const _: () = {
    let mut i = 0;
    while i < menu::BAUDS.len() {
        assert!(bit_period(menu::BAUDS[i]) >= MIN_PERIOD);
        i += 1;
    }
    i = 0;
    while i < menu::CAN_RATES.len() {
        assert!(bit_period(menu::CAN_RATES[i]) >= MIN_PERIOD);
        i += 1;
    }
    assert!(bit_period(crate::decode::dmx::BAUD) >= MIN_PERIOD);
};

/// The value a serial trigger matches (where it is kept is the trigger menu's; the builders only
/// read it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SerialValue {
    /// CAN: the identifier (11 bits, 29 with `ext`); I2C: the 7-bit address; LIN: the ID 0..63;
    /// UART, DMX, Modbus, 1-Wire, NEC: the (first) byte; SPI: the word. Extra high bits are
    /// ignored.
    pub id: u32,
    /// CAN: `id` is a 29-bit extended identifier.
    pub ext: bool,
    /// CAN: data byte 1; UART: byte 2; I2C: the first data byte. None = not compared.
    pub data: Option<u8>,
    /// I2C: the R/W bit.
    pub rw: ReadWrite,
}

/// The I2C transfer direction a serial trigger matches; as a number the R/W bits of `SerialWord`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum ReadWrite {
    /// The R/W bit is not compared.
    #[default]
    Either = 0,
    Write = 1,
    Read = 2,
}

/// The programmed values of one serial trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialRows {
    /// 0x40-0x43.
    pub pattern: u64,
    /// 0x44-0x47.
    pub mask: u64,
    /// 0x48.
    pub cfg: u16,
    /// trig_time (0x39 / 0x3A): the bit period in 8 ns clocks (async), 0 for I2C and SPI.
    pub period: u32,
    /// trig_slope: the start edge is rising (CAN) or falling (everything else).
    pub rising: bool,
    /// The trigger source is CH2.
    pub source_ch2: bool,
}

impl SerialRows {
    /// Number of samples N.
    pub const fn samples(&self) -> u32 {
        regs::ser_cfg::N_MINUS_1.get(self.cfg) as u32 + 1
    }
}

/// The bit period of `baud` in 8 ns clocks, rounded to nearest.
pub const fn bit_period(baud: u32) -> u32 {
    (CLOCK_HZ + baud / 2) / baud
}

/// A frame of samples in time order: bit j of `s` = level of sample j, bit j of `care` = sample j
/// compared.
#[derive(Clone, Copy)]
struct Frame {
    s: u64,
    care: u64,
    n: u32,
}

impl Frame {
    const NEW: Frame = Frame { s: 0, care: 0, n: 0 };

    const fn bit(mut self, level: bool, compared: bool) -> Self {
        self.s |= (level as u64) << self.n;
        self.care |= (compared as u64) << self.n;
        self.n += 1;
        self
    }

    /// The low `count` bits of `value`, MSB first.
    const fn msb(mut self, value: u32, count: u32, compared: bool) -> Self {
        let mut i = count;
        while i > 0 {
            i -= 1;
            self = self.bit(value >> i & 1 != 0, compared);
        }
        self
    }

    /// `n` samples (bit j = sample j), all compared, after the ones there.
    const fn samples(self, s: u32, n: u32) -> Self {
        Frame {
            s: self.s | (s as u64) << self.n,
            care: self.care | ((1u64 << n) - 1) << self.n,
            n: self.n + n,
        }
    }
}

/// How a frame is programmed: the `ser_cfg` fields, the bit period and the trigger source.
struct Setup {
    mode: u16,
    spi_falling: bool,
    k: u16,
    framing: u16,
    period: u32,
    rising: bool,
    ch2: bool,
}

impl Setup {
    /// A plain async frame on channel 1 without idle count: the call sites name what differs.
    const BASE: Setup = Setup {
        mode: MODE_ASYNC,
        spi_falling: false,
        k: 0,
        framing: FRAMING_PLAIN,
        period: 0,
        rising: false,
        ch2: false,
    };
}

/// The rows of frame `f`: sample j at pattern / mask bit n - 1 - j; masked samples pattern 0.
// Inlined into the cold `build`: a symbol of its own would sit in the hot zone.
#[inline(always)]
const fn rows(f: Frame, setup: Setup) -> SerialRows {
    let Setup { mode, spi_falling, k, framing, period, rising, ch2 } = setup;
    let nm1 = (f.n - 1) as u16;
    let back = 64 - f.n;
    SerialRows {
        pattern: (f.s & f.care).reverse_bits() >> back,
        mask: f.care.reverse_bits() >> back,
        cfg: regs::ser_cfg::pack(nm1, mode, spi_falling as u16, k, framing),
        period,
        rising,
        source_ch2: ch2,
    }
}

/// A byte frame (start 0, `bits` data bits LSB first, optional parity bit, stop 1) as samples (bit
/// j = sample j), and N.
const fn byte_samples(byte: u8, bits: u32, parity: Parity) -> (u32, u32) {
    let data = byte as u32 & ((1u32 << bits) - 1);
    let mut s = data << 1; // sample 0 = start bit 0
    let mut n = 1 + bits;
    match parity {
        Parity::None => {}
        Parity::Even => {
            s |= (data.count_ones() & 1) << n;
            n += 1;
        }
        Parity::Odd => {
            s |= ((data.count_ones() & 1) ^ 1) << n;
            n += 1;
        }
    }
    s |= 1 << n; // stop bit
    (s, n + 1)
}

/// CAN logical frame (module doc), as CAN_H levels (dominant = high = logical 0).
const fn can_frame(v: SerialValue) -> Frame {
    let d = v.data.is_some();
    let mut f = Frame::NEW.bit(false, true); // SOF
    if v.ext {
        f = f
            .msb(v.id >> 18, 11, true)
            .bit(true, true)
            .bit(true, true)
            .msb(v.id, 18, true)
            .bit(false, d);
        if d {
            f = f.msb(0, 6, false); // r1 r0 DLC
        }
    } else {
        f = f.msb(v.id, 11, true).bit(false, d).bit(false, true).msb(0, 5, false); // RTR IDE r0 DLC
    }
    if let Some(b) = v.data {
        f = f.msb(b as u32, 8, true);
    }
    f.s = !f.s & f.care;
    f
}

/// The rows of the decode setup `o` triggering on `v`, as the trigger writes them.
pub fn trigger_rows(o: DecodeOptions, v: SerialValue) -> SerialRows {
    build(o, v)
}

/// The one-frame rows of the decode setup `o` triggering on `value` (UART: the data byte, LIN: the
/// ID 0..63, CAN: the
/// standard ID, I2C: the address byte (address << 1 | R/W), SPI: the data word; extra high bits
/// are ignored).
pub fn serial_rows(o: DecodeOptions, value: u16) -> SerialRows {
    let i2c = menu::protocol(o) == menu::Protocol::I2c;
    let v = SerialValue {
        id: if i2c { u32::from(value) >> 1 & 0x7F } else { u32::from(value) },
        rw: match value & 1 {
            _ if !i2c => ReadWrite::Either,
            0 => ReadWrite::Write,
            _ => ReadWrite::Read,
        },
        ext: false,
        data: None,
    };
    build(o, v)
}

/// The channel the serial trigger engine reads (`SerialRows::source_ch2`, true = CH2): the decode
/// input for the one-lane protocols, the DATA lane for I2C / SPI (CH2 unless the lanes are
/// swapped). The one home of the choice: `build` and `Setup::trig_channel` (the trigger level
/// refers to this channel, not to the edge Source item).
pub const fn source_ch2(o: DecodeOptions) -> bool {
    match menu::protocol(o) {
        menu::Protocol::I2c | menu::Protocol::Spi => !menu::lanes_swapped(o),
        _ => menu::input_ch2(o),
    }
}

// cold: runs per key press, SCPI message or settings load, never per pass
#[cfg_attr(target_os = "none", optimize(size))]
fn build(o: DecodeOptions, v: SerialValue) -> SerialRows {
    let one_lane_ch2 = source_ch2(o);
    let byte = |b: u8, bits: u32, parity: Parity, baud: u32| {
        let (s, n) = byte_samples(b, bits, parity);
        rows(
            Frame::NEW.samples(s, n),
            Setup { k: BYTE_IDLE_K, period: bit_period(baud), ch2: one_lane_ch2, ..Setup::BASE },
        )
    };
    match menu::protocol(o) {
        menu::Protocol::Uart
        | menu::Protocol::OneWire
        | menu::Protocol::Nec
        | menu::Protocol::Modbus
            if v.data.is_some() =>
        {
            let c = menu::config(o, 0);
            let bits = if c.bits == Bits::Eight { 8 } else { 7 };
            let (s1, n) = byte_samples(v.id as u8, bits, c.parity);
            let (s2, _) = byte_samples(v.data.unwrap_or(0), bits, c.parity);
            let f = Frame::NEW.samples(s1, n).samples(s2, n);
            rows(
                f,
                Setup {
                    k: BYTE_IDLE_K,
                    framing: FRAMING_UART_PAIR,
                    period: bit_period(c.baud),
                    ch2: one_lane_ch2,
                    ..Setup::BASE
                },
            )
        }
        // 1-Wire, NEC and WS2812 come here only with decode off (`user::serial_trigger_ok`): the
        // trigger then runs as UART
        menu::Protocol::Uart
        | menu::Protocol::Modbus
        | menu::Protocol::OneWire
        | menu::Protocol::Nec
        | menu::Protocol::Ws2812 => {
            let c = menu::config(o, 0);
            byte(v.id as u8, if c.bits == Bits::Eight { 8 } else { 7 }, c.parity, c.baud)
        }
        // HYPOTHESIS: a DMX512 slot = a UART byte at 250 kbit/s, 8N1; a missed slot shows it wrong
        // (the 2nd stop bit is idle high)
        menu::Protocol::Dmx => byte(v.id as u8, 8, Parity::None, crate::decode::dmx::BAUD),
        menu::Protocol::Lin => {
            byte(protected_id(v.id as u8 & 0x3F), 8, Parity::None, menu::baud(o))
        }
        menu::Protocol::Can => {
            let period = bit_period(menu::can_bit_rate(o));
            rows(
                can_frame(v),
                Setup {
                    framing: FRAMING_CAN,
                    period,
                    rising: true,
                    ch2: one_lane_ch2,
                    ..Setup::BASE
                },
            )
        }
        menu::Protocol::I2c => {
            let mut f = Frame::NEW
                .msb(v.id, 7, true)
                .bit(v.rw == ReadWrite::Read, v.rw != ReadWrite::Either);
            if let Some(b) = v.data {
                f = f.bit(false, false).msb(u32::from(b), 8, true); // ACK, data MSB first
            }
            rows(f, Setup { mode: MODE_I2C, ch2: one_lane_ch2, ..Setup::BASE })
        }
        menu::Protocol::Spi => {
            let word = v.id as u8;
            let samples = u32::from(match menu::spi_order(o) {
                menu::SpiOrder::MsbFirst => word.reverse_bits(),
                menu::SpiOrder::LsbFirst => word,
            });
            let falling = menu::spi_edge(o) == menu::SpiEdge::Falling;
            rows(
                Frame::NEW.samples(samples, 8),
                Setup { mode: MODE_SPI, spi_falling: falling, ch2: one_lane_ch2, ..Setup::BASE },
            )
        }
    }
}

#[cfg(test)]
mod spi_pause;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode::menu::{BAUDS, CAN_RATES, DecodeItem, SpiEdge, SpiOrder};
    use crate::decode::patterns::{self as pat, MEANINGS, PATTERNS};

    fn opts(p: menu::Protocol) -> DecodeOptions {
        DecodeItem::Decode.put(menu::DEFAULT, 1 + p as u8)
    }

    /// Pattern bit N-1-j must equal level(start + j) and the mask covers all N samples.
    fn assert_slice(r: &SerialRows, p: &pat::Pattern, start: usize, what: &str) {
        let n = r.samples() as usize;
        assert_eq!(r.mask as u32, (1u32 << n) - 1, "{what}: mask");
        assert_eq!(r.pattern as u32 >> n, 0, "{what}: pattern high bits");
        for j in 0..n {
            assert_eq!(
                r.pattern >> (n - 1 - j) & 1 != 0,
                p.level(start + j),
                "{what}: sample {j} of {n}"
            );
        }
    }

    #[test]
    fn patterns_match_level_slice() {
        for (p, m) in PATTERNS.iter().zip(&MEANINGS) {
            match p.protocol {
                pat::Protocol::Uart => {
                    // default options = 9600 8N1; every byte of the stimulus, its start edge at
                    // start_bit + 10 k
                    let o = opts(menu::Protocol::Uart);
                    for (k, &b) in m.data.iter().enumerate() {
                        let r = serial_rows(o, u16::from(b));
                        assert_eq!(r.samples(), 10);
                        assert_slice(&r, p, m.start_bit as usize + 10 * k, "uart");
                        assert!(!r.rising);
                    }
                }
                pat::Protocol::Lin => {
                    // break 13 + delimiter 1 + sync byte 10 after the start_bit, then the PID byte
                    let r = serial_rows(opts(menu::Protocol::Lin), m.id);
                    assert_eq!(r.samples(), 10);
                    assert_slice(&r, p, m.start_bit as usize + 13 + 1 + 10, m.name);
                }
                // CAN rows are destuffed: the stuffed PATTERNS line is checked by the engine
                // vectors
                pat::Protocol::Can => {}
            }
        }
    }

    /// Modbus RTU bytes have 8 data bits, whatever the UART's Bits item holds (the word keeps it
    /// under Modbus).
    #[test]
    fn modbus_byte_has_eight_data_bits() {
        let uart7 = DecodeItem::Parity.put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), 1), 1);
        let r = serial_rows(menu::with_protocol(uart7, menu::Protocol::Modbus), 0xA7);
        let uart8 = DecodeItem::Bits.put(uart7, 0);
        assert_eq!(r.samples(), 11, "start, 8 data, parity, stop");
        assert_eq!(r, serial_rows(uart8, 0xA7));
    }

    #[test]
    fn every_menu_baud_rounds_under_a_quarter_bit() {
        let mut worst = 0.0f64;
        let mut check = |p: menu::Protocol, o: DecodeOptions, baud: u32| {
            let r = serial_rows(o, 0x55);
            let ideal = f64::from(CLOCK_HZ) / f64::from(baud);
            let err_bits = f64::from(r.samples()) * (f64::from(r.period) - ideal).abs() / ideal;
            assert!(err_bits < 0.25, "{p:?} {baud} baud: {err_bits} bit");
            assert!(r.period > 0 && (f64::from(r.period) - ideal).abs() <= 0.5);
            worst = worst.max(err_bits);
        };
        for (i, &baud) in BAUDS.iter().enumerate() {
            // UART and Modbus read the whole 16 entry list, LIN the first 8 (bit 14 = high Baud bit
            // only for the first two)
            for p in [menu::Protocol::Uart, menu::Protocol::Modbus] {
                check(p, DecodeItem::Baud.put(opts(p), i as u8), baud);
            }
            if i < 8 {
                check(
                    menu::Protocol::Lin,
                    DecodeItem::Baud.put(opts(menu::Protocol::Lin), i as u8),
                    baud,
                );
            }
        }
        for (i, &rate) in CAN_RATES.iter().enumerate() {
            check(
                menu::Protocol::Can,
                DecodeItem::Baud.put(opts(menu::Protocol::Can), i as u8),
                rate,
            );
        }
        assert!(worst < 0.25);
    }

    #[test]
    fn uart_parity_and_seven_bits() {
        // 0xA7 = 0b10100111 (5 ones): even parity bit 1, odd 0; sample order start, d0..d7, parity,
        // stop
        let o = DecodeItem::Parity.put(opts(menu::Protocol::Uart), 1);
        let r = serial_rows(o, 0xA7);
        assert_eq!((r.samples(), r.cfg), (11, 10 | 1 << 9));
        let samples = [0, 1, 1, 1, 0, 0, 1, 0, 1, 1, 1];
        let want = samples.iter().fold(0u64, |a, &b| a << 1 | b);
        assert_eq!(r.pattern, want);
        let r = serial_rows(DecodeItem::Parity.put(o, 2), 0xA7);
        assert_eq!(r.pattern, want & !(1 << 1));
        // 7 data bits: the high bit of the value is ignored
        let o = DecodeItem::Bits.put(opts(menu::Protocol::Uart), 1);
        let r = serial_rows(o, 0xA7);
        assert_eq!(r.samples(), 9);
        assert_eq!(r.pattern, serial_rows(o, 0x27).pattern);
    }

    #[test]
    fn i2c_spi_rows() {
        let r = serial_rows(opts(menu::Protocol::I2c), 0xA4);
        assert_eq!(
            (r.pattern, r.mask, r.cfg, r.period, r.rising, r.source_ch2),
            (0xA4, 0xFF, 7 | 1 << 6, 0, false, true)
        );
        let o = menu::with_lanes_swapped(opts(menu::Protocol::I2c), true);
        assert!(!serial_rows(o, 0xA4).source_ch2);
        // SPI: MSB first compares as the word, LSB first reversed; falling edge sets cfg[6]
        let s = opts(menu::Protocol::Spi);
        let r = serial_rows(s, 0xA4);
        assert_eq!((r.pattern, r.mask), (0xA4, 0xFF));
        assert_eq!(r.cfg, 7 | 2 << 6);
        assert_eq!(r.period, 0);
        let r = serial_rows(menu::with_spi_order(s, SpiOrder::LsbFirst), 0xA4);
        assert_eq!(r.pattern, 0x25);
        let r = serial_rows(menu::with_spi_edge(s, SpiEdge::Falling), 0xA4);
        assert_eq!(r.cfg, 7 | 2 << 6 | 1 << 8);
    }

    fn val(id: u32, ext: bool, data: Option<u8>, read: Option<bool>) -> SerialValue {
        let rw = match read {
            None => ReadWrite::Either,
            Some(false) => ReadWrite::Write,
            Some(true) => ReadWrite::Read,
        };
        SerialValue { id, ext, data, rw }
    }

    #[test]
    fn can_layouts() {
        let can = opts(menu::Protocol::Can);
        // std ID only: SOF + ID 11 + IDE compared (13 samples), RTR / r0 / DLC masked
        let r = trigger_rows(can, val(0x100, false, None, None));
        assert_eq!(
            (r.samples(), regs::ser_cfg::FRAMING.get(r.cfg), r.rising),
            (19, FRAMING_CAN, true)
        );
        assert_eq!(
            r.mask,
            0xFFF << 7 | 1 << 5,
            "SOF ID [18:7], RTR 6 masked, IDE 5, r0 DLC [4:0] masked"
        );
        // CAN_H: dominant (logical 0) = 1: SOF 1, ID 0x100 = 001 0000 0000 -> 110 1111 1111, IDE 0
        // -> 1
        assert_eq!(r.pattern, 1 << 18 | 0b110_1111_1111 << 7 | 1 << 5);
        // std + data: RTR compared (0 -> 1), N 27, data 0xA5 -> CAN_H 0x5A at [7:0]
        let r = trigger_rows(can, val(0x100, false, Some(0xA5), None));
        assert_eq!(
            (r.samples(), r.pattern & 0xFF, r.mask & 0xFF, r.mask >> 8 & 0x7F),
            (27, 0x5A, 0xFF, 0b110_0000)
        );
        // ext: N 33 / 47, the SRR IDE pair compared as recessive (CAN_H 0)
        let r = trigger_rows(can, val(0x1FFF_FFFF, true, None, None));
        assert_eq!(
            (r.samples(), r.mask, r.pattern),
            (33, (1 << 33) - 2, 1 << 32),
            "RTR masked; only the SOF dominant"
        );
        // ext + data: RTR (bit 14) compared, r1 r0 DLC [13:8] masked; all logical 0 but SRR IDE
        // (bits 34 33)
        let r = trigger_rows(can, val(0, true, Some(0x00), None));
        assert_eq!((r.samples(), r.mask >> 8 & 0x7F, r.pattern), (47, 0x40, r.mask & !(3 << 33)));
    }

    /// Every row set the menus can write is one of the combinations of the module header, and no
    /// bit period is shorter than the engine takes.
    #[test]
    fn written_combinations() {
        use menu::Protocol as P;
        let mut seen = std::collections::BTreeSet::new();
        for p in P::ALL {
            for code in 0..2 * 3 * 16u32 {
                let (bits, parity, baud) =
                    ((code & 1) as u8, (code / 2 % 3) as u8, (code / 6) as u8);
                if !matches!(p, P::Uart | P::Modbus) && baud > 7 {
                    continue;
                }
                let o = DecodeItem::Baud
                    .put(DecodeItem::Parity.put(DecodeItem::Bits.put(opts(p), bits), parity), baud);
                for o in [
                    o,
                    menu::with_lanes_swapped(o, true),
                    menu::with_spi_order(o, SpiOrder::LsbFirst),
                    menu::with_spi_edge(o, SpiEdge::Falling),
                ] {
                    for (id, ext) in
                        [(0u32, false), (0x52, false), (0x7FF, false), (0x1FFF_FFFF, true)]
                    {
                        for data in [None, Some(0xA5u8)] {
                            let r = trigger_rows(o, val(id, ext, data, None));
                            let (n, mode, k) = (
                                r.samples(),
                                regs::ser_cfg::MODE.get(r.cfg),
                                regs::ser_cfg::IDLE.get(r.cfg),
                            );
                            let framing = regs::ser_cfg::FRAMING.get(r.cfg);
                            assert!(n == 64 || r.mask >> n == 0, "{p:?}: mask above N");
                            match (mode, framing) {
                                (MODE_ASYNC, FRAMING_PLAIN) => {
                                    assert!((9..=11).contains(&n) && k == 1 && !r.rising);
                                }
                                (MODE_ASYNC, FRAMING_CAN) => assert!(
                                    p == P::Can && [19, 27, 33, 47].contains(&n) && r.rising
                                ),
                                (MODE_ASYNC, FRAMING_UART_PAIR) => assert!(
                                    p == P::Uart
                                        && [18, 20, 22].contains(&n)
                                        && k == 1
                                        && !r.rising
                                ),
                                (MODE_I2C, FRAMING_PLAIN) => {
                                    assert!([8, 17].contains(&n) && r.period == 0);
                                }
                                (MODE_SPI, FRAMING_PLAIN) => {
                                    assert!(n == 8 && k == 0 && r.period == 0);
                                }
                                _ => panic!("{p:?}: mode {mode} framing {framing}"),
                            }
                            assert!(
                                mode != MODE_ASYNC || r.period >= MIN_PERIOD,
                                "{p:?}: period {}",
                                r.period
                            );
                            seen.insert((mode, framing));
                        }
                    }
                }
            }
        }
        assert_eq!(seen.len(), 5);
    }

    #[test]
    fn uart_pair_i2c_layouts() {
        // UART byte 1 + byte 2: N = 2 F, the two one-byte frames back to back
        for (bits, parity, f) in [(1u8, 0u8, 9u32), (0, 0, 10), (0, 1, 11)] {
            let o = DecodeItem::Parity
                .put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), bits), parity);
            let r = trigger_rows(o, val(0xA7, false, Some(0x3C), None));
            let (b1, b2) = (serial_rows(o, 0xA7), serial_rows(o, 0x3C));
            assert_eq!(r.samples(), 2 * f);
            assert_eq!((r.pattern, r.mask), (b1.pattern << f | b2.pattern, (1 << (2 * f)) - 1));
            assert_eq!(
                (regs::ser_cfg::FRAMING.get(r.cfg), regs::ser_cfg::IDLE.get(r.cfg)),
                (FRAMING_UART_PAIR, 1)
            );
            // without byte 2: the one-frame rows
            let one = trigger_rows(o, val(0xA7, false, None, None));
            assert_eq!(one, b1);
        }
        let i2c = opts(menu::Protocol::I2c);
        // address 0x52 + R/W: compared when chosen, masked otherwise; `serial_rows` takes the whole
        // address byte
        assert_eq!(trigger_rows(i2c, val(0x52, false, None, Some(false))), serial_rows(i2c, 0xA4));
        let r = trigger_rows(i2c, val(0x52, false, None, None));
        assert_eq!((r.samples(), r.pattern, r.mask), (8, 0xA4, 0xFE));
        // + data: ACK masked, N 17
        let r = trigger_rows(i2c, val(0x52, false, Some(0x5C), Some(true)));
        assert_eq!((r.samples(), r.pattern, r.mask), (17, 0xA5 << 9 | 0x5C, 0x1FEFF));
        // SPI: the one-frame rows, the data byte is not compared
        let spi = opts(menu::Protocol::Spi);
        assert_eq!(trigger_rows(spi, val(0xA4, false, Some(1), None)), serial_rows(spi, 0xA4));
    }

    /// The stimulus of one vector case: one-lane bit levels (one per bit cell, idle = the first
    /// level), played at T x (1 -+ err / 1000) clocks per bit in DUAL and SINGLE; or I2C (SDA, SCL)
    /// per beat, DUAL only (SDA = lane a = the source, SCL = lane b, the clock channel).
    enum Stim {
        Line(Vec<bool>, i64),
        I2c(Vec<(bool, bool)>),
    }

    const T: usize = 20;
    const LEAD: usize = 200;
    const TAIL: usize = 60;

    /// The expected engine hits of a one-lane vector, a sample-level scan of the rules of the
    /// module header (no counter model): a start = an edge in the slope direction in a beat with no
    /// frame running (before this beat) and the line unchanged for more than (T >> 1) + (K - 1) T
    /// beats (K bit cells seen at their centres; the vector start counts as a change); samples at
    /// start + (T >> 1) + i T (the state after that beat). CAN: after 5 equal samples the next one
    /// is a stuff bit, skipped; a stuff bit equal to the run drops the frame; every start edge
    /// restarts the grid at T >> 1. UART pair: after each byte of N / 2 samples the frame waits for
    /// the next edge in the slope direction (no idle check), which restarts the grid. Hit at the
    /// N-th sample iff the masked samples equal the pattern; the frame ends there, a UART pair goes
    /// on and compares the latest N samples at every byte end.
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    fn async_hits(r: &SerialRows, slots: &[Vec<bool>], idle0: bool) -> Vec<usize> {
        let (n, h) = (r.samples() as usize, T >> 1);
        let framing = regs::ser_cfg::FRAMING.get(r.cfg);
        let (destuff, resync, slide) =
            (framing == FRAMING_CAN, framing == FRAMING_CAN, framing == FRAMING_UART_PAIR);
        let seg = if slide { n / 2 } else { 0 };
        let k = if destuff { 6 } else { regs::ser_cfg::IDLE.get(r.cfg) as usize };
        let (mut prev, mut lc, mut hits) = (idle0, 0usize, Vec::new());
        let (mut busy, mut paused, mut next, mut nb, mut sh) = (false, false, 0usize, 0usize, 0u64);
        let (mut run_bit, mut run, mut stuff_next, mut seg_left) = (false, 0u32, false, 0usize);
        for c in 0..slots.len() {
            let (mut edge, mut chg, mut st) = (false, false, prev);
            for &x in &slots[c] {
                edge |= x != st && x == r.rising;
                chg |= x != st;
                st = x;
            }
            let (was_busy, was_paused) = (busy, paused);
            if busy && !paused && c == next {
                next += T;
                if stuff_next {
                    busy = st != run_bit; // a 6th equal sample: stuff error
                    (run_bit, run) = (st, 1);
                } else {
                    sh = sh << 1 | u64::from(st);
                    nb += 1;
                    run = if st == run_bit && run > 0 { run + 1 } else { 1 };
                    run_bit = st;
                    if nb == n {
                        if (sh ^ r.pattern) & r.mask == 0 {
                            hits.push(c);
                        }
                        if slide {
                            nb = n - seg; // the next compare follows `seg` samples later
                        } else {
                            busy = false;
                        }
                    }
                    if busy && seg > 0 {
                        seg_left -= 1;
                        paused = seg_left == 0;
                    }
                }
                stuff_next = destuff && run == 5;
            } else if busy && paused && edge {
                (paused, next, seg_left) = (false, c + h, seg);
            }
            if resync && was_busy && !was_paused && busy && edge {
                // resync: a slope-direction edge restarts the bit grid (the edge adds / drops no
                // sample)
                next = c + h;
            }
            let idle_ok = k == 0 || c > lc + h + (k - 1) * T;
            if !was_busy && edge && idle_ok {
                (busy, paused, next, nb, sh) = (true, false, c + h, 0, 0);
                (run, stuff_next, seg_left) = (0, false, seg);
            }
            if chg {
                lc = c;
            }
            prev = st;
        }
        hits
    }

    /// I2C hits: start = SDA falls while SCL stays high (any time, restarts the frame); a sample at
    /// each SCL rising beat of a running frame; hit at the N-th iff the masked samples equal the
    /// pattern.
    fn i2c_hits(r: &SerialRows, beats: &[(bool, bool)]) -> Vec<usize> {
        let n = r.samples() as usize;
        let (mut q, mut busy, mut nb, mut sh, mut hits) =
            (beats[0], false, 0usize, 0u64, Vec::new());
        for (c, &(d, cl)) in beats.iter().enumerate() {
            if busy && cl && !q.1 {
                sh = sh << 1 | u64::from(d);
                nb += 1;
                if nb == n {
                    busy = false;
                    if (sh ^ r.pattern) & r.mask == 0 {
                        hits.push(c);
                    }
                }
            }
            if q.0 && !d && q.1 && cl {
                (busy, nb, sh) = (true, 0, 0);
            }
            q = (d, cl);
        }
        hits
    }

    /// I2C beats: idle, START, each bit (SDA set while SCL low, SCL high 6 beats), STOP, idle.
    fn i2c_beats(bits: &[bool]) -> Vec<(bool, bool)> {
        let mut p = vec![(true, true); 40];
        p.extend([(false, true); 6].iter().chain([(false, false); 3].iter()));
        for &b in bits {
            p.extend(
                [(b, false); 3].iter().chain([(b, true); 6].iter()).chain([(b, false); 3].iter()),
            );
        }
        p.extend(
            [(false, false); 6]
                .iter()
                .chain([(false, true); 6].iter())
                .chain([(true, true); 40].iter()),
        );
        p
    }

    fn msb(x: u32, n: usize) -> impl Iterator<Item = bool> {
        (0..n).rev().map(move |i| x >> i & 1 != 0)
    }

    /// A CAN frame's logical bits stuffed (after 5 equal line bits the opposite one) as CAN_H
    /// levels (dominant = high), 10 recessive (low) cells before and 14 after: the const builder of
    /// the pattern table (`pat::stuff_line`).
    fn can_line(logical: &[bool]) -> Vec<bool> {
        let mut bits = pat::Bits::new();
        for &b in logical {
            bits = bits.push(b);
        }
        let (line, _) = pat::stuff_line(pat::Bits::new().repeat(false, 10), &bits, bits.n);
        let line = line.repeat(false, 14);
        (0..line.n).map(|i| line.get(i)).collect()
    }

    /// One vector case: label, the rows under test, the stimulus, whether the engine must hit.
    type Case = (String, SerialRows, Stim, bool);

    /// The bit levels of a PATTERNS line, one per bit cell.
    fn line_of(p: &pat::Pattern) -> Vec<bool> {
        (0..p.nbits as usize).map(|i| p.level(i)).collect()
    }

    /// The one-byte cases of `serial_rows`: UART each test byte + 0x5A, LIN ID 0x2A + 0x2B, on the
    /// PATTERNS lines at 20 x (1 -+ 2 %) clocks per bit.
    fn uart_lin_cases() -> Vec<Case> {
        let mut cases = Vec::new();
        for (p, m) in PATTERNS.iter().zip(&MEANINGS) {
            match p.protocol {
                pat::Protocol::Uart => {
                    let o = opts(menu::Protocol::Uart);
                    for &b in m.data.iter().chain([0x5Au8].iter()) {
                        cases.push((
                            format!("uart_{b:02x}"),
                            serial_rows(o, u16::from(b)),
                            Stim::Line(line_of(p), 20),
                            b != 0x5A,
                        ));
                    }
                }
                pat::Protocol::Lin if m.checksum_ok => {
                    for id in [u16::from(pat::LIN_ID), u16::from(pat::LIN_ID) + 1] {
                        cases.push((
                            format!("lin_{id:02x}"),
                            serial_rows(opts(menu::Protocol::Lin), id),
                            Stim::Line(line_of(p), 20),
                            id == m.id,
                        ));
                    }
                }
                _ => {}
            }
        }
        cases
    }

    /// CAN standard ID / standard + data byte on the PATTERNS frame at -+ 3 %.
    fn can_std_cases() -> Vec<Case> {
        let can_p = PATTERNS
            .iter()
            .zip(&MEANINGS)
            .find(|(p, m)| matches!(p.protocol, pat::Protocol::Can) && m.crc_ok)
            .unwrap()
            .0;
        let can = opts(menu::Protocol::Can);
        let (id, d0) = (u32::from(pat::CAN_ID), pat::CAN_DATA[0]);
        [
            ("can11_100", val(id, false, None, None), true),
            ("can11_101", val(id + 1, false, None, None), false),
            ("can11d_100_a5", val(id, false, Some(d0), None), true),
            ("can11d_100_a4", val(id, false, Some(d0 ^ 1), None), false),
        ]
        .into_iter()
        .map(|(lab, v, good)| {
            (lab.to_string(), trigger_rows(can, v), Stim::Line(line_of(can_p), 30), good)
        })
        .collect()
    }

    /// CAN extended ID / extended + data byte on a stuffed frame of its own, and a standard ID on
    /// that extended frame (IDE compared: no hit), at -+ 3 %.
    fn can_ext_cases() -> Vec<Case> {
        // extended data frame, DLC 1, data 0x5A, 15 stand-in CRC bits (not compared);
        // ID-A 0x3E0 has runs of 5
        let ext: u32 = 0x0F83_E0F5;
        let logical: Vec<bool> = [false]
            .into_iter()
            .chain(msb(ext >> 18, 11))
            .chain([true, true])
            .chain(msb(ext, 18))
            .chain([false; 3])
            .chain(msb(1, 4))
            .chain(msb(0x5A, 8))
            .chain(msb(0x1234, 15))
            .collect();
        let line = can_line(&logical);
        assert!(line.len() > logical.len() + 24, "stuff bits in the ext frame");
        let can = opts(menu::Protocol::Can);
        [
            ("can29_0f83e0f5", val(ext, true, None, None), true),
            ("can29_0f83e0b5", val(ext ^ 0x40, true, None, None), false),
            ("can29d_0f83e0f5_5a", val(ext, true, Some(0x5A), None), true),
            ("can29d_0f83e0f5_5b", val(ext, true, Some(0x5B), None), false),
            ("can11_3e0_on_ext", val(ext >> 18, false, None, None), false),
        ]
        .into_iter()
        .map(|(lab, v, good)| {
            (lab.to_string(), trigger_rows(can, v), Stim::Line(line.clone(), 30), good)
        })
        .collect()
    }

    /// UART byte 1 + byte 2 at 7N1 / 8N1 / 8E1 across a 3-bit gap (-+ 2 %, K = 1), byte 2 wrong
    /// and the pair of bytes 2 + 3 (a hit: the engine compares every byte with the one before it).
    fn uart_pair_cases() -> Vec<Case> {
        let mut cases = Vec::new();
        for (bits, parity, tag) in [(1u8, 0u8, "7n1"), (0, 0, "8n1"), (0, 1, "8e1")] {
            let o = DecodeItem::Parity
                .put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), bits), parity);
            let c = menu::config(o, 0);
            let nbits = if c.bits == Bits::Eight { 8 } else { 7 };
            let mut line = vec![true; 12];
            for (i, b) in [0xA7u8, 0x3C, 0xE1].into_iter().enumerate() {
                if i == 1 {
                    line.extend([true; 3]);
                }
                let (s, n) = byte_samples(b, nbits, c.parity);
                line.extend((0..n).map(|j| s >> j & 1 != 0));
            }
            line.extend([true; 12]);
            for (lab, b1, b2, good) in [
                ("a7_3c", 0xA7, 0x3C, true),
                ("a7_2c", 0xA7, 0x2C, false),
                ("3c_e1", 0x3C, 0xE1, true),
            ] {
                cases.push((
                    format!("uart2_{tag}_{lab}"),
                    trigger_rows(o, val(b1, false, Some(b2), None)),
                    Stim::Line(line.clone(), 20),
                    good,
                ));
            }
        }
        cases
    }

    /// I2C address + R/W + data with R/W compared / masked, wrong data, wrong R/W, address only.
    fn i2c_cases() -> Vec<Case> {
        let i2c = opts(menu::Protocol::I2c);
        let frame = |rw: bool| {
            i2c_beats(
                &msb(0x52, 7)
                    .chain([rw, false])
                    .chain(msb(0x5C, 8))
                    .chain([true])
                    .collect::<Vec<_>>(),
            )
        };
        [
            ("i2c2_52w_5c", val(0x52, false, Some(0x5C), Some(false)), false, true),
            ("i2c2_52w_5d", val(0x52, false, Some(0x5D), Some(false)), false, false),
            ("i2c2_53w_5c", val(0x53, false, Some(0x5C), Some(false)), false, false),
            ("i2c2_52r_5c_on_w", val(0x52, false, Some(0x5C), Some(true)), false, false),
            ("i2c2_52x_5c_on_w", val(0x52, false, Some(0x5C), None), false, true),
            ("i2c2_52x_5c_on_r", val(0x52, false, Some(0x5C), None), true, true),
            ("i2c2_52x_on_r", val(0x52, false, None, None), true, true),
        ]
        .into_iter()
        .map(|(lab, v, read, good)| {
            (lab.to_string(), trigger_rows(i2c, v), Stim::I2c(frame(read)), good)
        })
        .collect()
    }

    /// The file's header: its writer, reader and the line formats.
    const VECTOR_HEADER: &str = "# serial trigger (type 6) vectors, written by mcu/scope-core/src/serial_rows.rs serial_trigger_vectors;\n\
         # read by fpga/verify/trigger/ref_model.py. V label single T slope(1 = falling) pattern mask cfg\n\
         # (pattern / mask 64 bit, cfg = row 0x48); R la lb count = count clock entries (DUAL: lane\n\
         # a = source, lane b = the I2C clock; SINGLE: la = first, lb = second sample); H beat = expected engine hit\n\
         # (vector-relative beat of the last sample; the event follows 5 clocks later with trig.idx = beat + 2)\n";

    /// One vector of the file: its V line, the R runs of equal clock entries, the H hits.
    fn emit_vector(
        out: &mut String,
        (label, single, t): (String, bool, usize),
        r: &SerialRows,
        pairs: Vec<(i32, i32)>,
        hits: Vec<usize>,
    ) {
        *out += &format!(
            "V {label} {} {t} {} {:#06x} {:#06x} {:#06x}",
            u8::from(single),
            u8::from(!r.rising),
            r.pattern,
            r.mask,
            r.cfg
        );
        *out += "\n";
        let mut c = 0;
        while c < pairs.len() {
            let mut e = c;
            while e < pairs.len() && pairs[e] == pairs[c] {
                e += 1;
            }
            *out += &format!("R {} {} {}\n", pairs[c].0, pairs[c].1, e - c);
            c = e;
        }
        for b in hits {
            *out += &format!("H {b}\n");
        }
    }

    /// A lane level in the file: +-100.
    fn lane_level(b: bool) -> i32 {
        if b { 100 } else { -100 }
    }

    /// The vectors of one `Stim::Line` case: DUAL and SINGLE, each at both clock errors.
    fn line_vectors(
        out: &mut String,
        (label, r, good): (&str, &SerialRows, bool),
        line: &[bool],
        e: i64,
    ) {
        for single in [false, true] {
            for err in [-e, e] {
                // tenths of a clock per bit
                let pact = (T as i64 * 10 * (1000 + err) / 1000) as usize;
                let nclk = LEAD + (line.len() * pact).div_ceil(10) + TAIL;
                let level =
                    |u: usize| line[(u.saturating_sub(LEAD * 10) / pact).min(line.len() - 1)];
                let slots: Vec<Vec<bool>> = (0..nclk)
                    .map(|c| {
                        if single {
                            vec![level(c * 10), level(c * 10 + 5)]
                        } else {
                            vec![level(c * 10)]
                        }
                    })
                    .collect();
                let hits = async_hits(r, &slots, line[0]);
                assert_eq!(
                    !hits.is_empty(),
                    good,
                    "{label} single {single} err {err}: hits {hits:?}"
                );
                let pairs = slots
                    .iter()
                    .map(|s| {
                        if single {
                            (lane_level(s[0]), lane_level(s[1]))
                        } else {
                            (lane_level(s[0]), 0)
                        }
                    })
                    .collect();
                let tag = format!(
                    "{label}_{}_{}",
                    if single { "s" } else { "d" },
                    if err < 0 { "fast" } else { "slow" }
                );
                emit_vector(out, (tag, single, T), r, pairs, hits);
            }
        }
    }

    /// The type 6 stimulus of the FPGA trigger reference testbench (which reads the file,
    /// replays it on its counter-exact engine model and the RTL, and requires these hits). The
    /// cases are those of `uart_lin_cases`, `can_std_cases`, `can_ext_cases`, `uart_pair_cases`
    /// and `i2c_cases`; DUAL (1 sample / clock, lane a) and SINGLE (2 samples / clock, lanes a b)
    /// for the one-lane cases; levels +-100. Expected hits from `async_hits` / `i2c_hits`.
    /// Writes testdata/trigger_serial.txt when its content changed.
    #[test]
    fn serial_trigger_vectors() {
        let mut cases = uart_lin_cases();
        cases.extend(can_std_cases());
        cases.extend(can_ext_cases());
        cases.extend(uart_pair_cases());
        cases.extend(i2c_cases());
        assert_eq!(cases.len(), 7 + 9 + 9 + 7);
        let mut out = String::from(VECTOR_HEADER);
        for (label, r, stim, good) in cases.iter() {
            match stim {
                Stim::Line(line, e) => line_vectors(&mut out, (label, r, *good), line, *e),
                Stim::I2c(beats) => {
                    let hits = i2c_hits(r, beats);
                    assert_eq!(!hits.is_empty(), *good, "{label}: hits {hits:?}");
                    let pairs = beats.iter().map(|&(d, c)| (lane_level(d), lane_level(c)));
                    emit_vector(
                        &mut out,
                        (format!("{label}_d"), false, 4),
                        r,
                        pairs.collect(),
                        hits,
                    );
                }
            }
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/trigger_serial.txt");
        if std::env::var_os("TRIGGER_SERIAL_WRITE").is_some() {
            std::fs::write(path, &out).expect("testdata/trigger_serial.txt");
        } else {
            let tracked = std::fs::read_to_string(path).unwrap_or_default();
            assert!(
                tracked == out,
                "testdata/trigger_serial.txt differs from the computed vectors: TRIGGER_SERIAL_WRITE=1 rewrites"
            );
        }
    }
}
