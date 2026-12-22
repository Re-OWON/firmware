//! The bus sequences of `scope_core::acq` (the model and the pure parts are there; re-exported here).
pub use scope_core::acq::*;

use crate::regs;

use crate::Bus;

impl crate::WriteRegs for AcqRegs {
    /// Write order: channels, rate, then the record shape (each COMMIT group low word first, the high word commits;
    /// Reg32). The reload interval is written instead of SAMPLE_DIV (v3_sample_reload).
    fn write<B: Bus>(&self, bus: &mut B) {
        bus.set(regs::CH_ENABLE, self.ch_enable);
        regs::SAMPLE_RELOAD.write(bus, self.v3_sample_reload());
        bus.set(regs::INTERLEAVE, self.interleave as u16);
        bus.set(regs::PEAK, regs::peak::pack(self.mode.is_peak() as u16, self.hires_log2() as u16, self.lp as u16)); // [0] peak, [4:1] hires_log2, [7:5] acq_lp
        bus.set(regs::DEPTH, self.depth);
        bus.set(regs::SEG_LOG2, self.seg_log2 as u16);
        regs::PRE_LEN.write(bus, self.pre_len);
        regs::POST_LEN.write(bus, self.post_len);
    }
}

impl crate::WriteRegs for TrigRegs {
    /// Thresholds before source/slope so the new edge never sees the old channel's levels; sweep; then the
    /// time and the holdoff (low word first, the high word commits) and the type word LAST, so a new type never runs
    /// on the old time. The caller writes these at a start only (a change restarts the acquisition: Setup inequality).
    ///
    /// With the serial type the rows come from the decode setup (`serial_rows::trigger_rows`: engine v2 layout on a
    /// caps [3] image, CAN always destuffed there): the source is the decode
    /// input (the data lane for I2C / SPI), the slope the start edge, `trig_time` the bit period; I2C / SPI take the
    /// other channel as the clock with the same thresholds (DECISION: one trigger level; the clock channel has its own
    /// rows 0x35-0x38). Pattern, mask and cfg go before the type word, like the time.
    fn write<B: Bus>(&self, bus: &mut B) {
        let serial = (regs::trig_type::TYPE.get(self.kind) == crate::serial_rows::TRIG_TYPE_SERIAL as u16)
            .then(|| crate::serial_rows::trigger_rows(self.serial.opts(), self.serial.value(), self.serial.v2()));
        let source = serial.map_or(self.source, |r| r.source_ch2 as u16);
        let ch = usize::from(source == 1);
        bus.set(regs::TRIG_HI_CH[ch], self.hi);
        bus.set(regs::TRIG_LO_CH[ch], self.lo);
        if serial.is_some_and(|r| regs::ser_cfg::MODE.get(r.cfg) != crate::serial_rows::MODE_ASYNC) {
            bus.set(regs::TRIG_HI_CH[1 - ch], self.hi);
            bus.set(regs::TRIG_LO_CH[1 - ch], self.lo);
        }
        bus.set(regs::TRIG_LEVEL_MODE, self.level_mode);
        bus.set(regs::TRIG_SOURCE, source);
        bus.set(regs::TRIG_SLOPE, serial.map_or(self.slope, |r| !r.rising as u16));
        bus.set(regs::TRIG_SWEEP, self.sweep);
        regs::TRIG_TIME.write(bus, serial.map_or(self.time, |r| r.period));
        regs::TRIG_HOLDOFF.write(bus, self.holdoff);
        if let Some(r) = serial {
            write_serial(bus, &r);
        }
        bus.set(regs::TRIG_TYPE, self.kind);
    }
}

/// The serial trigger rows of `r`: 0x40 / 0x44 / 0x48, and for rows built for engine v2 (`SerialRows::v2`, caps [3])
/// pattern / mask [63:16] (0x41-0x43 / 0x45-0x47) and cfg2 (0x4B) last (a 0x4B write drops a running frame).
pub(crate) fn write_serial<B: Bus>(bus: &mut B, r: &crate::serial_rows::SerialRows) {
    bus.set(regs::SER_PATTERN, r.pattern as u16);
    bus.set(regs::SER_MASK, r.mask as u16);
    bus.set(regs::SER_CFG, r.cfg);
    if r.v2 {
        let hi = [regs::SER_PATTERN_1, regs::SER_PATTERN_2, regs::SER_PATTERN_3, regs::SER_MASK_1, regs::SER_MASK_2, regs::SER_MASK_3];
        for (i, row) in hi.into_iter().enumerate() {
            let w = if i < 3 { r.pattern } else { r.mask };
            bus.set(row, (w >> (16 * (i % 3 + 1))) as u16);
        }
        bus.set(regs::SER_CFG2, r.cfg2);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WriteRegs;
    use fpga_model::RegFile;
    use regs::addr;

    /// The six rows of the serial pattern / mask bits [63:16].
    const SER_WORDS_2: [u8; 6] =
        [addr::SER_PATTERN_1, addr::SER_PATTERN_2, addr::SER_PATTERN_3, addr::SER_MASK_1, addr::SER_MASK_2, addr::SER_MASK_3];

    /// Deep-depth K64 = the rule with one channel, SINGLE (INTERLEAVE 1: 250 MSa/s interleave or packed
    /// SINGLE) at every timebase, depth word 0, pre / post 32768 + 15 / + 17, at most 60000 samples on screen (12 div);
    /// the image check needs map_rev 3 or later (depth 0 = 65536, docs/46).
    #[test]
    fn k64_single_at_every_timebase() {
        let mut most = 0;
        for tb in 0..TIMEBASES as u8 {
            for ch_on in [[true, false], [false, true]] {
                let a = Acq { tb, depth: Depth::K64, ch_on, mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
                let r = a.regs();
                assert_eq!(a.rate_index(), fit_rate_index(65536, tb as usize, true), "{a:?}");
                assert!(r.interleave && !r.mode.is_peak(), "{a:?}");
                assert_eq!((r.depth, r.pre_len, r.post_len), (0, 32768 + 15, 32768 + 17), "{a:?}");
                assert_eq!(crate::window::Fmt::of(&a), crate::window::Fmt::Single, "{a:?}");
                let on_screen = 12 * tb_ns(a.tb_index()) as u128 * a.rate_milli_sps() as u128 / 1_000_000_000_000;
                assert!(on_screen <= 60_000, "{a:?}: {on_screen}");
                most = most.max(on_screen);
            }
        }
        assert_eq!(most, 60_000);
        // 20 us/div = 250 MSa/s interleave (reload 0), 1 ms/div = 5 MSa/s packed SINGLE (reload 24)
        let at = |tb| Acq { tb, depth: Depth::K64, ch_on: [true, false], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!((at(11).rate_milli_sps(), at(11).regs().v3_sample_reload()), (250_000_000_000, 0));
        assert_eq!((at(16).rate_milli_sps(), at(16).regs().v3_sample_reload()), (5_000_000_000, 24));
        assert!(crate::regs::MAP_REV_V3 >= 3, "0x1A = 0 = 65536 samples needs map_rev 3 or later");
    }

    /// The deep predicate over every depth x Peak x channel count x timebase equals the recorder's
    /// deep_next term (recorder.py: the record does not fit one slot): K4 / K8 / S8K / S16K never (S16K fits a slot
    /// exactly in DUAL, SINGLE and PEAK), K32 in DUAL and PEAK but not in SINGLE (32768 samples = one slot), K64 always.
    #[test]
    fn deep_mirrors_the_recorder_deep_next() {
        let (mut deep_seen, mut k32_single) = (0, 0);
        for depth in Depth::ALL {
            for peak in [false, true] {
                for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
                    for tb in 0..TIMEBASES as u8 {
                        let a = Acq { tb, depth, ch_on, mode: if peak { AcqMode::Peak } else { AcqMode::Sample }, split: 0, seg_choice: 0, lp: 0 };
                        let r = a.regs();
                        let want = match depth {
                            Depth::K4 | Depth::K8 | Depth::S8K | Depth::S16K => false,
                            Depth::K32 => !r.interleave,
                            Depth::K64 => true,
                        };
                        assert_eq!(a.deep(), want, "{a:?} {r:?}");
                        deep_seen += want as u32;
                        k32_single += (depth == Depth::K32 && r.interleave) as u32;
                    }
                }
            }
        }
        assert!(deep_seen > 0 && k32_single > 0);
        // the byte rule at the word edges: exact fit = slot, one more = deep
        let w = |interleave, peak, depth| AcqRegs { ch_enable: 3, sample_div: 1, interleave, depth, pre_len: 0, post_len: 0, mode: if peak { AcqMode::Peak } else { AcqMode::Sample }, seg_log2: 0, lp: 0 };
        for (interleave, peak, fit) in [(false, false, 16384u16), (true, false, 32768), (false, true, 16384), (true, true, 16384)] {
            assert!(!w(interleave, peak, fit).deep() && w(interleave, peak, fit + 1).deep(), "{interleave} {peak} {fit}");
        }
        // the word 0 (65536 samples) only occurs in the sample domain (K64 is always SINGLE): a DUAL word 0 does not
        // exist, so `deep` = `record_bytes() > SLOT_BYTES` needs no case for it (review)
    }

    /// An active PEAK record is in the sample domain (2 samples per element) as SINGLE: trigger sample
    /// N/2 - 32 for K4, K8 and K32.
    #[test]
    fn peak_trig_sample_is_the_sample_domain_one() {
        for depth in [Depth::K4, Depth::K8, Depth::K32] {
            let a = Acq { tb: 15, depth, ch_on: [true, true], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
            assert!(a.peak_active(), "{a:?}");
            assert_eq!(a.sample_dom(), 2);
            assert_eq!(a.trig_sample(), depth.samples() as i32 / 2 - 32, "{a:?}");
            let s = Acq { mode: AcqMode::Sample, ..a };
            assert_eq!((s.sample_dom(), s.trig_sample()), (1, depth.samples() as i32 / 2 - 25), "{s:?}");
        }
        // Peak chosen where inactive (5 ns/div: INTERP, interleave) = the Sample record
        let fast = Acq { tb: 0, depth: Depth::K4, ch_on: [true, false], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!((fast.peak_active(), fast.regs().mode.is_peak(), fast.sample_dom()), (false, false, 2));
        let k4 = Acq { tb: 15, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Peak, split: 0, seg_choice: 0, lp: 0 };
        let mut bus = RegFile::default();
        k4.regs().write(&mut bus);
        assert!(bus.writes().contains(&(0x23, 1)) && bus.writes().contains(&(0x20, 499)), "{:?}", bus.writes());
    }

    /// The low-pass k goes to row 0x23 [7:5] with every mode (Sample, Peak, HiRes; the other fields as without it); 0 = off
    /// writes the ni9 word (docs/32 acq_lp item).
    #[test]
    fn low_pass_k_is_written_to_bits_7_5() {
        for tb in [3u8, 15, 22] {
            for mode in [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes] {
                let base = Acq { tb, depth: Depth::K4, ch_on: [true, true], mode, split: 0, seg_choice: 0, lp: 0 };
                let word = |a: Acq| {
                    let mut bus = RegFile::default();
                    a.regs().write(&mut bus);
                    bus.writes().iter().rev().find(|w| w.0 == 0x23).map(|w| w.1).expect("row 0x23 written")
                };
                for k in 0..=4u8 {
                    assert_eq!(word(Acq { lp: k, ..base }), word(base) | (k as u16) << 5, "tb {tb} {mode:?} k {k}");
                }
            }
        }
    }

    /// HiRes writes k = min(floor(log2(interval in clocks)), 15) into row 0x23 [4:1] and 0 otherwise; 2^k
    /// never exceeds the interval, over every timebase x DUAL / SINGLE; Peak (the PEAK format) writes k = 0, as Peak and
    /// HiRes are one `AcqMode` (docs/46 0x23).
    #[test]
    fn hires_k_never_exceeds_the_interval() {
        let (mut formats, mut nonzero) = ([false; 3], 0);
        for tb in 0..TIMEBASES as u8 {
            for ch_on in [[true, false], [true, true]] {
                for mode in [AcqMode::HiRes, AcqMode::Peak] {
                    let a = Acq { tb, depth: Depth::K4, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                    let r = a.regs();
                    let interval = r.v3_sample_reload() as u64 + 1;
                    let k = r.hires_log2();
                    assert!(1u64 << k <= interval, "{a:?}: 2^{k} > {interval}");
                    assert!(mode == AcqMode::Peak || k == 15 || 1u64 << (k + 1) > interval, "{a:?}: k {k} is not the floor of log2 {interval}");
                    assert!(mode == AcqMode::HiRes || k == 0, "{a:?}: Peak writes no HiRes k");
                    formats[if r.mode.is_peak() { 2 } else if r.interleave { 1 } else { 0 }] = true;
                    nonzero += (k > 0) as u32;
                    let mut bus = RegFile::default();
                    r.write(&mut bus);
                    assert!(bus.writes().contains(&(0x23, r.mode.is_peak() as u16 | (k as u16) << 1)), "{a:?}: {:?}", bus.writes());
                    // off: row 0x23 = peak alone
                    let off = Acq { mode: AcqMode::Sample, ..a }.regs();
                    assert_eq!(off.hires_log2(), 0, "{a:?}");
                }
            }
        }
        assert!(formats == [true; 3] && nonzero > 10, "{formats:?} {nonzero}");
        // 125 MSa/s x 2 s/div: the interval is huge, k saturates at 15
        let slow = Acq { tb: TIMEBASES as u8 - 1, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::HiRes, split: 0, seg_choice: 0, lp: 0 };
        assert_eq!(slow.regs().hires_log2(), 15);
    }

    #[test]
    fn acq_write_order() {
        let mut bus = RegFile::default();
        Acq { tb: 34, depth: Depth::K4, ch_on: [true, true], mode: AcqMode::Sample, split: 0, seg_choice: 0, lp: 0 }.regs().write(&mut bus);
        // reload = 500_000_000 - 1 = 0x1DCD_64FF (low word first, the high word commits), PEAK 0.
        assert_eq!(
            bus.writes(),
            [(addr::CH_ENABLE, 3), (addr::SAMPLE_RELOAD_LO, 0x64FF), (addr::SAMPLE_RELOAD_HI, 0x1DCD), (addr::INTERLEAVE, 0),
             (addr::PEAK, 0), (addr::DEPTH, 4000), (addr::SEG_LOG2, 0), (addr::PRE_LEN_LO, 2015), (addr::PRE_LEN_HI, 0),
             (addr::POST_LEN_LO, 2017), (addr::POST_LEN_HI, 0)]
        );
    }

    #[test]
    fn trig_write_order() {
        let mut bus = RegFile::default();
        Trig { source: 1, slope: Slope::Rising, sweep: Sweep::Auto, relative: false, level: 0, qual: TrigQual::EDGE }.regs().write(&mut bus);
        // edge default: time index 0 = 20 ns = 3 clocks, holdoff off, type 0 last
        assert_eq!(bus.writes(), [(0x37, 0), (0x38, (-12i16) as u16), (0x34, 0), (0x31, 1), (0x32, 0), (0x33, 0),
                                  (0x39, 3), (0x3A, 0), (0x3B, 0), (0x3C, 0), (0x3F, 0)]);
        // Pulse width shorter than 20 s (2.5e9 clocks = 0x9502_F900), holdoff 1 us (125 clocks)
        let mut bus = RegFile::default();
        let qual = TrigQual { kind: TrigKind::Pulse, shorter: true, time: TRIG_TIMES as u8 - 1, band: 0, holdoff: 6, ..TrigQual::EDGE };
        Trig { source: 0, slope: Slope::Falling, sweep: Sweep::Normal, relative: false, level: 0, qual }.regs().write(&mut bus);
        assert_eq!(bus.writes()[6..], [(0x39, 0xF900), (0x3A, 0x9502), (0x3B, 125), (0x3C, 0), (0x3F, 1 | 8)]);
    }

    /// The serial type writes the decode setup's rows before the type word; the one-lane source / slope /
    /// bit period replace the edge ones; I2C also writes the other channel's thresholds.
    #[test]
    fn serial_rows_are_written_before_the_type() {
        use crate::decode_menu::{self as dm, Protocol};
        use crate::serial_rows::serial_rows;
        // A recording bus instead of the RegFile: the order of every write counts.
        #[derive(Default)]
        struct Rec(std::vec::Vec<(u8, u16)>);
        impl regs::Bus for Rec {
            fn write_raw(&mut self, reg: u8, value: u16) {
                self.0.push((reg, value));
            }
            fn read_raw(&mut self, _reg: u8) -> u16 {
                0
            }
        }
        let uart = dm::DEFAULT;
        let sv = |id: u32| crate::serial_rows::SerialValue { id, ..Default::default() };
        let qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial(sv(0xA7), uart, false);
        let mut bus = Rec::default();
        Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 0, qual }.regs().write(&mut bus);
        let r = serial_rows(uart, 0xA7);
        let w = &bus.0;
        assert_eq!(w[w.len() - 4..], [(addr::SER_PATTERN, r.pattern as u16), (addr::SER_MASK, r.mask as u16), (addr::SER_CFG, r.cfg), (addr::TRIG_TYPE, 6)]);
        assert!(w.contains(&(0x39, r.period as u16)) && w.contains(&(0x32, 1))); // falling start edge
        assert_eq!(w.iter().filter(|x| matches!(x.0, 0x31 | 0x32 | 0x35..=0x38)).count(), 4); // one lane: one channel's rows
        let i2c = dm::with_protocol(uart, Protocol::I2c);
        let qual = qual.with_serial(crate::serial_rows::SerialValue { id: 0x28, rw: Some(false), ..Default::default() }, i2c, false);
        let mut bus = Rec::default();
        Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 0, qual }.regs().write(&mut bus);
        assert_eq!(bus.0.iter().filter(|x| matches!(x.0, 0x31 | 0x32 | 0x35..=0x38)).count(), 6, "{:?}", bus.0);
        // every other type writes none of the serial rows
        let mut bus = Rec::default();
        Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 0, qual: TrigQual::EDGE }.regs().write(&mut bus);
        assert!(bus.0.iter().all(|x| !matches!(x.0, addr::SER_PATTERN | addr::SER_MASK | addr::SER_CFG)));
        // v1 rows write none of the v2 rows; rows built for engine v2 write [63:16] and cfg2 last
        let mut bus = Rec::default();
        write_serial(&mut bus, &serial_rows(uart, 0xA7));
        assert!(bus.0.iter().all(|x| x.0 != addr::SER_CFG2 && !SER_WORDS_2.contains(&x.0)));
        let can = dm::with_protocol(uart, Protocol::Can);
        let v = crate::serial_rows::SerialValue { id: 0x0F83_E0F5, ext: true, data: Some(0x5A), rw: None };
        let r = crate::serial_rows::serial_rows_for(can, v, true).unwrap();
        let mut bus = Rec::default();
        write_serial(&mut bus, &r);
        let word = |sh: u32| move |w: u64| (w >> sh) as u16;
        assert_eq!(
            bus.0,
            [
                (addr::SER_PATTERN, r.pattern as u16),
                (addr::SER_MASK, r.mask as u16),
                (addr::SER_CFG, r.cfg),
                (addr::SER_PATTERN_1, word(16)(r.pattern)),
                (addr::SER_PATTERN_2, word(32)(r.pattern)),
                (addr::SER_PATTERN_3, word(48)(r.pattern)),
                (addr::SER_MASK_1, word(16)(r.mask)),
                (addr::SER_MASK_2, word(32)(r.mask)),
                (addr::SER_MASK_3, word(48)(r.mask)),
                (addr::SER_CFG2, r.cfg2)
            ]
        );
        assert_eq!((r.samples(), r.cfg2), (47, 46 >> 4 | 1 << 2));
    }

    /// CAN needs the image's engine v2 (caps [3]): the std ID writes the destuffed layout (0x4B destuff = 1) and an
    /// image without it builds no CAN rows (the v1 stuffed rows are gone, F4-MCU-CAN).
    #[test]
    fn can_needs_the_image_engine() {
        use crate::decode_menu::{self as dm, Protocol};
        #[derive(Default)]
        struct Rec(std::vec::Vec<(u8, u16)>);
        impl regs::Bus for Rec {
            fn write_raw(&mut self, reg: u8, value: u16) {
                self.0.push((reg, value));
            }
            fn read_raw(&mut self, _reg: u8) -> u16 {
                0
            }
        }
        let can = dm::with_protocol(dm::DEFAULT, Protocol::Can);
        let v = crate::serial_rows::SerialValue { id: 0x100, ..Default::default() };
        let run = |v2: bool| {
            let qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial(v, can, v2);
            let mut bus = Rec::default();
            Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 0, qual }.regs().write(&mut bus);
            bus.0
        };
        assert_eq!(crate::serial_rows::serial_rows_for(can, v, false), None);
        let w = run(true);
        let cfg2 = w.iter().find(|x| x.0 == addr::SER_CFG2).expect("v2 writes ser_cfg2").1;
        assert_eq!(cfg2 & 1 << 2, 1 << 2, "destuff");
    }

    /// The written rows drive the bit-true trigger model (fpga_model::trigger): a 10-clock pulse fires a
    /// pulse-width trigger "longer than 50 ns" (6 clocks) at the beat that ends it, and not "shorter than 50 ns".
    #[test]
    fn trig_rows_drive_the_trigger_model() {
        use fpga_model::trigger::{TrigModel, TrigSettings};
        for (shorter, want) in [(false, Some(30)), (true, None)] {
            let qual = TrigQual { kind: TrigKind::Pulse, shorter, time: 1, band: 0, holdoff: 0, ..TrigQual::EDGE };
            let mut bus = RegFile::default();
            Trig { source: 0, slope: Slope::Rising, sweep: Sweep::Normal, relative: false, level: 0, qual }.regs().write(&mut bus);
            let w = |a: u8| bus.writes().iter().rev().find(|x| x.0 == a).map(|x| x.1).unwrap_or(0);
            let s = TrigSettings::from_rows(w(0x3F), (w(0x3A) as u32) << 16 | w(0x39) as u32, (w(0x3C) as u32) << 16 | w(0x3B) as u32,
                                            w(0x31), w(0x32), [w(0x35), w(0x37)], [w(0x36), w(0x38)], false);
            assert_eq!((s.time, s.kind, s.shorter), (6, 1, shorter));
            let mut m = TrigModel::new();
            let mut ev = None;
            for t in 0..60 {
                let x = if (20..30).contains(&t) { 50 } else { -50 };
                if let Some(e) = m.clock(&s, x, x, t >= 10, false, t == 0) { // arm after the settings settle (start: rows, then arm)
                    assert!(ev.is_none() && !e.forced, "{e:?}");
                    ev = Some(e.idx);
                }
            }
            assert_eq!(ev, want, "shorter {shorter}");
        }
    }
}
