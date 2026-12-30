//! The bus sequences of `scope_core::acq`; the model and the pure parts are in that module.
use scope_core::acq::*;
use scope_core::channel::ChannelId;

use crate::regs;

use crate::Bus;

impl crate::WriteRegs for AcqRegs {
    /// Write order: channels, rate, then the record shape (the record contract; the FPGA takes it
    /// over at the next arm). The reload interval is written instead of SAMPLE_DIV
    /// (sample_reload).
    fn write<B: Bus>(&self, bus: &mut B) {
        bus.set(regs::CH_ENABLE, self.ch_enable);
        regs::SAMPLE_RELOAD.write(bus, self.sample_reload());
        bus.set(regs::INTERLEAVE, u16::from(self.interleave));
        bus.set(
            regs::PEAK,
            regs::peak::pack(
                u16::from(self.mode.is_peak()),
                u16::from(self.hires_log2()),
                u16::from(self.lp),
            ),
        ); // [0] peak, [4:1] hires_log2, [7:5] acq_lp
        bus.set(regs::SEQUENCE, u16::from(self.seg_log2 > 0));
        bus.set(regs::RING_LOG2, u16::from(self.ring_log2()));
        bus.set(regs::PRE, self.pre);
        bus.set(regs::POST, self.post);
    }
}

impl crate::WriteRegs for TrigRegs {
    /// Thresholds before source/slope so the new edge never sees the old channel's levels; sweep;
    /// then the time and the holdoff (low word first, the high word commits) and the type word
    /// LAST, so a new type never runs on the old time. Written at a start only (a change restarts
    /// the acquisition: Setup inequality); `Acquire::follow_trig` alone writes the thresholds
    /// between two starts.
    ///
    /// With the serial type the rows come from the decode setup (`serial_rows::trigger_rows`, CAN
    /// with its stuff-bit framing): the source is the decode input (the data lane for I2C / SPI),
    /// the slope the start edge, `trig_time` the bit period; I2C / SPI take the other channel as
    /// the clock with the same thresholds (DECISION: one trigger level; the clock channel has its
    /// own rows 0x35-0x38). Pattern, mask and cfg go before the type word, like the time.
    fn write<B: Bus>(&self, bus: &mut B) {
        let serial = serial_rows_of(self);
        let source = write_thresholds(bus, self, serial.as_ref());
        bus.set(regs::TRIG_LEVEL_MODE, self.level_mode);
        bus.set(regs::TRIG_SOURCE, source);
        bus.set(regs::TRIG_SLOPE, serial.map_or(self.slope, |r| u16::from(!r.rising)));
        bus.set(regs::TRIG_SWEEP, self.sweep);
        regs::TRIG_TIME.write(bus, serial.map_or(self.time, |r| r.period));
        regs::TRIG_HOLDOFF.write(bus, self.holdoff);
        if let Some(r) = serial {
            write_serial(bus, &r);
        }
        bus.set(regs::TRIG_TYPE, self.kind);
    }
}

/// The serial rows of `t` (None for every other type): `serial_rows::trigger_rows` of its decode
/// setup and value.
#[cfg_attr(target_os = "none", optimize(size))] // per start and moved threshold
fn serial_rows_of(t: &TrigRegs) -> Option<scope_core::serial_rows::SerialRows> {
    (regs::trig_type::TYPE.get(t.kind) == u16::from(scope_core::serial_rows::TRIG_TYPE_SERIAL))
        .then(|| scope_core::serial_rows::trigger_rows(t.decode.get(), t.serial.value()))
}

/// I2C / SPI have a clock lane (the other channel); async serial types and others have none.
fn has_clock_lane(serial: Option<&scope_core::serial_rows::SerialRows>) -> bool {
    serial.is_some_and(|r| regs::ser_cfg::MODE.get(r.cfg) != scope_core::serial_rows::MODE_ASYNC)
}

/// The trigger `t` reads the other channel against its thresholds: as the clock lane of I2C / SPI
/// or for the level qualifier of the edge type.
fn uses_other_channel(t: &TrigRegs, serial: Option<&scope_core::serial_rows::SerialRows>) -> bool {
    has_clock_lane(serial) || regs::trig_type::QUAL_ON.get(t.kind) != 0
}

/// The threshold rows of the trigger `t` (`serial`: its `serial_rows_of`), returning the source row
/// value: the one home of the channel rule, for the start (`TrigRegs::write`) and the mean follow
/// (`write_trig_levels`). The words go to the source channel (with the serial type the decode
/// input, for I2C / SPI the data lane); a used other channel (`uses_other_channel`) gets the same
/// level in words placed for its own mean (`clock_hi` / `clock_lo`), because the FPGA offsets each
/// lane's words by that lane's own mean (the `_thresholds` of the fpga trigger).
fn write_thresholds<B: Bus>(
    bus: &mut B,
    t: &TrigRegs,
    serial: Option<&scope_core::serial_rows::SerialRows>,
) -> u16 {
    let source = serial.map_or(t.source, |r| u16::from(r.source_ch2));
    let ch = ChannelId::of(source == 1);
    write_levels(bus, ch, [t.hi, t.lo]);
    if uses_other_channel(t, serial) {
        write_levels(bus, ch.other(), [t.clock_hi, t.clock_lo]);
    }
    source
}

/// The thresholds a start writes for the started `trig` with the running `means` of both channels
/// and the codes `top_code`, written again between two starts (`Acquire::follow_trig`).
pub(crate) fn write_trig_levels<B: Bus>(
    bus: &mut B,
    trig: &scope_core::acq::Trig,
    top_code: i16,
    means: [i16; 2],
) {
    let t = trig.regs_within(top_code, means);
    write_thresholds(bus, &t, serial_rows_of(&t).as_ref());
}

/// Whether the words `write_trig_levels` writes for `means` differ by more than `MEAN_DEAD_BAND`
/// from those for the `placed` means: on the source channel, and on the other channel's words where
/// the trigger uses them (`uses_other_channel`).
pub(crate) fn trig_levels_moved(
    trig: &scope_core::acq::Trig,
    top_code: i16,
    placed: [i16; 2],
    means: [i16; 2],
) -> bool {
    let [p, n] = [placed, means].map(|m| trig.regs_within(top_code, m));
    let far = |a: [u16; 2], b: [u16; 2]| {
        (0..2).any(|k| {
            (i32::from(a[k] as i8) - i32::from(b[k] as i8)).abs() > i32::from(MEAN_DEAD_BAND)
        })
    };
    far([p.hi, p.lo], [n.hi, n.lo])
        || (uses_other_channel(&n, serial_rows_of(&n).as_ref())
            && far([p.clock_hi, p.clock_lo], [n.clock_hi, n.clock_lo]))
}

/// The upper and lower threshold of source channel `ch`.
pub(crate) fn write_levels<B: Bus>(bus: &mut B, ch: ChannelId, [hi, lo]: [u16; 2]) {
    bus.set(regs::TRIG_HI_CH[ch.index()], hi);
    bus.set(regs::TRIG_LO_CH[ch.index()], lo);
}

/// The serial trigger rows of `r`: pattern, mask, then the config. Every word every time (0 for a
/// one-frame value), so no word of a longer frame stays.
pub(crate) fn write_serial<B: Bus>(bus: &mut B, r: &scope_core::serial_rows::SerialRows) {
    regs::SER_PATTERN.write(bus, r.pattern);
    regs::SER_MASK.write(bus, r.mask);
    bus.set(regs::SER_CFG, r.cfg);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::WriteRegs;
    use fpga_model::RegFile;
    use regs::addr;
    use scope_core::timebase::Tb;

    /// The nine writes of `write_serial`: pattern and mask words from 0x40 on, then the config.
    fn serial_writes(r: &scope_core::serial_rows::SerialRows) -> std::vec::Vec<(u8, u16)> {
        let words =
            |row: u8, value: u64| (0..4u8).map(move |k| (row + k, (value >> (16 * k)) as u16));
        words(addr::SER_PATTERN_0, r.pattern)
            .chain(words(addr::SER_MASK_0, r.mask))
            .chain([(addr::SER_CFG, r.cfg)])
            .collect()
    }

    /// Deep-depth K64 = the rule with one channel, SINGLE (INTERLEAVE 1: 250 MSa/s interleave or
    /// packed SINGLE) at every timebase; 32768 elements round the whole ring (ring_log2 0), the
    /// trigger element in the middle: 16384 before it, 16383 after it; at most 60000 samples on
    /// screen (12 div).
    #[test]
    fn k64_single_at_every_timebase() {
        let mut most = 0;
        for tb in Tb::ALL {
            for ch_on in [[true, false], [false, true]] {
                let a = Acq {
                    tb,
                    depth: Depth::K64,
                    ch_on,
                    mode: AcqMode::Sample,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                let r = a.derive().regs;
                assert_eq!(a.derive().rate_index, fit_rate_index(65536, tb, true), "{a:?}");
                assert!(r.interleave && !r.mode.is_peak(), "{a:?}");
                assert_eq!(
                    (r.samples, r.ring_log2(), r.pre, r.post),
                    (65536, 0, 16384, 16383),
                    "{a:?}"
                );
                assert_eq!(
                    scope_core::window::Fmt::of(&a),
                    scope_core::window::Fmt::Single,
                    "{a:?}"
                );
                let on_screen =
                    12 * u128::from(a.tb.ns()) * u128::from(a.derive().rate_milli_sps())
                        / 1_000_000_000_000;
                assert!(on_screen <= 60_000, "{a:?}: {on_screen}");
                most = most.max(on_screen);
            }
        }
        assert_eq!(most, 60_000);
        // 20 us/div = 250 MSa/s interleave (reload 0), 1 ms/div = 5 MSa/s packed SINGLE (reload 24)
        let at = |tb| Acq {
            tb,
            depth: Depth::K64,
            ch_on: [true, false],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(
            (at(Tb::Us20).derive().rate_milli_sps(), at(Tb::Us20).derive().regs.sample_reload()),
            (250_000_000_000, 0)
        );
        assert_eq!(
            (at(Tb::Ms1).derive().rate_milli_sps(), at(Tb::Ms1).derive().regs.sample_reload()),
            (5_000_000_000, 24)
        );
    }

    /// The deep predicate over every depth x Peak x channel count x timebase: a record is deep when
    /// it does not fit half the store (scope-core `deep_is_the_record_bytes_rule` has the byte
    /// edges): K4 / K8 / S8K / S16K never (S16K fits a slot exactly in DUAL, SINGLE and PEAK), K32
    /// in DUAL and PEAK but not in SINGLE (32768 samples = one slot), K64 always.
    #[test]
    fn deep_at_every_setting() {
        let (mut deep_seen, mut k32_single) = (0, 0);
        for depth in Depth::ALL {
            for peak in [false, true] {
                for ch_on in [[true, true], [true, false], [false, true], [false, false]] {
                    for tb in Tb::ALL {
                        let a = Acq {
                            tb,
                            depth,
                            ch_on,
                            mode: if peak { AcqMode::Peak } else { AcqMode::Sample },
                            split: 0,
                            seg_choice: 0,
                            lp: 0,
                        };
                        let r = a.derive().regs;
                        let want = match depth {
                            Depth::K4 | Depth::K8 | Depth::S8K | Depth::S16K => false,
                            Depth::K32 => !r.interleave,
                            Depth::K64 => true,
                        };
                        assert_eq!(a.derive().deep(), want, "{a:?} {r:?}");
                        deep_seen += u32::from(want);
                        k32_single += u32::from(depth == Depth::K32 && r.interleave);
                    }
                }
            }
        }
        // the HDS2202 has no SINGLE record
        assert!(deep_seen > 0 && (k32_single > 0) != crate::tests::is_hds2202());
    }

    /// An active PEAK record is in the sample domain (2 samples per element) as SINGLE: trigger
    /// sample N/2 for K4, K8 and K32, as in DUAL.
    #[test]
    fn peak_trig_sample_is_the_sample_domain_one() {
        for depth in [Depth::K4, Depth::K8, Depth::K32] {
            let a = Acq {
                tb: Tb::Us500,
                depth,
                ch_on: [true, true],
                mode: AcqMode::Peak,
                split: 0,
                seg_choice: 0,
                lp: 0,
            };
            assert!(a.derive().peak_active(), "{a:?}");
            assert_eq!(a.derive().sample_dom(), 2);
            assert_eq!(a.derive().trig_sample, depth.samples() as i32 / 2, "{a:?}");
            let s = Acq { mode: AcqMode::Sample, ..a };
            assert_eq!(
                (s.derive().sample_dom(), s.derive().trig_sample),
                (1, depth.samples() as i32 / 2),
                "{s:?}"
            );
        }
        // Peak chosen where inactive (5 ns/div: INTERP) = the Sample record: SINGLE, on the HDS2202
        // DUAL
        let sample_dom = if crate::tests::is_hds2202() { 1 } else { 2 };
        let fast = Acq {
            tb: Tb::Ns5,
            depth: Depth::K4,
            ch_on: [true, false],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(
            (
                fast.derive().peak_active(),
                fast.derive().regs.mode.is_peak(),
                fast.derive().sample_dom()
            ),
            (false, false, sample_dom)
        );
        let k4 = Acq {
            tb: Tb::Us500,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Peak,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        let mut bus = RegFile::default();
        k4.derive().regs.write(&mut bus);
        assert!(
            bus.writes().contains(&(0x23, 1)) && bus.writes().contains(&(0x20, 499)),
            "{:?}",
            bus.writes()
        );
    }

    /// The low-pass k goes to row 0x23 [7:5] with every mode (Sample, Peak, HiRes; the other fields
    /// as without it); 0 = off writes the word without the filter.
    #[test]
    fn low_pass_k_is_written_to_bits_7_5() {
        for tb in [Tb::Ns50, Tb::Us500, Tb::Ms100] {
            for mode in [AcqMode::Sample, AcqMode::Peak, AcqMode::HiRes] {
                let base = Acq {
                    tb,
                    depth: Depth::K4,
                    ch_on: [true, true],
                    mode,
                    split: 0,
                    seg_choice: 0,
                    lp: 0,
                };
                let word = |a: Acq| {
                    let mut bus = RegFile::default();
                    a.derive().regs.write(&mut bus);
                    bus.writes()
                        .iter()
                        .rev()
                        .find(|w| w.0 == 0x23)
                        .map(|w| w.1)
                        .expect("row 0x23 written")
                };
                for k in 0..=4u8 {
                    assert_eq!(
                        word(Acq { lp: k, ..base }),
                        word(base) | u16::from(k) << 5,
                        "tb {tb:?} {mode:?} k {k}"
                    );
                }
            }
        }
    }

    /// HiRes writes k = min(floor(log2(interval in clocks)), 15) into row 0x23 [4:1] and 0
    /// otherwise; 2^k never exceeds the interval, over every timebase x DUAL / SINGLE; Peak (the
    /// PEAK format) writes k = 0, as Peak and HiRes are one `AcqMode` (the register map 0x23).
    #[test]
    fn hires_k_never_exceeds_the_interval() {
        let (mut formats, mut nonzero) = ([false; 3], 0);
        for tb in Tb::ALL {
            for ch_on in [[true, false], [true, true]] {
                for mode in [AcqMode::HiRes, AcqMode::Peak] {
                    let a =
                        Acq { tb, depth: Depth::K4, ch_on, mode, split: 0, seg_choice: 0, lp: 0 };
                    let r = a.derive().regs;
                    let interval = u64::from(r.sample_reload()) + 1;
                    let k = r.hires_log2();
                    assert!(1u64 << k <= interval, "{a:?}: 2^{k} > {interval}");
                    assert!(
                        mode == AcqMode::Peak || k == 15 || 1u64 << (k + 1) > interval,
                        "{a:?}: k {k} is not the floor of log2 {interval}"
                    );
                    assert!(mode == AcqMode::HiRes || k == 0, "{a:?}: Peak writes no HiRes k");
                    formats[if r.mode.is_peak() {
                        2
                    } else if r.interleave {
                        1
                    } else {
                        0
                    }] = true;
                    nonzero += u32::from(k > 0);
                    let mut bus = RegFile::default();
                    r.write(&mut bus);
                    assert!(
                        bus.writes()
                            .contains(&(0x23, u16::from(r.mode.is_peak()) | u16::from(k) << 1)),
                        "{a:?}: {:?}",
                        bus.writes()
                    );
                    // off: row 0x23 = peak alone
                    let off = Acq { mode: AcqMode::Sample, ..a }.derive().regs;
                    assert_eq!(off.hires_log2(), 0, "{a:?}");
                }
            }
        }
        // the HDS2202 has no SINGLE record
        let want = [true, !crate::tests::is_hds2202(), true];
        assert!(formats == want && nonzero > 10, "{formats:?} {nonzero}");
        // 125 MSa/s x 2 s/div: the interval is huge, k saturates at 15
        let slow = Acq {
            tb: Tb::SLOWEST,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::HiRes,
            split: 0,
            seg_choice: 0,
            lp: 0,
        };
        assert_eq!(slow.derive().regs.hires_log2(), 15);
    }

    #[test]
    fn acq_write_order() {
        let mut bus = RegFile::default();
        Acq {
            tb: Tb::S1000,
            depth: Depth::K4,
            ch_on: [true, true],
            mode: AcqMode::Sample,
            split: 0,
            seg_choice: 0,
            lp: 0,
        }
        .derive()
        .regs
        .write(&mut bus);
        // The record contract: a normal record has two rings in turn (ring_log2 1), whatever its
        // length; the trigger element is one of the 4000: 2000 before it, 1999 after it. reload =
        // 500_000_000 - 1 = 0x1DCD_64FF (low word first, the high word commits), PEAK 0.
        assert_eq!(
            bus.writes(),
            [
                (addr::CH_ENABLE, 3),
                (addr::SAMPLE_RELOAD_LO, 0x64FF),
                (addr::SAMPLE_RELOAD_HI, 0x1DCD),
                (addr::INTERLEAVE, 0),
                (addr::PEAK, 0),
                (addr::SEQUENCE, 0),
                (addr::RING_LOG2, 1),
                (addr::PRE, 2000),
                (addr::POST, 1999)
            ]
        );
    }

    /// The SWEEP row (TRIG_SWEEP) takes the enum's number as it is: Auto 0, Normal 1, Single 2.
    #[test]
    fn trig_sweep_row_is_the_enum_number() {
        for (sweep, row) in [(Sweep::Auto, 0), (Sweep::Normal, 1), (Sweep::Single, 2)] {
            let mut bus = RegFile::default();
            Trig {
                source: scope_core::channel::ChannelId::Ch1,
                slope: Slope::Rising,
                sweep,
                relative: false,
                level: 0,
                hyst: [scope_core::acq::Hyst::full(10, false); 2],
                qual: TrigQual::EDGE,
                decode: scope_core::decode::menu::PackedOptions::ZERO,
            }
            .regs()
            .write(&mut bus);
            assert!(bus.writes().contains(&(addr::TRIG_SWEEP, row)), "{sweep:?}");
        }
    }

    #[test]
    fn trig_write_order() {
        let mut bus = RegFile::default();
        Trig {
            source: scope_core::channel::ChannelId::Ch2,
            slope: Slope::Rising,
            sweep: Sweep::Auto,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: scope_core::decode::menu::PackedOptions::ZERO,
        }
        .regs()
        .write(&mut bus);
        // edge default: time index 0 = 20 ns = 3 clocks, holdoff off, type 0 last
        assert_eq!(
            bus.writes(),
            [
                (0x37, 0),
                (0x38, (-12i16) as u16),
                (0x34, 0),
                (0x31, 1),
                (0x32, 0),
                (0x33, 0),
                (0x39, 3),
                (0x3A, 0),
                (0x3B, 0),
                (0x3C, 0),
                (0x3F, 0)
            ]
        );
        // Pulse width shorter than 20 s (2.5e9 clocks = 0x9502_F900), holdoff 1 us (125 clocks)
        let mut bus = RegFile::default();
        let qual = TrigQual {
            kind: TrigKind::Pulse,
            shorter: true,
            time: TRIG_TIMES as u8 - 1,
            band: 0,
            holdoff: 6,
            ..TrigQual::EDGE
        };
        Trig {
            source: scope_core::channel::ChannelId::Ch1,
            slope: Slope::Falling,
            sweep: Sweep::Normal,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual,
            decode: scope_core::decode::menu::PackedOptions::ZERO,
        }
        .regs()
        .write(&mut bus);
        assert_eq!(
            bus.writes()[6..],
            [(0x39, 0xF900), (0x3A, 0x9502), (0x3B, 125), (0x3C, 0), (0x3F, 1 | 8)]
        );
    }

    /// The serial type writes the decode setup's rows before the type word; the one-lane source /
    /// slope / bit period replace the edge ones; I2C also writes the other channel's thresholds.
    #[test]
    fn serial_rows_are_written_before_the_type() {
        use scope_core::decode::menu::{self as dm, Protocol};
        use scope_core::serial_rows::serial_rows;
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
        let sv = |id: u32| scope_core::serial_rows::SerialValue { id, ..Default::default() };
        let qual =
            TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial_value(sv(0xA7));
        let mut bus = Rec::default();
        Trig {
            source: scope_core::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual,
            decode: scope_core::decode::menu::PackedOptions::new(uart),
        }
        .regs()
        .write(&mut bus);
        let r = serial_rows(uart, 0xA7);
        let w = &bus.0;
        // a one-frame value: pattern / mask [63:16] are written as 0; the type word follows
        assert_eq!((r.pattern >> 16, r.mask >> 16), (0, 0));
        assert_eq!(w[w.len() - 10..w.len() - 1], serial_writes(&r));
        assert_eq!(w[w.len() - 1], (addr::TRIG_TYPE, 6));
        // falling start edge
        assert!(w.contains(&(0x39, r.period as u16)) && w.contains(&(0x32, 1)));
        // one lane: one channel's rows
        assert_eq!(w.iter().filter(|x| matches!(x.0, 0x31 | 0x32 | 0x35..=0x38)).count(), 4);
        let i2c = dm::with_protocol(uart, Protocol::I2c);
        let qual = qual.with_serial_value(scope_core::serial_rows::SerialValue {
            id: 0x28,
            rw: scope_core::acq::ReadWrite::Write,
            ..Default::default()
        });
        let mut bus = Rec::default();
        Trig {
            source: scope_core::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual,
            decode: scope_core::decode::menu::PackedOptions::new(i2c),
        }
        .regs()
        .write(&mut bus);
        assert_eq!(
            bus.0.iter().filter(|x| matches!(x.0, 0x31 | 0x32 | 0x35..=0x38)).count(),
            6,
            "{:?}",
            bus.0
        );
        // every other type writes none of the serial rows
        let mut bus = Rec::default();
        Trig {
            source: scope_core::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual: TrigQual::EDGE,
            decode: scope_core::decode::menu::PackedOptions::ZERO,
        }
        .regs()
        .write(&mut bus);
        assert!(bus.0.iter().all(|x| !matches!(x.0, addr::SER_PATTERN_0..=addr::SER_CFG)));
        // a long frame: every word carries bits
        let can = dm::with_protocol(uart, Protocol::Can);
        let v = scope_core::serial_rows::SerialValue {
            id: 0x0F83_E0F5,
            ext: true,
            data: Some(0x5A),
            rw: scope_core::acq::ReadWrite::Either,
        };
        let r = scope_core::serial_rows::trigger_rows(can, v);
        let mut bus = Rec::default();
        write_serial(&mut bus, &r);
        assert_eq!(bus.0, serial_writes(&r));
        assert_eq!(
            (r.samples(), regs::ser_cfg::FRAMING.get(r.cfg)),
            (47, scope_core::serial_rows::FRAMING_CAN)
        );
    }

    /// A CAN standard ID writes the CAN framing (0x48 [14:13] = 1).
    #[test]
    fn can_writes_the_can_framing() {
        use scope_core::decode::menu::{self as dm, Protocol};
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
        let v = scope_core::serial_rows::SerialValue { id: 0x100, ..Default::default() };
        let qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE }.with_serial_value(v);
        let mut bus = Rec::default();
        Trig {
            source: scope_core::channel::ChannelId::Ch1,
            slope: Slope::Rising,
            sweep: Sweep::Normal,
            relative: false,
            level: 0,
            hyst: [scope_core::acq::Hyst::full(10, false); 2],
            qual,
            decode: scope_core::decode::menu::PackedOptions::new(can),
        }
        .regs()
        .write(&mut bus);
        let cfg =
            bus.0.iter().find(|x| x.0 == addr::SER_CFG).expect("a serial start writes ser_cfg").1;
        assert_eq!(regs::ser_cfg::FRAMING.get(cfg), scope_core::serial_rows::FRAMING_CAN);
    }

    /// The written rows drive the trigger model (fpga_model::trigger): a 10-clock pulse fires a
    /// pulse-width trigger "longer than 50 ns" (6 clocks) at the beat that ends it, and not
    /// "shorter than 50 ns".
    #[test]
    fn trig_rows_drive_the_trigger_model() {
        use fpga_model::trigger::{TrigModel, TrigRows, TrigSettings};
        for (shorter, want) in [(false, Some(30)), (true, None)] {
            let qual = TrigQual {
                kind: TrigKind::Pulse,
                shorter,
                time: 1,
                band: 0,
                holdoff: 0,
                ..TrigQual::EDGE
            };
            let mut bus = RegFile::default();
            Trig {
                source: scope_core::channel::ChannelId::Ch1,
                slope: Slope::Rising,
                sweep: Sweep::Normal,
                relative: false,
                level: 0,
                hyst: [scope_core::acq::Hyst::full(10, false); 2],
                qual,
                decode: scope_core::decode::menu::PackedOptions::ZERO,
            }
            .regs()
            .write(&mut bus);
            let w = |a: u8| bus.writes().iter().rev().find(|x| x.0 == a).map(|x| x.1).unwrap_or(0);
            let rows = TrigRows {
                type_word: w(0x3F),
                time: u32::from(w(0x3A)) << 16 | u32::from(w(0x39)),
                holdoff: u32::from(w(0x3C)) << 16 | u32::from(w(0x3B)),
                source: w(0x31),
                slope: w(0x32),
                hi: [w(0x35), w(0x37)],
                lo: [w(0x36), w(0x38)],
            };
            let s = TrigSettings::from_rows(rows, false);
            assert_eq!((s.time, s.kind, s.shorter), (6, 1, shorter));
            let mut m = TrigModel::new();
            let mut ev = None;
            for t in 0..60 {
                let x = if (20..30).contains(&t) { 50 } else { -50 };
                if let Some(e) = m.clock(&s, x, x, t >= 10, false, t == 0) {
                    // arm after the settings settle (start: rows, then arm)
                    assert!(ev.is_none() && !e.forced, "{e:?}");
                    ev = Some(e.idx);
                }
            }
            assert_eq!(ev, want, "shorter {shorter}");
        }
    }
}
