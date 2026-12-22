//! The serial-trigger row values of a decode setup: from the decode options (`decode_menu::DecodeOptions`)
//! and the value to trigger on (`SerialValue`), the numbers the FPGA's serial trigger (type 6) is programmed with:
//! pattern, mask, cfg, cfg2, bit period and slope. Pure table work on `decode_menu` + the `decode_patterns` const fns;
//! no bus access (the writes are the trigger setup's).
//!
//! Row layout (the rows are in regmap_v3 and generated into `regs`): 0x40 `ser_pattern` (pattern bits [15:0]), 0x44
//! `ser_mask` ([15:0]), 0x48 `ser_cfg` ([3:0] N - 1 low bits, [5:4] mode 0 async / 1 I2C / 2 SPI, [6] SPI clock edge
//! (1 = falling), [10:7] idle count K), `trig_time` (0x39 / 0x3A) = the bit period in 8 ns clocks, 0x3F [2:0] = 6 =
//! serial. Engine v2 (caps [3] trig_serial2, docs/33 'Engine v2'): 0x4B `ser_cfg2` ([1:0] N - 1 high bits, [2] destuff,
//! [8:3] seg, [9] resync, [10] slide), 0x41-0x43 pattern bits [63:16], 0x45-0x47 mask bits [63:16]; N = 1 .. 64; `ser_cfg2` = 0 = v1.
//!
//! Bit order: the samples are taken in time order after the start edge; the first sample lands at pattern bit
//! N - 1, the last at bit 0 (so an MSB-first byte compares as the byte itself). Unused high bits and masked bits:
//! pattern 0, mask 0.
//!
//! What is compared, per protocol (the samples start AT the start edge, so sample 0 is the start bit / SOF / the first
//! address bit):
//! - UART: start bit, 7 or 8 data bits LSB first, the parity bit when set, one stop bit (frame F = 9 .. 11), slope
//!   falling; `id` = the data byte (7-bit: the low 7 bits). K = 1 (the stop bit). v2 with `data` (byte 2): byte 1
//!   frame + byte 2 frame (N = 2 F), seg = F (the engine pauses after byte 1 until byte 2's start edge, any gap).
//!   DECISION F4-UART-PAIR-ANCHOR (ni11, review ni11-serial D9): the pair rows are K = 1, slide = 1
//!   (0x4B [10]): the engine compares every F-sample window after the first, so a byte pair matches anywhere in the
//!   data, also across a gap, and also inside a back-to-back burst (bytes are framed from the first idle gap). No
//!   Anchor item, Setting or SCPI exists. `serial_rows_for` (simulation lists) keeps K = F, slide 0: the pair matches
//!   only after one frame time of idle (no data run inside back-to-back frames lasts F - 1 bit cells).
//!   DECISION F4-UART-SINGLE (kept, review F4-MCU-A, f4-mcu-b D11): without byte 2 (Byte 2 Off, I2C Data Off) the
//!   rows stay the one-frame ones (v1 layout, 0x4B = 0), not a frame with byte 2 masked: that would pair bytes too (a
//!   lone byte holds the engine paused until the next byte) and hit one frame late (host test `v2_uart_i2c_layouts`).
//! - LIN: the protected-ID byte (start, 8 bits LSB first, stop; N = 10), `id` = the 6-bit ID, parity bits added.
//!   The break / sync are not compared (13 + 1 + 10 samples would not fit 16 bits): any byte equal to the PID after an
//!   idle bit also matches. Always 8 bits no parity (the LIN frame), whatever the UART Bits / Parity items say.
//! - CAN (only with engine v2 = caps [3]; an image without it refuses the protocol: `serial_rows_for` is None, the
//!   Serial mode is stored as Edge, SCPI -241): CAN_H levels (dominant = high), slope rising, K = 6 (more than the 5
//!   recessive bits stuffing allows inside a frame); `id` = the standard or extended ID. The frame is compared with
//!   destuff = 1, the samples are the logical bits: standard SOF, ID 11, RTR, IDE = 0, r0, DLC 4 (N = 19),
//!   + data byte 1 (N = 27); extended SOF, ID 11 (`id` [28:18]), SRR = 1, IDE = 1, ID 18 ([17:0]), RTR (N = 33),
//!   + r1, r0, DLC 4, data byte 1 (N = 47). r0 / r1 / DLC are masked; RTR is masked without a data byte and compared
//!   as 0 (data frame) with one. Also resync = 1 (`ser_cfg2` [9]): each
//!   recessive-to-dominant edge restarts the bit grid, so the clock error is checked at +-3 % (about 5 % ideal); without
//!   it the grid restarts only at the SOF and the bit-period error times the raw sample count (stuff bits included, up
//!   to ~56) must stay under half a bit (about 0.9 % for an extended frame + data).
//! - I2C: the 7-bit address MSB first, the R/W bit (compared only when `rw` is set) at the clock rising edges (N = 8);
//!   v2 with `data`: + ACK (masked) + data byte MSB first (N = 17). Start = SDA falls while SCL high (slope falling);
//!   mode 1, no period, no K. The ACK of the address alone is never compared.
//! - SPI: one 8 bit word on the data lane at the clock edge of the SPI Edge item, in the SPI Order item's order; start
//!   = the first clock edge after the clock rested K x period (K = 8 x 1 us here: the menu has no SPI rate, the rest
//!   time is a fixed word-gap guess, DECISION for review). Mode 2.
//! - DMX, Modbus, 1-Wire, NEC: the UART byte rows; `data` / `ext` / `rw` are ignored there and for LIN / SPI.
//!
//! `source_ch2` is the channel the trigger source is set to: the decode input for the one-lane protocols, the DATA lane
//! for I2C / SPI (CH2 unless the lanes are swapped; the other channel is the clock).
use crate::decode_menu::{self as menu, DecodeOptions};
use crate::decode_patterns::lin_pid;
use crate::decode_uart::{Bits, Parity};

// The rows 0x40 / 0x44 / 0x48 are the generated `regs::SER_PATTERN` / `SER_MASK` / `SER_CFG` (regmap_v3, docs/46).
/// `trig_type` value of the serial trigger (reg 0x3F [2:0]).
pub const TRIG_TYPE_SERIAL: u8 = 6;
/// The FPGA clock the bit period is counted in (8 ns).
pub const CLOCK_HZ: u32 = 125_000_000;
/// `ser_cfg` [5:4].
pub const MODE_ASYNC: u16 = 0;
pub const MODE_I2C: u16 = 1;
pub const MODE_SPI: u16 = 2;
/// SPI: the clock-rest unit (1 us in clocks) and the idle count K the rest has to last.
const SPI_REST_UNIT: u32 = CLOCK_HZ / 1_000_000;
const SPI_REST_K: u16 = 8;
const CAN_IDLE_K: u16 = 6;
const BYTE_IDLE_K: u16 = 1;
/// Row `ser_cfg2` [9] `resync`: each data edge in the slope direction restarts the bit grid (CAN, +-3 % checked).
const CFG2_RESYNC: u16 = 1 << 9;
/// Row `ser_cfg2` [10] `slide` (mode 0, seg != 0, destuff 0): after the first N samples every further `seg`
/// samples compares the latest N (the UART byte pair at any position in the data).
const CFG2_SLIDE: u16 = 1 << 10;

/// The value a serial trigger matches (where it is kept is the trigger menu's; the builders only read it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SerialValue {
    /// CAN: the identifier (11 bits, 29 with `ext`); I2C: the 7-bit address; LIN: the ID 0..63; UART, DMX, Modbus,
    /// 1-Wire, NEC: the (first) byte; SPI: the word. Extra high bits are ignored.
    pub id: u32,
    /// CAN: `id` is a 29-bit extended identifier (engine v2 only).
    pub ext: bool,
    /// CAN: data byte 1; UART: byte 2; I2C: the first data byte (engine v2 only). None = not compared.
    pub data: Option<u8>,
    /// I2C: the R/W bit (true = read); None = either.
    pub rw: Option<bool>,
}

/// The programmed values of one serial trigger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SerialRows {
    /// 0x40 = [15:0], 0x41-0x43 = [63:16].
    pub pattern: u64,
    /// 0x44 = [15:0], 0x45-0x47 = [63:16].
    pub mask: u64,
    /// 0x48.
    pub cfg: u16,
    /// 0x4B (0 = the v1 engine).
    pub cfg2: u16,
    /// Built for an engine v2 image (caps [3]): the writer also writes 0x4B and 0x41-0x43 / 0x45-0x47 (zeros for a v1 layout), so no
    /// stale v2 row survives a change back to a short frame.
    pub v2: bool,
    /// trig_time (0x39 / 0x3A): the bit period in 8 ns clocks (async), the SPI clock-rest unit, 0 for I2C.
    pub period: u32,
    /// trig_slope: the start edge is rising (CAN) or falling (everything else).
    pub rising: bool,
    /// The trigger source is CH2.
    pub source_ch2: bool,
}

impl SerialRows {
    /// Number of samples N = Cat(cfg[3:0], cfg2[1:0]) + 1.
    pub const fn samples(&self) -> u32 {
        (regs::ser_cfg::N_MINUS_1.get(self.cfg) | regs::ser_cfg2::N_MINUS_1_HI.get(self.cfg2) << 4) as u32 + 1
    }
}

/// The bit period of `baud` in 8 ns clocks, rounded to nearest.
pub const fn bit_period(baud: u32) -> u32 {
    (CLOCK_HZ + baud / 2) / baud
}

/// A frame of samples in time order: bit j of `s` = level of sample j, bit j of `care` = sample j compared.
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
        Frame { s: self.s | (s as u64) << self.n, care: self.care | ((1u64 << n) - 1) << self.n, n: self.n + n }
    }
}

/// The rows of frame `f`: sample j at pattern / mask bit n - 1 - j; masked samples pattern 0.
#[allow(clippy::too_many_arguments)]
const fn rows(f: Frame, mode: u16, spi_falling: bool, k: u16, destuff: bool, seg: u32, x: u16, period: u32, rising: bool, ch2: bool, v2: bool) -> SerialRows {
    let nm1 = (f.n - 1) as u16;
    let back = 64 - f.n;
    SerialRows {
        pattern: (f.s & f.care).reverse_bits() >> back,
        mask: f.care.reverse_bits() >> back,
        cfg: regs::ser_cfg::pack(nm1, mode, spi_falling as u16, k),
        cfg2: regs::ser_cfg2::pack(nm1 >> 4, destuff as u16, seg as u16, 0, 0) | x,
        v2,
        period,
        rising,
        source_ch2: ch2,
    }
}

/// A byte frame (start 0, `bits` data bits LSB first, optional parity bit, stop 1) as samples (bit j = sample j), and N.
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

/// CAN v2 logical frame (module doc), as CAN_H levels (dominant = high = logical 0).
const fn can_frame(v: SerialValue) -> Frame {
    let d = v.data.is_some();
    let mut f = Frame::NEW.bit(false, true); // SOF
    if v.ext {
        f = f.msb(v.id >> 18, 11, true).bit(true, true).bit(true, true).msb(v.id, 18, true).bit(false, d);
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

/// The rows of the decode setup `o` triggering on `v` for an image with (`v2`) or without engine v2; None when the
/// value needs v2 and the image has none (every CAN value, UART byte 2, I2C data byte). Without resync and slide
/// (`ser_cfg2` [9], [10] = 0), which the trigger writes (`trigger_rows`).
#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
pub fn serial_rows_for(o: DecodeOptions, v: SerialValue, v2: bool) -> Option<SerialRows> {
    let p = menu::protocol(o);
    let needs_v2 = match p {
        menu::Protocol::Can => true,
        menu::Protocol::Uart | menu::Protocol::I2c => v.data.is_some(),
        _ => false,
    };
    if needs_v2 && !v2 {
        return None;
    }
    Some(build(o, v, v2, false))
}

/// The rows the trigger writes for `v` (engine v2: `serial_rows_for` with resync / slide; on an image without engine v2 the v2-only parts, CAN
/// extended ID and data byte, are dropped: the menu coerces them to Std / Off there already). CAN always uses the
/// destuffed layout (cfg2 destuff = 1); without engine v2 the Serial mode on CAN is refused upstream
/// (`UserSettings::serial_allowed`), so these rows are never written there. UART without byte 2 and I2C without a
/// data byte keep the one-frame rows (F4-UART-SINGLE, module doc).
pub fn trigger_rows(o: DecodeOptions, v: SerialValue, v2: bool) -> SerialRows {
    let v = if v2 { v } else { SerialValue { ext: false, data: None, ..v } };
    build(o, v, v2, v2)
}

/// The one-frame rows of the decode setup `o` triggering on `value` (UART: the data byte, LIN: the ID 0..63, CAN: the
/// standard ID (the destuffed layout, `v2` false: the engine v2 write is the caller's), I2C: the address byte (address << 1 | R/W), SPI: the data word; extra high bits are ignored).
pub fn serial_rows(o: DecodeOptions, value: u16) -> SerialRows {
    let i2c = menu::protocol(o) == menu::Protocol::I2c;
    let v = SerialValue {
        id: if i2c { value as u32 >> 1 & 0x7F } else { value as u32 },
        rw: if i2c { Some(value & 1 != 0) } else { None },
        ext: false,
        data: None,
    };
    build(o, v, false, false)
}

/// The channel the serial trigger engine reads (`SerialRows::source_ch2`, true = CH2): the decode input for the one-lane
/// protocols, the DATA lane for I2C / SPI (CH2 unless the lanes are swapped). The one home of the choice: `build` and
/// `Setup::trig_channel` (the trigger level refers to this channel, not to the edge Source item).
pub const fn source_ch2(o: DecodeOptions) -> bool {
    match menu::protocol(o) {
        menu::Protocol::I2c | menu::Protocol::Spi => !menu::lanes_swapped(o),
        _ => menu::input_ch2(o),
    }
}

#[cfg_attr(target_os = "none", optimize(size))] // cold: runs per key press, SCPI message or settings load, never per pass
fn build(o: DecodeOptions, v: SerialValue, v2: bool, resync_slide: bool) -> SerialRows {
    let one_lane_ch2 = source_ch2(o);
    let byte = |b: u8, bits: u32, parity: Parity, baud: u32| {
        let (s, n) = byte_samples(b, bits, parity);
        rows(Frame::NEW.samples(s, n), MODE_ASYNC, false, BYTE_IDLE_K, false, 0, 0, bit_period(baud), false, one_lane_ch2, v2)
    };
    match menu::protocol(o) {
        menu::Protocol::Uart if v.data.is_some() => {
            let c = menu::config(o, 0);
            let bits = if c.bits == Bits::Eight { 8 } else { 7 };
            let (s1, n) = byte_samples(v.id as u8, bits, c.parity);
            let (s2, _) = byte_samples(v.data.unwrap_or(0), bits, c.parity);
            let f = Frame::NEW.samples(s1, n).samples(s2, n);
            rows(f, MODE_ASYNC, false, if resync_slide { 1 } else { n as u16 }, false, n, if resync_slide { CFG2_SLIDE } else { 0 }, bit_period(c.baud), false, one_lane_ch2, v2)
        }
        // HYPOTHESIS: 1-Wire and NEC have no byte trigger of its own: the serial rows are the UART ones (decode-only protocol)
        menu::Protocol::Uart | menu::Protocol::Modbus | menu::Protocol::OneWire | menu::Protocol::Nec => {
            let c = menu::config(o, 0);
            byte(v.id as u8, if c.bits == Bits::Eight { 8 } else { 7 }, c.parity, c.baud)
        }
        // HYPOTHESIS: a DMX512 slot matches like a UART byte at 250 kbit/s, 8N1 (the 2nd stop bit is idle high)
        menu::Protocol::Dmx => byte(v.id as u8, 8, Parity::None, crate::decode_dmx::BAUD),
        menu::Protocol::Lin => byte(lin_pid(v.id as u8 & 0x3F), 8, Parity::None, menu::baud(o)),
        menu::Protocol::Can => {
            let period = bit_period(menu::can_bit_rate(o));
            rows(can_frame(v), MODE_ASYNC, false, CAN_IDLE_K, true, 0, if resync_slide { CFG2_RESYNC } else { 0 }, period, true, one_lane_ch2, v2)
        }
        menu::Protocol::I2c => {
            let mut f = Frame::NEW.msb(v.id, 7, true).bit(v.rw == Some(true), v.rw.is_some());
            if let Some(b) = v.data {
                f = f.bit(false, false).msb(b as u32, 8, true); // ACK, data MSB first
            }
            rows(f, MODE_I2C, false, 0, false, 0, 0, 0, false, one_lane_ch2, v2)
        }
        menu::Protocol::Spi => {
            let word = v.id as u8;
            let samples = match menu::spi_order(o) {
                menu::SpiOrder::MsbFirst => word.reverse_bits(),
                menu::SpiOrder::LsbFirst => word,
            } as u32;
            let falling = menu::spi_edge(o) == menu::SpiEdge::Falling;
            rows(Frame::NEW.samples(samples, 8), MODE_SPI, falling, SPI_REST_K, false, 0, 0, SPI_REST_UNIT, false, one_lane_ch2, v2)
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::decode_menu::{DecodeItem, SpiEdge, SpiOrder, BAUDS, CAN_RATES};
    use crate::decode_patterns::{self as pat, PATTERNS};

    fn opts(p: menu::Protocol) -> DecodeOptions {
        DecodeItem::OnOff.put(menu::DEFAULT, 1 + p as u8)
    }

    /// Pattern bit N-1-j must equal level(start + j) and the mask covers all N samples.
    fn assert_slice(r: &SerialRows, p: &pat::Pattern, start: usize, what: &str) {
        let n = r.samples() as usize;
        assert_eq!(r.mask as u32, (1u32 << n) - 1, "{what}: mask");
        assert_eq!(r.pattern as u32 >> n, 0, "{what}: pattern high bits");
        for j in 0..n {
            assert_eq!(r.pattern >> (n - 1 - j) & 1 != 0, p.level(start + j), "{what}: sample {j} of {n}");
        }
    }

    #[test]
    fn patterns_match_level_slice() {
        for p in PATTERNS.iter() {
            match p.protocol {
                pat::Protocol::Uart => {
                    // default options = 9600 8N1; every byte of the stimulus, its start edge at start_bit + 10 k
                    let o = opts(menu::Protocol::Uart);
                    for (k, &b) in p.data.iter().enumerate() {
                        let r = serial_rows(o, b as u16);
                        assert_eq!(r.samples(), 10);
                        assert_slice(&r, p, p.start_bit as usize + 10 * k, "uart");
                        assert!(!r.rising);
                    }
                }
                pat::Protocol::Lin => {
                    // break 13 + delimiter 1 + sync byte 10 after the start_bit, then the PID byte
                    let r = serial_rows(opts(menu::Protocol::Lin), p.id);
                    assert_eq!(r.samples(), 10);
                    assert_slice(&r, p, p.start_bit as usize + 13 + 1 + 10, p.name);
                }
                // CAN rows are destuffed (v2 only): the stuffed PATTERNS line is checked by the engine vectors
                pat::Protocol::Can => {}
            }
        }
    }

    #[test]
    fn every_menu_baud_rounds_under_a_quarter_bit() {
        let mut worst = 0.0f64;
        let mut check = |p: menu::Protocol, o: DecodeOptions, baud: u32| {
            let r = serial_rows(o, 0x55);
            let ideal = CLOCK_HZ as f64 / baud as f64;
            let err_bits = r.samples() as f64 * (r.period as f64 - ideal).abs() / ideal;
            assert!(err_bits < 0.25, "{:?} {baud} baud: {err_bits} bit", p);
            assert!(r.period > 0 && (r.period as f64 - ideal).abs() <= 0.5);
            worst = worst.max(err_bits);
        };
        for (i, &baud) in BAUDS.iter().enumerate() {
            // UART and Modbus read the whole 16 entry list, LIN the first 8 (bit 14 = high Baud bit only for the first two)
            for p in [menu::Protocol::Uart, menu::Protocol::Modbus] {
                check(p, DecodeItem::Baud.put(opts(p), i as u8), baud);
            }
            if i < 8 {
                check(menu::Protocol::Lin, DecodeItem::Baud.put(opts(menu::Protocol::Lin), i as u8), baud);
            }
        }
        for (i, &rate) in CAN_RATES.iter().enumerate() {
            check(menu::Protocol::Can, DecodeItem::Baud.put(opts(menu::Protocol::Can), i as u8), rate);
        }
        assert!(worst < 0.25);
    }

    #[test]
    fn uart_parity_and_seven_bits() {
        // 0xA7 = 1010_0111 (5 ones): even parity bit 1, odd 0; sample order start, d0..d7, parity, stop
        let o = DecodeItem::Parity.put(opts(menu::Protocol::Uart), 1);
        let r = serial_rows(o, 0xA7);
        assert_eq!((r.samples(), r.cfg), (11, 10 | 1 << 7));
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
        assert_eq!((r.pattern, r.mask, r.cfg, r.period, r.rising, r.source_ch2), (0xA4, 0xFF, 7 | 1 << 4, 0, false, true));
        let o = menu::with_lanes_swapped(opts(menu::Protocol::I2c), true);
        assert!(!serial_rows(o, 0xA4).source_ch2);
        // SPI: MSB first compares as the word, LSB first reversed; falling edge sets cfg[6]
        let s = opts(menu::Protocol::Spi);
        let r = serial_rows(s, 0xA4);
        assert_eq!((r.pattern, r.mask), (0xA4, 0xFF));
        assert_eq!(r.cfg, 7 | 2 << 4 | 8 << 7);
        assert_eq!(r.period, 125);
        let r = serial_rows(menu::with_spi_order(s, SpiOrder::LsbFirst), 0xA4);
        assert_eq!(r.pattern, 0x25);
        let r = serial_rows(menu::with_spi_edge(s, SpiEdge::Falling), 0xA4);
        assert_eq!(r.cfg, 7 | 2 << 4 | 1 << 6 | 8 << 7);
    }

    /// The rows the trigger writes on an image with engine v2 (`trigger_rows`: CAN resync, UART pair slide).
    fn written_rows(o: DecodeOptions, v: SerialValue) -> SerialRows {
        trigger_rows(o, v, true)
    }

    fn v2_rows(o: DecodeOptions, v: SerialValue) -> SerialRows {
        serial_rows_for(o, v, true).expect("v2 builds every value")
    }

    fn val(id: u32, ext: bool, data: Option<u8>, rw: Option<bool>) -> SerialValue {
        SerialValue { id, ext, data, rw }
    }

    #[test]
    fn v2_can_layouts() {
        let can = opts(menu::Protocol::Can);
        // std ID only: SOF + ID 11 + IDE compared (13 samples), RTR / r0 / DLC masked
        let r = v2_rows(can, val(0x100, false, None, None));
        assert_eq!((r.samples(), r.cfg2, r.v2, r.rising), (19, 1 << 2 | 1, true, true));
        assert_eq!(r.mask, 0xFFF << 7 | 1 << 5, "SOF ID [18:7], RTR 6 masked, IDE 5, r0 DLC [4:0] masked");
        // CAN_H: dominant (logical 0) = 1: SOF 1, ID 0x100 = 001 0000 0000 -> 110 1111 1111, IDE 0 -> 1
        assert_eq!(r.pattern, 1 << 18 | 0b110_1111_1111 << 7 | 1 << 5);
        // std + data: RTR compared (0 -> 1), N 27, data 0xA5 -> CAN_H 0x5A at [7:0]
        let r = v2_rows(can, val(0x100, false, Some(0xA5), None));
        assert_eq!((r.samples(), r.pattern & 0xFF, r.mask & 0xFF, r.mask >> 8 & 0x7F), (27, 0x5A, 0xFF, 0b110_0000));
        // ext: N 33 / 47, the SRR IDE pair compared as recessive (CAN_H 0)
        let r = v2_rows(can, val(0x1FFF_FFFF, true, None, None));
        assert_eq!((r.samples(), r.mask, r.pattern), (33, (1 << 33) - 2, 1 << 32), "RTR masked; only the SOF dominant");
        // ext + data: RTR (bit 14) compared, r1 r0 DLC [13:8] masked; all logical 0 but SRR IDE (bits 34 33)
        let r = v2_rows(can, val(0, true, Some(0x00), None));
        assert_eq!((r.samples(), r.mask >> 8 & 0x7F, r.pattern), (47, 0x40, r.mask & !(3 << 33)));
        // without caps [3]: every CAN value is refused (no v1 stuffed rows)
        for v in [val(0x100, false, None, None), val(0x100, true, None, None), val(0x100, false, Some(1), None)] {
            assert_eq!(serial_rows_for(can, v, false), None);
        }
    }

    /// The written rows: CAN resync (`ser_cfg2` [9]) with destuff; the UART pair K = 1, slide (`ser_cfg2` [10]). In
    /// `serial_rows_for` both bits are 0 and the pair keeps K = F; the other rows are the same.
    #[test]
    fn written_rows_resync_and_slide() {
        let can = opts(menu::Protocol::Can);
        let cv = val(0x100, false, Some(0xA5), None);
        let (old, new) = (v2_rows(can, cv), written_rows(can, cv));
        assert_eq!((old.cfg2 >> 9, new.cfg2 >> 9, new.cfg2 & 0x1FF), (0, 1, old.cfg2));
        assert_eq!(new, SerialRows { cfg2: old.cfg2 | 1 << 9, ..old });
        for (bits, parity, f) in [(1u8, 0u8, 9u32), (0, 0, 10), (0, 1, 11)] {
            let o = DecodeItem::Parity.put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), bits), parity);
            let uv = val(0xA7, false, Some(0x3C), None);
            let (old, new) = (v2_rows(o, uv), written_rows(o, uv));
            assert_eq!((regs::ser_cfg2::SEG.get(new.cfg2) as u32, regs::ser_cfg::IDLE.get(new.cfg) as u32, new.cfg2 >> 9), (f, 1, 2), "N = 2 F, seg = F, K = 1, slide only");
            assert_eq!((new.samples(), new.pattern, new.mask), (old.samples(), old.pattern, old.mask));
            assert_eq!((regs::ser_cfg::IDLE.get(old.cfg) as u32, old.cfg2 >> 9), (f, 0));
            // a lone byte, I2C, SPI and an image without engine v2 write no resync / slide
            let one = val(0xA7, false, None, None);
            assert_eq!(written_rows(o, one), v2_rows(o, one));
            assert_eq!(trigger_rows(o, uv, false).cfg2, 0);
        }
        let i2c = opts(menu::Protocol::I2c);
        let iv = val(0x52, false, Some(0x5C), Some(true));
        assert_eq!(written_rows(i2c, iv), v2_rows(i2c, iv));
        rows_never_destuff_with_a_segment();
    }

    /// CONST-REG-CHECK (review schedule-new-work-3 D3 / F3): the fw writes `destuff` only with `seg` = 0 (CAN rows). ni11's
    /// FPGA has `ser_stuff_pend` constant 0, which is wrong exactly for destuff with seg != 0 (a resume after a run of 5
    /// that ended a segment); no `trigger_rows` output may reach that case, so the image's bug has no fw impact.
    fn rows_never_destuff_with_a_segment() {
        let mut n = 0;
        for p in menu::Protocol::ALL {
            for (bits, parity) in [(0u8, 0u8), (1, 0), (0, 1)] {
                let o = DecodeItem::Parity.put(DecodeItem::Bits.put(opts(p), bits), parity);
                for o in [o, menu::with_lanes_swapped(o, true), menu::with_spi_order(o, SpiOrder::LsbFirst), menu::with_spi_edge(o, SpiEdge::Falling)] {
                    for id in [0u32, 0x52, 0x100, 0x7FF, 0x1FFF_FFFF] {
                        for ext in [false, true] {
                            for data in [None, Some(0x00u8), Some(0xA5), Some(0xFF)] {
                                for rw in [None, Some(false), Some(true)] {
                                    for (v2, r) in [false, true].into_iter().flat_map(|v2| [(v2, trigger_rows(o, val(id, ext, data, rw), v2)), (v2, build(o, val(id, ext, data, rw), v2, false))]) {
                                        let (destuff, seg) = (regs::ser_cfg2::DESTUFF.get(r.cfg2), regs::ser_cfg2::SEG.get(r.cfg2));
                                        assert!(destuff == 0 || seg == 0, "destuff with seg {seg}: {o:?} id {id:#x} ext {ext} data {data:?} rw {rw:?} v2 {v2}");
                                        n += destuff as u32;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        assert!(n > 0, "the sweep reaches destuffed (CAN) rows");
    }

    #[test]
    fn v2_uart_i2c_layouts() {
        // UART byte 1 + byte 2: N = 2 F, seg = K = F, the two v1 frames back to back
        for (bits, parity, f) in [(1u8, 0u8, 9u32), (0, 0, 10), (0, 1, 11)] {
            let o = DecodeItem::Parity.put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), bits), parity);
            let r = v2_rows(o, val(0xA7, false, Some(0x3C), None));
            let (b1, b2) = (serial_rows(o, 0xA7), serial_rows(o, 0x3C));
            assert_eq!(r.samples(), 2 * f);
            assert_eq!((r.pattern, r.mask), (b1.pattern << f | b2.pattern, (1 << 2 * f) - 1));
            assert_eq!((regs::ser_cfg2::SEG.get(r.cfg2) as u32, regs::ser_cfg::IDLE.get(r.cfg) as u32), (f, f));
            // without byte 2: the v1 one-frame rows (v2 flag only); without caps [3]: refused
            let one = v2_rows(o, val(0xA7, false, None, None));
            assert_eq!(one, SerialRows { v2: true, ..b1 });
            assert_eq!(serial_rows_for(o, val(0xA7, false, Some(0x3C), None), false), None);
        }
        let i2c = opts(menu::Protocol::I2c);
        // address 0x52 + R/W: compared when chosen, masked otherwise; the v1 wrapper's address byte agrees
        assert_eq!(v2_rows(i2c, val(0x52, false, None, Some(false))), SerialRows { v2: true, ..serial_rows(i2c, 0xA4) });
        let r = v2_rows(i2c, val(0x52, false, None, None));
        assert_eq!((r.samples(), r.pattern, r.mask), (8, 0xA4, 0xFE));
        // + data: ACK masked, N 17
        let r = v2_rows(i2c, val(0x52, false, Some(0x5C), Some(true)));
        assert_eq!((r.samples(), r.pattern, r.mask, r.cfg2), (17, 0xA5 << 9 | 0x5C, 0x1FEFF, 1));
        assert_eq!(serial_rows_for(i2c, val(0x52, false, None, None), false).map(|r| r.mask), Some(0xFE));
        assert_eq!(serial_rows_for(i2c, val(0x52, false, Some(0), None), false), None);
        // v1-layout protocols: v2 only sets the flag (the writer clears 0x4B / 0x41-0x43 / 0x45-0x47)
        let spi = opts(menu::Protocol::Spi);
        assert_eq!(v2_rows(spi, val(0xA4, false, Some(1), None)), SerialRows { v2: true, ..serial_rows(spi, 0xA4) });
    }

    /// The stimulus of one vector case: one-lane bit levels (one per bit cell, idle = the first level), played at
    /// T x (1 -+ err / 1000) clocks per bit in DUAL and SINGLE; or I2C (SDA, SCL) per beat, DUAL only (SDA = lane a =
    /// the source, SCL = lane b, the clock channel).
    enum Stim {
        Line(Vec<bool>, i64),
        I2c(Vec<(bool, bool)>),
    }

    const T: usize = 20;
    const LEAD: usize = 200;
    const TAIL: usize = 60;

    /// The expected engine hits of a one-lane vector, a sample-level scan of docs/33 §2.2 and 'Engine v2' (no counter
    /// model): a start = an edge in the slope direction in a beat with no frame running (before this beat) and the line
    /// unchanged for more than (T >> 1) + (K - 1) T beats (K bit cells seen at their centres; the vector start counts as
    /// a change); samples at start + (T >> 1) + i T (the state after that beat). Destuff: after 5 equal samples the next
    /// one is a stuff sample, skipped, and a stuff sample equal to the run drops the frame. Seg: after seg samples the
    /// frame pauses until the next edge in the slope direction (no idle check), which restarts the grid at T >> 1.
    /// Hit at the N-th sample iff the masked samples equal the pattern; the frame ends there.
    fn async_hits(r: &SerialRows, slots: &[Vec<bool>], idle0: bool) -> Vec<usize> {
        let (n, h, k) = (r.samples() as usize, T >> 1, regs::ser_cfg::IDLE.get(r.cfg) as usize);
        let destuff = regs::ser_cfg2::DESTUFF.get(r.cfg2) != 0;
        let seg = regs::ser_cfg2::SEG.get(r.cfg2) as usize;
        let resync = r.cfg2 & CFG2_RESYNC != 0;
        let slide = r.cfg2 & CFG2_SLIDE != 0 && seg > 0 && !destuff;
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
                    sh = sh << 1 | st as u64;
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
                next = c + h; // resync: a slope-direction edge restarts the bit grid (the edge adds / drops no sample)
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

    /// I2C hits: start = SDA falls while SCL stays high (any time, restarts the frame); a sample at each SCL rising
    /// beat of a running frame; hit at the N-th iff the masked samples equal the pattern.
    fn i2c_hits(r: &SerialRows, beats: &[(bool, bool)]) -> Vec<usize> {
        let n = r.samples() as usize;
        let (mut q, mut busy, mut nb, mut sh, mut hits) = (beats[0], false, 0usize, 0u64, Vec::new());
        for (c, &(d, cl)) in beats.iter().enumerate() {
            if busy && cl && !q.1 {
                sh = sh << 1 | d as u64;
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
            p.extend([(b, false); 3].iter().chain([(b, true); 6].iter()).chain([(b, false); 3].iter()));
        }
        p.extend([(false, false); 6].iter().chain([(false, true); 6].iter()).chain([(true, true); 40].iter()));
        p
    }

    fn msb(x: u32, n: usize) -> impl Iterator<Item = bool> {
        (0..n).rev().map(move |i| x >> i & 1 != 0)
    }

    /// A CAN frame's logical bits stuffed (after 5 equal line bits the opposite one) as CAN_H levels (dominant =
    /// high), 10 recessive (low) cells before and 14 after.
    fn can_line(logical: &[bool]) -> Vec<bool> {
        let mut line = vec![true; 10];
        let (mut last, mut run) = (true, 0);
        for &b in logical {
            if run == 5 {
                line.push(!last);
                (last, run) = (!last, 1);
            }
            line.push(b);
            run = if b == last { run + 1 } else { 1 };
            last = b;
        }
        line.extend([true; 14]);
        line.iter().map(|&b| !b).collect()
    }

    /// The type 6 stimulus of the FPGA trigger reference tb (fpga/verify/trigger/ref_model.py reads the file,
    /// replays it on its counter-exact engine model and the RTL, and requires these hits). v1 cases (cfg2 0): the rows
    /// of `serial_rows` (UART each test byte + 0x5A, LIN ID 0x2A + 0x2B; CAN only as v2) on the PATTERNS lines
    /// at 20 x (1 -+ 2 %) clocks per bit. v2 cases (`serial_rows_for`, caps [3]): CAN std ID / std + data byte on the
    /// PATTERNS frame, CAN ext ID / ext + data on a stuffed frame of its own, a std ID on that ext frame (IDE compared:
    /// no hit), all with the written rows (`trigger_rows`: resync = 1) at -+ 3 %; UART byte 1 + byte 2 at 7N1 /
    /// 8N1 / 8E1 across a 3-bit gap (-+ 2 %, slide = 1, K = 1), byte 2 wrong and the pair of bytes 2 + 3 (a hit: the
    /// slide compares every byte pair after the first);
    /// I2C address + R/W + data with R/W compared / masked, wrong data, wrong R/W, address only. DUAL (1 sample /
    /// clock, lane a) and SINGLE (2 samples / clock, lanes a b) for the one-lane cases; levels +-100. Expected hits
    /// from `async_hits` / `i2c_hits`. Writes testdata/trig_s4_8_serial.txt when its content changed.
    #[test]
    fn trig_s4_8_serial_vectors() {
        let mut cases: Vec<(String, SerialRows, Stim, bool)> = Vec::new();
        let line_of = |p: &pat::Pattern| (0..p.nbits as usize).map(|i| p.level(i)).collect::<Vec<bool>>();
        let can_p = PATTERNS.iter().find(|p| matches!(p.protocol, pat::Protocol::Can) && p.crc_ok).unwrap();
        for p in PATTERNS.iter() {
            match p.protocol {
                pat::Protocol::Uart => {
                    let o = opts(menu::Protocol::Uart);
                    for &b in p.data.iter().chain([0x5Au8].iter()) {
                        cases.push((format!("uart_{b:02x}"), serial_rows(o, b as u16), Stim::Line(line_of(p), 20), b != 0x5A));
                    }
                }
                pat::Protocol::Lin if p.checksum_ok => {
                    for id in [pat::LIN_ID as u16, pat::LIN_ID as u16 + 1] {
                        cases.push((format!("lin_{id:02x}"), serial_rows(opts(menu::Protocol::Lin), id), Stim::Line(line_of(p), 20), id == p.id));
                    }
                }
                _ => {}
            }
        }
        // CAN only in the destuffed (v2) layout below; an image without caps [3] refuses CAN (fpgamap acq
        // can_needs_the_image_engine)
        assert_eq!(cases.len(), 7);
        let can = opts(menu::Protocol::Can);
        let (id, d0) = (pat::CAN_ID as u32, pat::CAN_DATA[0]);
        for (lab, v, good) in [
            ("can11_100", val(id, false, None, None), true),
            ("can11_101", val(id + 1, false, None, None), false),
            ("can11d_100_a5", val(id, false, Some(d0), None), true),
            ("can11d_100_a4", val(id, false, Some(d0 ^ 1), None), false),
        ] {
            cases.push((lab.into(), written_rows(can, v), Stim::Line(line_of(can_p), 30), good));
        }
        // extended data frame, DLC 1, data 0x5A, 15 stand-in CRC bits (not compared); ID-A 0x3E0 has runs of 5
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
        for (lab, v, good) in [
            ("can29_0f83e0f5", val(ext, true, None, None), true),
            ("can29_0f83e0b5", val(ext ^ 0x40, true, None, None), false),
            ("can29d_0f83e0f5_5a", val(ext, true, Some(0x5A), None), true),
            ("can29d_0f83e0f5_5b", val(ext, true, Some(0x5B), None), false),
            ("can11_3e0_on_ext", val(ext >> 18, false, None, None), false),
        ] {
            cases.push((lab.into(), written_rows(can, v), Stim::Line(line.clone(), 30), good));
        }
        for (bits, parity, tag) in [(1u8, 0u8, "7n1"), (0, 0, "8n1"), (0, 1, "8e1")] {
            let o = DecodeItem::Parity.put(DecodeItem::Bits.put(opts(menu::Protocol::Uart), bits), parity);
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
            for (lab, b1, b2, good) in [("a7_3c", 0xA7, 0x3C, true), ("a7_2c", 0xA7, 0x2C, false), ("3c_e1", 0x3C, 0xE1, true)] {
                cases.push((format!("uart2_{tag}_{lab}"), written_rows(o, val(b1, false, Some(b2), None)), Stim::Line(line.clone(), 20), good));
            }
        }
        let i2c = opts(menu::Protocol::I2c);
        let frame = |rw: bool| i2c_beats(&msb(0x52, 7).chain([rw, false]).chain(msb(0x5C, 8)).chain([true]).collect::<Vec<_>>());
        for (lab, v, read, good) in [
            ("i2c2_52w_5c", val(0x52, false, Some(0x5C), Some(false)), false, true),
            ("i2c2_52w_5d", val(0x52, false, Some(0x5D), Some(false)), false, false),
            ("i2c2_53w_5c", val(0x53, false, Some(0x5C), Some(false)), false, false),
            ("i2c2_52r_5c_on_w", val(0x52, false, Some(0x5C), Some(true)), false, false),
            ("i2c2_52x_5c_on_w", val(0x52, false, Some(0x5C), None), false, true),
            ("i2c2_52x_5c_on_r", val(0x52, false, Some(0x5C), None), true, true),
            ("i2c2_52x_on_r", val(0x52, false, None, None), true, true),
        ] {
            cases.push((lab.into(), v2_rows(i2c, v), Stim::I2c(frame(read)), good));
        }
        assert_eq!(cases.len(), 7 + 9 + 9 + 7);
        let mut out = String::from(
            "# type 6 vectors (S4-8 D7, NI10-F4 v2), written by mcu/scope-core/src/serial_rows.rs trig_s4_8_serial_vectors;\n\
             # read by fpga/verify/trigger/ref_model.py. V label single T slope(1 = falling) pattern mask cfg [cfg2]\n\
             # (pattern / mask 64 bit; cfg2 = row 0x90, absent = 0 = v1); R la lb count = count clock entries (DUAL: lane\n\
             # a = source, lane b = the I2C clock; SINGLE: la = first, lb = second sample); H beat = expected engine hit\n\
             # (vector-relative beat of the last sample; the event follows 5 clocks later with trig.idx = beat + 2)\n",
        );
        let v = |b: bool| if b { 100 } else { -100 };
        let mut emit = |label: String, single: bool, t: usize, r: &SerialRows, pairs: Vec<(i32, i32)>, hits: Vec<usize>| {
            out += &format!("V {label} {} {t} {} {:#06x} {:#06x} {:#05x}", single as u8, (!r.rising) as u8, r.pattern, r.mask, r.cfg);
            if r.v2 {
                out += &format!(" {:#05x}", r.cfg2);
            }
            out += "\n";
            let mut c = 0;
            while c < pairs.len() {
                let mut e = c;
                while e < pairs.len() && pairs[e] == pairs[c] {
                    e += 1;
                }
                out += &format!("R {} {} {}\n", pairs[c].0, pairs[c].1, e - c);
                c = e;
            }
            for b in hits {
                out += &format!("H {b}\n");
            }
        };
        for (label, r, stim, good) in &cases {
            match stim {
                Stim::Line(line, e) => {
                    for single in [false, true] {
                        for err in [-*e, *e] {
                            let pact = (T as i64 * 10 * (1000 + err) / 1000) as usize; // tenths of a clock per bit
                            let nclk = LEAD + (line.len() * pact).div_ceil(10) + TAIL;
                            let level = |u: usize| line[(u.saturating_sub(LEAD * 10) / pact).min(line.len() - 1)];
                            let slots: Vec<Vec<bool>> = (0..nclk)
                                .map(|c| if single { vec![level(c * 10), level(c * 10 + 5)] } else { vec![level(c * 10)] })
                                .collect();
                            let hits = async_hits(r, &slots, line[0]);
                            assert_eq!(!hits.is_empty(), *good, "{label} single {single} err {err}: hits {hits:?}");
                            let pairs = slots.iter().map(|s| if single { (v(s[0]), v(s[1])) } else { (v(s[0]), 0) }).collect();
                            let tag = format!("{label}_{}_{}", if single { "s" } else { "d" }, if err < 0 { "fast" } else { "slow" });
                            emit(tag, single, T, r, pairs, hits);
                        }
                    }
                }
                Stim::I2c(beats) => {
                    let hits = i2c_hits(r, beats);
                    assert_eq!(!hits.is_empty(), *good, "{label}: hits {hits:?}");
                    emit(format!("{label}_d"), false, 4, r, beats.iter().map(|&(d, c)| (v(d), v(c))).collect(), hits);
                }
            }
        }
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../testdata/trig_s4_8_serial.txt");
        if std::fs::read_to_string(path).ok().as_deref() != Some(out.as_str()) {
            std::fs::write(path, &out).expect("testdata/trig_s4_8_serial.txt");
        }
    }
}
