//! Lists of the serial trigger through the chip (truth ser_rows SERHIT / SERMISS / SERBUS). The
//! generator plays an uploaded table that holds the frames; 'A loop' (replay, cosim_top.v adc_loop)
//! feeds the DAC back to both ADC inputs, so CH1 and CH2 carry them.
use super::fw_calls::calls;
use super::gen_rows::table_gen;
use super::*;
use scope_core::acq::{ReadWrite, SerialValue, TrigKind, TrigQual};
use scope_core::decode::menu::{self as dm, DecodeItem, DecodeOptions, PackedOptions};
use scope_core::serial_rows::{bit_period, serial_rows, trigger_rows};
use scope_core::timebase::Tb;

/// The table samples (14 bit, around the mid code, FPGA gen_stage) of a line at 0, of the middle
/// level and of a line at 1.
const LOW: u16 = 1000;
const MID: u16 = 8192;
const HIGH: u16 = 15383;

/// The fastest baud of the menu.
const UART_BAUD: u32 = 115_200;
/// The trigger's bit period in clocks.
const UART_BIT: u32 = bit_period(UART_BAUD);

pub(super) fn lists(inst: &Instrument) -> Vec<List> {
    let mut v = uart_lists(inst);
    v.extend([can_list(inst), i2c_list(inst), spi_list(inst)]);
    v
}

/// `s` with a normal-sweep serial trigger on value `v` of the bus `opts`.
fn serial_trigger(s: Setup, v: SerialValue, opts: DecodeOptions) -> Setup {
    Setup {
        sweep: Sweep::Normal,
        trig_qual: TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial_value(v),
        trig_decode: PackedOptions::new(opts),
        ..s
    }
}

/// UART frames (8N1, LSB first, idle high) on a bit grid of the trigger's bit period. Near misses:
/// a6 = bit 0 (the first data sample) off, 27 = bit 7 (the last data sample) off, 26 = both;
/// ser_uart2 (pair a7 5a): a7 + 11 = byte 1 matches, byte 2 not; a6 + 5a = byte 2 matches, byte 1
/// not; a7 + 5a = the pair (hit); the miss list ends on a7 + 5b = byte 2 one bit off.
fn uart_lists(inst: &Instrument) -> Vec<List> {
    let ser = |name, two, msgs: &[&[u8]], hit| uart_list(inst, name, two, msgs, hit);
    vec![
        ser("ser_uart", None, &[&[0xA6], &[0x27], &[0xA7]], true),
        ser("ser_uart_miss", None, &[&[0xA6], &[0x27], &[0x26]], false),
        ser("ser_uart2", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5A]], true),
        ser("ser_uart2_miss", Some(0x5A), &[&[0xA7, 0x11], &[0xA6, 0x5A], &[0xA7, 0x5B]], false),
    ]
}

fn uart_options() -> DecodeOptions {
    let uart = DecodeItem::Baud.put(dm::with_protocol(dm::DEFAULT, dm::Protocol::Uart), 7);
    assert_eq!(dm::baud(uart), 115_200);
    uart
}

/// One 8N1 frame as bit levels (start 0, data LSB first, stop 1).
fn uart_frame(b: u8) -> impl Iterator<Item = bool> {
    (0..10).map(move |k| k == 9 || (k > 0 && b >> (k - 1) & 1 != 0))
}

/// A table cycle of `bits` cells: idle `lead` cells, then each message (bytes `gap` idle cells
/// apart), `sep` idle cells between messages, idle to the end.
fn uart_layout(msgs: &[&[u8]], lead: usize, gap: usize, sep: usize, bits: usize) -> Vec<bool> {
    let mut v = vec![true; lead];
    for (j, m) in msgs.iter().enumerate() {
        for (i, &b) in m.iter().enumerate() {
            if i > 0 {
                v.extend(std::iter::repeat_n(true, gap));
            }
            v.extend(uart_frame(b));
        }
        if j + 1 < msgs.len() {
            v.extend(std::iter::repeat_n(true, sep));
        }
    }
    assert!(v.len() + 4 <= bits, "layout {} cells > {bits}", v.len());
    v.resize(bits, true);
    v
}

/// The upload of the line levels `cells` (one bit period each) and the loop of the DAC to the ADC.
fn uart_upload(inst: &Instrument, cells: &[bool]) -> Vec<String> {
    let n = cells.len();
    let g = table_gen(n as u64 * u64::from(UART_BIT));
    let (lo, hi) = (LOW, HIGH);
    let mut v =
        inst.upload(&g, |i| if cells[i * n / scope_core::gen::TABLE_LEN] { hi } else { lo });
    // the looped ADC codes of the two levels (two's complement (DAC code >> 6) - 128, cosim_top.v
    // adc_loop: the offset-binary DAC code with its MSB inverted) straddle 0 by far
    let row = |r: u8| {
        v.iter().rev().find_map(|l| {
            l.strip_prefix(&format!("W {r:02x} ")).map(|x| u16::from_str_radix(x, 16).unwrap())
        })
    };
    // gain 0x88; digital offset 0x8F gen_offset (14-bit signed, power-up 0 when the upload does not
    // write it)
    let (gain, off) = (
        i64::from(row(crate::regs::addr::GEN_GAIN).unwrap()),
        (i64::from(row(0x8F).unwrap_or(0)) << 50) >> 50,
    );
    let adc = |w: u16| {
        (((((i64::from(w) - 8192) * gain) >> 16) + 8192 + off).clamp(0, 16383) >> 6) as i32 - 128
    };
    assert!(
        adc(lo) < -40 && adc(hi) > 40,
        "looped ADC levels {} / {} (gain {gain}, offset {off})",
        adc(lo),
        adc(hi)
    );
    v.push("A loop".into());
    v
}

fn uart_setup(tb: Tb) -> Setup {
    let v = SerialValue { id: 0xA7, ..Default::default() };
    serial_trigger(Setup { tb, depth: Depth::K4, ..Setup::default() }, v, uart_options())
}

/// The fastest time base with >= 4 samples per bit cell whose pre-trigger part holds more than one
/// table cycle (the matching message and the near-miss ones before it lie in the take).
fn uart_tb(bits: usize) -> Tb {
    Tb::ALL
        .into_iter()
        .filter(|&tb| {
            let a = uart_setup(tb).acq();
            let spc = a.derive().rate_milli_sps() as f64 / 125e9;
            Fmt::of(&a) == Fmt::Dual
                && spc * f64::from(UART_BIT) >= 4.0
                && f64::from(a.derive().trig_sample)
                    > 1.1 * (bits as f64 * f64::from(UART_BIT)) * spc
        })
        .min_by_key(|&tb| std::cmp::Reverse(uart_setup(tb).acq().derive().rate_milli_sps()))
        .expect("a SER time base")
}

/// The start of `s` with the serial rows of the byte a7 (the fw's own start() path), or of the pair
/// a7 `two` (`trigger_rows`: N 20, UART pair, K 1) written in place of them.
fn uart_start(inst: &Instrument, s: &Setup, two: Option<u8>) -> Vec<(u8, u16)> {
    let (uart, t_bit) = (uart_options(), UART_BIT);
    let mut w = inst.start_writes(s);
    let v1 = serial_rows(uart, 0xA7);
    assert_eq!((v1.period, v1.rising, v1.source_ch2), (t_bit, false, false));
    let at = w
        .iter()
        .position(|x| x.0 == crate::regs::addr::SER_PATTERN_0)
        .expect("serial rows in start()");
    assert_eq!(
        (w[at + 8].0, w[at + 9].0),
        (crate::regs::addr::SER_CFG, crate::regs::addr::TRIG_TYPE)
    );
    if let Some(b2) = two {
        // the two-byte rows in place of the one-byte rows (the type word follows them in
        // TrigRegs::write)
        let r = trigger_rows(
            uart,
            SerialValue { id: 0xA7, ext: false, data: Some(b2), rw: ReadWrite::Either },
        );
        assert_eq!((r.samples(), r.period, r.rising, r.source_ch2), (20, t_bit, false, false));
        let mut rv = Rec::default();
        crate::acq::write_serial(&mut rv, &r);
        w.splice(at..at + 9, rv.writes());
    }
    w
}

/// The end of a list whose table does not hold the wanted message: STATUS after >= 3 table cycles
/// of `bits` cells (no record done), then take, force, STATUS and pops as in row_cmd_force prove
/// that the record ran and show the frames it saw.
fn uart_miss(s: &Setup, whole: &Window, bits: usize) -> Vec<String> {
    let a = s.acq();
    let d = a.derive();
    let us = |samples: f64| (samples * 1e9 / d.rate_milli_sps() as f64).ceil() as u64 + 1;
    // pre-trigger fill + 3 table cycles; then the force and the post-trigger fill
    let mut v = vec![format!(
        "D {}",
        us(f64::from(d.trig_sample)) + (3 * bits as u64 * u64::from(UART_BIT) * 8).div_ceil(1000)
    )];
    v.extend(calls(|b| {
        crate::window::ready(b, &test_claim(Scan));
        crate::window::take(b, &mut test_claim(Scan));
        crate::start::force(b);
    }));
    // the record ends depth - trig_sample samples after its trigger; margin 64 samples (scales with
    // the time base) for the elements still on their way to the store
    v.push(format!("D {}", us(f64::from(a.depth.samples() as i32 - d.trig_sample + 64))));
    v.extend(calls(|b| {
        crate::window::ready(b, &test_claim(Scan));
    }));
    v.push(format!("P {}", words(s, whole)));
    v
}

/// UART trigger on the byte a7 or the pair a7 `two`: Normal, CH1, K4 DUAL, a PASS window over the
/// whole record, one take (it completes only on a trigger); the table holds near-miss frames before
/// the matching one in every cycle, or (`hit` false) no matching one. Headers: '# ser uart period T
/// frame F want b1 [b2]', '# ser stim m1 m2 ..' (messages of the table, bytes joined by '+').
fn uart_list(
    inst: &Instrument,
    name: &'static str,
    two: Option<u8>,
    msgs: &[&[u8]],
    hit: bool,
) -> List {
    let bits = if two.is_some() { 128 } else { 64 };
    let cells = if two.is_some() {
        uart_layout(msgs, 12, 2, 12, bits)
    } else {
        uart_layout(msgs, 12, 0, 6, bits)
    };
    let s = uart_setup(uart_tb(bits));
    let whole = Window::new(Mode::Pass, 0, s.acq().depth.samples() as u16);
    let want = match two {
        Some(b2) => format!("a7 {b2:02x}"),
        None => "a7".into(),
    };
    let stim: Vec<String> = msgs
        .iter()
        .map(|m| m.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("+"))
        .collect();
    let mut v = vec![
        format!("# ser uart period {UART_BIT} frame 10 want {want}"),
        format!("# ser stim {}", stim.join(" ")),
    ];
    v.extend(uart_upload(inst, &cells));
    v.extend(lines(&uart_start(inst, &s, two)));
    v.extend(rows(&s, &whole));
    if hit {
        v.push(format!("T {}", words(&s, &whole)));
    } else {
        v.extend(uart_miss(&s, &whole, bits));
    }
    (name, v)
}

/// A table cell of a bus: CAN has the levels Low and Top. I2C and SPI carry two lines on three
/// levels: Low = both lines 0, Mid = the clock line 1, Top = both 1.
#[derive(Clone, Copy, PartialEq)]
enum L {
    Low,
    Mid,
    Top,
}

/// A list of a bus trigger. Headers: '# ser bus B cell T want ..', T = clocks per table cell; '#
/// ser stim ..' = the messages of the table. Each table cycle holds two near misses (I2C: three,
/// one differing in the R/W bit alone), then the wanted message.
struct BusList {
    name: &'static str,
    proto: &'static str,
    opts: DecodeOptions,
    value: SerialValue,
    want: &'static str,
    stim: &'static str,
    /// Clocks per table cell.
    cell: u32,
    cells: Vec<L>,
    /// The SER_CFG word the start must write.
    cfg: u16,
}

impl BusList {
    /// The clock line on CH1 and the data line on CH2 (menu default).
    fn two_lines(&self) -> bool {
        dm::protocol(self.opts) != dm::Protocol::Can
    }

    /// The trigger setup at the fastest time base with >= 4 samples per cell whose pre-trigger part
    /// holds more than one table cycle.
    fn setup(&self) -> Setup {
        let (name, cell, n) = (self.name, self.cell, self.cells.len());
        let level = if self.two_lines() { 40 } else { 0 };
        let set = |tb: Tb| {
            let s = serial_trigger(Setup { tb, ..k4(Setup::default()) }, self.value, self.opts);
            Setup { trig_level_px: level - s.ch[usize::from(self.two_lines())].pos, ..s }
        };
        Tb::ALL
            .into_iter()
            .map(set)
            .filter(|s| {
                let a = s.acq();
                let spc = a.derive().rate_milli_sps() as f64 / 125e9;
                Fmt::of(&a) == Fmt::Dual
                    && spc * f64::from(cell) >= 4.0
                    && f64::from(a.derive().trig_sample) > 1.1 * f64::from(n as u32 * cell) * spc
            })
            .max_by_key(|s| s.acq().derive().rate_milli_sps())
            .unwrap_or_else(|| panic!("{name}: no time base"))
    }

    /// The firmware's own start() of `s`. It writes the same level to both lines; with two lines on
    /// one looped DAC the clock line's two level rows are written 80 codes below the data line's.
    fn start(&self, inst: &Instrument, s: &Setup) -> Vec<(u8, u16)> {
        let (name, cfg) = (self.name, self.cfg);
        let mut w = inst.start_writes(s);
        assert!(w.contains(&(crate::regs::addr::SER_CFG, cfg)), "{name}: ser_cfg");
        if self.two_lines() {
            for (r, x) in w.iter_mut().filter(|(r, _)| [0x35, 0x36].contains(r)) {
                assert_eq!(*x, if *r == 0x35 { 40 } else { 28 }, "{name}: level row {r:#x}");
                *x = (*x as i16 - 80) as u16;
            }
        }
        w
    }

    fn list(self, inst: &Instrument) -> List {
        let BusList { name, proto, want, stim, cell, ref cells, .. } = self;
        let n = cells.len();
        assert!(n.is_power_of_two() && n <= 256, "{name}: {n} cells");
        let s = self.setup();
        let g = table_gen(n as u64 * u64::from(cell));
        let mut v = vec![
            format!("# ser bus {proto} cell {cell} want {want}"),
            format!("# ser stim {stim}"),
        ];
        v.extend(inst.upload(&g, |i| match cells[i * n / scope_core::gen::TABLE_LEN] {
            L::Low => LOW,
            L::Mid => MID,
            L::Top => HIGH,
        }));
        v.push("A loop".into());
        v.extend(lines(&self.start(inst, &s)));
        v.extend(take(&s, &Window::new(Mode::Pass, 0, s.acq().depth.samples() as u16)));
        (name, v)
    }
}

/// The low `n` bits of `x`, MSB first.
fn bits(x: u32, n: u32) -> impl Iterator<Item = bool> {
    (0..n).rev().map(move |k| x >> k & 1 != 0)
}

/// A table cycle of `n` cells: `gap` idle cells before each message, idle to the end.
fn bus_table(msgs: Vec<Vec<L>>, idle: L, gap: usize, n: usize) -> Vec<L> {
    let mut v = Vec::new();
    for m in msgs {
        v.extend(vec![idle; gap]);
        v.extend(m);
    }
    assert!(v.len() + 4 <= n, "{} of {n} cells", v.len());
    v.resize(n, idle);
    v
}

fn bus_options(p: dm::Protocol) -> DecodeOptions {
    dm::with_protocol(dm::DEFAULT, p)
}

/// CAN 2.0A data frame, 1 byte, 1 Mbit/s, CAN_H levels (dominant 0 = top): the ID 41f and the RTR
/// .. DLC field each hold a stuff bit.
fn can_frame(id: u32, byte: u32) -> Vec<L> {
    let mut f: Vec<bool> = vec![false];
    f.extend(bits(id, 11).chain(bits(1, 7)).chain(bits(byte, 8)));
    let crc = f
        .iter()
        .fold(0u32, |c, &b| (c << 1 ^ if (c >> 14 & 1 != 0) != b { 0x4599 } else { 0 }) & 0x7FFF);
    f.extend(bits(crc, 15));
    let (mut out, mut run) = (Vec::<bool>::new(), 0);
    for b in f {
        run = if out.last() == Some(&b) { run + 1 } else { 1 };
        out.push(b);
        if run == 5 {
            out.push(!b);
            run = 1;
        }
    }
    out.extend([true, false, true]); // CRC delimiter, ACK, ACK delimiter
    out.extend([true; 7]); // end of frame
    out.iter().map(|&b| if b { L::Low } else { L::Top }).collect()
}

fn can_list(inst: &Instrument) -> List {
    let opts = (0..8)
        .map(|k| DecodeItem::Baud.put(bus_options(dm::Protocol::Can), k))
        .find(|&o| dm::can_bit_rate(o) == 1_000_000)
        .expect("1 Mbit/s");
    BusList {
        name: "ser_can",
        proto: "can",
        opts,
        value: SerialValue { id: 0x41F, data: Some(0x55), ..Default::default() },
        want: "41f 55",
        stim: "41e+55 41f+54 41f+55",
        cell: bit_period(1_000_000),
        cells: bus_table(
            vec![can_frame(0x41E, 0x55), can_frame(0x41F, 0x54), can_frame(0x41F, 0x55)],
            L::Low,
            10,
            256,
        ),
        cfg: 0x201A,
    }
    .list(inst)
}

/// One bit = clock 0, then clock 1 with the data bit.
fn clocked_bit(b: bool) -> [L; 2] {
    [L::Low, if b { L::Top } else { L::Mid }]
}

/// ACK bit after the address byte: 1 in the wanted message only (the trigger pattern ignores that
/// bit: mask feff, pattern bit 0), so a trigger that compares it misses the wanted message.
fn i2c_frame(bytes: [u32; 2]) -> Vec<L> {
    let mut v = vec![L::Mid]; // START: data falls, the clock stays 1
    for (i, b) in bytes.into_iter().enumerate() {
        v.extend(bits(b, 8).chain([i == 0 && bytes == [0xA6, 0x5A]]).flat_map(clocked_bit));
    }
    v.extend([L::Low, L::Mid]); // STOP: the data line rises (to the idle top) with the clock 1
    v
}

fn i2c_list(inst: &Instrument) -> List {
    BusList {
        name: "ser_i2c",
        proto: "i2c",
        opts: bus_options(dm::Protocol::I2c),
        value: SerialValue { id: 0x53, ext: false, data: Some(0x5A), rw: ReadWrite::Write },
        want: "a6 5a",
        stim: "a4+5a a6+5b a7+5a a6+5a",
        cell: 128,
        cells: bus_table(
            [[0xA4, 0x5A], [0xA6, 0x5B], [0xA7, 0x5A], [0xA6, 0x5A]].map(i2c_frame).into(),
            L::Top,
            12,
            256,
        ),
        cfg: 0x0050,
    }
    .list(inst)
}

fn spi_list(inst: &Instrument) -> List {
    BusList {
        name: "ser_spi",
        proto: "spi",
        opts: bus_options(dm::Protocol::Spi),
        value: SerialValue { id: 0xA7, ..Default::default() },
        want: "a7",
        stim: "a6 27 a7",
        cell: 128,
        cells: bus_table(
            [0xA6, 0x27, 0xA7].map(|b| bits(b, 8).flat_map(clocked_bit).collect()).into(),
            L::Low,
            14,
            128,
        ),
        cfg: 0x0087,
    }
    .list(inst)
}
