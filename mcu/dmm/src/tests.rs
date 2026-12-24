//! Host tests of the DMM chip model: frame reader, decode, plans, range names, overload.
use super::*;

fn frame(payload: &[u8]) -> Vec<u8> {
    let mut v = b"f ".to_vec();
    v.extend_from_slice(payload);
    v.extend_from_slice(b"\r\n");
    v
}

fn feed(r: &mut Reader, bytes: &[u8]) -> Vec<Event> {
    bytes.iter().filter_map(|&b| r.push(b)).collect()
}

/// payload b1..b7
fn pl(code: u8, range: u8, count: u16, b4: u8, b5: u8, b6: u8, b7: u8) -> [u8; 7] {
    let c = count.to_be_bytes();
    [code << 4 | range, c[0], c[1], b4, b5, b6, b7]
}

// ---------------------------------------------------------------- reader

#[test]
fn reader_frames_at_any_alignment() {
    let p = pl(3, 2, 1234, 0x10, 1, 0, 0);
    for junk in 0..4 {
        let mut r = Reader::new();
        let mut bytes = vec![0x55; junk];
        bytes.extend(frame(&p));
        bytes.extend(frame(&p));
        let ev = feed(&mut r, &bytes);
        assert_eq!(ev.len(), 2, "junk {junk}");
        for e in ev {
            match e {
                Event::Frame(f) => assert_eq!(f.bytes(), &p),
                e => panic!("{e:?}"),
            }
        }
    }
}

#[test]
fn reader_crlf_in_count_is_data() {
    // count 0x0D0A = "\r\n" at payload bytes 2..3
    let p = pl(3, 0, 0x0D0A, 0, 1, 0, 0);
    let mut r = Reader::new();
    let ev = feed(&mut r, &frame(&p));
    assert_eq!(ev, vec![Event::Frame(Payload { bytes: pad(&p), len: 7 })]);
    assert_eq!(decode(&p).unwrap().count, 0x0D0A);
}

fn pad(p: &[u8]) -> [u8; PAYLOAD_MAX] {
    let mut b = [0; PAYLOAD_MAX];
    b[..p.len()].copy_from_slice(p);
    b
}

#[test]
fn reader_start_answers_only_outside_frames() {
    let mut r = Reader::new();
    assert_eq!(feed(&mut r, &[RX_START_OK]), vec![Event::Start(true)]);
    assert_eq!(feed(&mut r, &[RX_START_FAIL]), vec![Event::Start(false)]);
    // 0xBB / 0xEE inside a payload are data
    let p = [0xB2, 0xBB, 0xEE, 0, 1, 0, 0];
    let ev = feed(&mut r, &frame(&p));
    assert_eq!(ev.len(), 1);
    assert!(matches!(ev[0], Event::Frame(_)));
}

#[test]
fn reader_long_payload_kept_up_to_max_then_dropped() {
    let mut r = Reader::new();
    let p12: Vec<u8> = (1..=PAYLOAD_MAX as u8).collect();
    let ev = feed(&mut r, &frame(&p12));
    assert!(matches!(ev[..], [Event::Frame(f)] if f.bytes() == &p12[..]));
    // too long: dropped, the next frame still parses
    let long = vec![0x11; 30];
    let good = pl(0xB, 1, 5, 0, 0, 0, 1);
    let mut bytes = frame(&long);
    bytes.extend(frame(&good));
    let ev = feed(&mut r, &bytes);
    assert!(matches!(ev[..], [Event::Frame(f)] if f.bytes() == &good[..]), "{ev:?}");
}

#[test]
fn reader_short_frame_is_not_ended_early() {
    // "\r\n" as payload bytes 6-7 (b6, b7) is data; the real end follows
    let mut r = Reader::new();
    let mut bytes = b"f ".to_vec();
    bytes.extend_from_slice(&[0x32, 0, 1, 0, 1, b'\r', b'\n']);
    bytes.extend_from_slice(b"\r\n");
    let ev = feed(&mut r, &bytes);
    assert!(matches!(ev[..], [Event::Frame(f)] if f.len == 7), "{ev:?}");
}

// ---------------------------------------------------------------- decode

#[test]
fn decode_voltage() {
    let r = decode(&pl(3, 2, 1234, 0x10, 0x01, 0x20, 0)).unwrap();
    assert_eq!((r.func, r.input, r.unit), (Some(Func::Dcv), Some(Input::V), Unit::V));
    assert_eq!(
        (r.count, r.exp, r.negative, r.auto, r.rel, r.range),
        (1234, 3, false, true, false, 2)
    );
    let r = decode(&pl(1, 0, 500, 0x03, 0x02, 0, 0x40)).unwrap();
    assert_eq!((r.func, r.input, r.unit), (Some(Func::Acv), Some(Input::MilliV), Unit::MilliV));
    assert_eq!((r.exp, r.negative, r.auto, r.rel), (1, true, false, true));
    // DC wins when both bits are set
    assert_eq!(decode(&pl(3, 0, 0, 0, 0x03, 0, 0)).unwrap().func, Some(Func::Dcv));
    // neither: no function
    assert_eq!(decode(&pl(3, 0, 0, 0, 0, 0, 0)).unwrap().func, None);
}

#[test]
fn decode_exp_bits() {
    for (b4, exp) in [
        (0x08, 4),
        (0x10, 3),
        (0x20, 2),
        (0x00, 1),
        (0x18, 4),
        (0x30, 3),
        (0x0c, 4),
        (0x14, 3),
        (0x24, 2),
        (0x44, 1),
    ] {
        assert_eq!(decode(&pl(3, 0, 1, b4, 1, 0, 0)).unwrap().exp, exp, "b4 {b4:#x}");
    }
}

#[test]
fn decode_current() {
    for (code, input, unit) in
        [(5, Input::A, Unit::A), (7, Input::MilliA, Unit::MilliA), (9, Input::MicroA, Unit::MicroA)]
    {
        let r = decode(&pl(code, 0, 1, 0, 0x02, 0, 0)).unwrap();
        assert_eq!((r.func, r.input, r.unit), (Some(Func::Aca), Some(input), unit));
        assert_eq!(decode(&pl(code, 0, 1, 0, 0x01, 0, 0)).unwrap().func, Some(Func::Dca));
    }
}

#[test]
fn decode_res_group() {
    let d = |b4, b6, b7| {
        let r = decode(&pl(0xB, 0, 1, b4, 0, b6, b7)).unwrap();
        (r.func.unwrap(), r.unit)
    };
    assert_eq!(d(0, 0, 0x10), (Func::Ohm, Unit::Ohm));
    assert_eq!(d(0, 0, 0x11), (Func::Ohm, Unit::KOhm));
    assert_eq!(d(0, 0, 0x14), (Func::Ohm, Unit::MOhm));
    // kOhm/MOhm bits only with b7 bit4|bit3, uV/mV bits only in the diode block (a bare kOhm/MOhm
    // bit sets nothing; c3: range 0 -> Ohm from the range)
    assert_eq!(d(0, 0, 0x01), (Func::Ohm, Unit::Ohm));
    assert_eq!(d(0, 0, 0x04), (Func::Ohm, Unit::Ohm));
    assert_eq!(d(0x02, 0, 0x10), (Func::Ohm, Unit::Ohm));
    assert_eq!(d(0, 0x40, 0x10), (Func::Ohm, Unit::Ohm));
    // open-lead frame measured on the device b1 20 97 26 01 20 00 (b4 bit1 set, b7 = 0): not mV; unit from the range
    let r = decode(&[0xB1, 0x20, 0x97, 0x26, 0x01, 0x20, 0x00, 0xAA, 0x55]).unwrap();
    assert_eq!(
        (r.func, r.unit, r.range, r.count, r.exp),
        (Some(Func::Ohm), Unit::KOhm, 1, 8343, 2)
    );
    assert!(r.overload(Variant::default()));
    assert_eq!(d(0, 0, 0x00), (Func::Ohm, Unit::Ohm));
    // c3: b7 = 0 -> unit from the range; b7 unit bits win over the range
    let u = |range, b7| decode(&pl(0xB, range, 1, 0, 0, 0, b7)).unwrap().unit;
    assert_eq!(
        [u(0, 0), u(1, 0), u(3, 0), u(4, 0), u(6, 0), u(7, 0)],
        [Unit::Ohm, Unit::KOhm, Unit::KOhm, Unit::MOhm, Unit::MOhm, Unit::None]
    );
    assert_eq!(u(4, 0x10), Unit::Ohm);
    // diode / continuity keep their own units (no range fallback)
    assert_eq!(decode(&pl(0xB, 2, 1, 0, 0, 0, 0x02)).unwrap().unit, Unit::V);
    assert_eq!(d(0, 0, 0x08), (Func::Cont, Unit::Ohm));
    assert_eq!(d(0, 0, 0x02), (Func::Diode, Unit::V));
    assert_eq!(d(0x02, 0, 0x02), (Func::Diode, Unit::MilliV));
    assert_eq!(d(0, 0x40, 0x02), (Func::Diode, Unit::MicroV));
    // diode bit wins over continuity
    assert_eq!(d(0, 0, 0x0A).0, Func::Diode);
    assert_eq!(decode(&pl(0xB, 0, 1, 0, 0, 0, 0)).unwrap().input, Some(Input::Res));
}

#[test]
fn decode_cap() {
    let d = |b6, b7| decode(&pl(0xE, 3, 1, 0, 0, b6, b7)).unwrap();
    let r = d(0x80, 0);
    assert_eq!(
        (r.func, r.input, r.unit, r.auto),
        (Some(Func::Cap), Some(Input::Cap), Unit::NanoF, true)
    );
    assert_eq!(d(0x40, 0).unit, Unit::MicroF);
    assert_eq!(d(0, 0x80).unit, Unit::MilliF);
    assert_eq!(d(0xC0, 0x80).unit, Unit::MicroF);
}

#[test]
fn decode_other_codes_and_short() {
    let r = decode(&pl(0xC, 0, 1, 0, 1, 0, 0)).unwrap();
    assert_eq!((r.func, r.input, r.unit, r.state()), (None, None, Unit::None, None));
    assert_eq!(decode(&[0x32, 0, 0, 0, 1, 0]), None);
}

// ---------------------------------------------------------------- ranges, overload

#[test]
fn variant_from_model() {
    assert_eq!(Variant::from_model("HDS307S"), Variant::default());
    assert_eq!(Variant::from_model("X1U"), Variant { count2400: true, cap_20mf: false });
    assert_eq!(Variant::from_model("X1E"), Variant { count2400: false, cap_20mf: true });
}

#[test]
fn range_index_rules() {
    let v = Variant::default();
    let ri = |code, range, b5| decode(&pl(code, range, 1, 0, b5, 0, 0)).unwrap().range_index(v);
    assert_eq!(ri(1, 3, 1), 0);
    assert_eq!(ri(7, 3, 1), 0);
    assert_eq!(ri(5, 0, 1), 2);
    assert_eq!(ri(3, 3, 1), 3);
    assert_eq!(ri(9, 1, 1), 1);
    assert_eq!(ri(0xE, 7, 0), 6);
    let e = Variant { count2400: false, cap_20mf: true };
    assert_eq!(decode(&pl(0xE, 7, 1, 0, 0, 0, 0)).unwrap().range_index(e), 7);
}

#[test]
fn range_kick_only_low_inputs_at_range_0() {
    let k = |code, range| decode(&pl(code, range, 1, 0, 1, 0, 0)).unwrap().range_kick();
    assert!(k(1, 0) && k(7, 0));
    assert!(!k(1, 1) && !k(3, 0) && !k(5, 0) && !k(9, 0));
}

#[test]
fn range_names() {
    let v = Variant::default();
    let u = Variant { count2400: true, cap_20mf: false };
    assert_eq!(range_name(Func::Dcv, 4, v), "1000V");
    assert_eq!(range_name(Func::Acv, 4, v), "750V");
    assert_eq!(range_name(Func::Dcv, 1, u), "2.4V");
    assert_eq!(range_name(Func::Dca, 0, v), "200mA");
    assert_eq!(range_name(Func::Aca, 2, u), "10A");
    assert_eq!(range_name(Func::Ohm, 6, v), "100MΩ");
    assert_eq!(range_name(Func::Ohm, 4, u), "2.4MΩ");
    assert_eq!(range_name(Func::Cap, 7, u), "20mF");
    assert_eq!(range_name(Func::Diode, 0, v), "");
    assert_eq!(range_name(Func::Dcv, 5, v), "");
}

/// The ACV limit at the top range (exp 1, b4 = 0x44 as recorded for DC V range 4): 750.0 V, 760.0 V
/// on the 2400-count variant.
#[test]
fn acv_top_limit_at_the_top_range_exponent() {
    let v = Variant::default();
    let u = Variant { count2400: true, cap_20mf: false };
    let r = |count| decode(&pl(3, 4, count, 0x44, 2, 0, 0)).unwrap();
    assert!(!r(7500).overload(v));
    assert!(r(7501).overload(v));
    assert!(!r(7600).overload(u));
    assert!(r(7601).overload(u));
}

#[test]
fn overload_limits() {
    let v = Variant::default();
    let u = Variant { count2400: true, cap_20mf: false };
    // DCV: 1000.1 V over, 1000.0 V not
    let r = |code, b4, b5, count, b7| decode(&pl(code, 4, count, b4, b5, 0, b7)).unwrap();
    assert!(r(3, 0, 1, 10001, 0).overload(v));
    assert!(!r(3, 0, 1, 10000, 0).overload(v));
    // sign does not matter
    assert!(r(3, 0x01, 1, 10001, 0).overload(v));
    // ACV 755.0 V: over at 2000 count, not at 2400
    assert!(r(3, 0, 2, 7550, 0).overload(v));
    assert!(!r(3, 0, 2, 7550, 0).overload(u));
    // mV unit never
    assert!(!r(1, 0x02, 1, 60000, 0).overload(v));
    // current 11.01 A (exp 2)
    assert!(r(5, 0x20, 1, 1101, 0).overload(v));
    assert!(!r(5, 0x20, 1, 1100, 0).overload(v));
    // Ohm 110.1 MOhm
    assert!(r(0xB, 0, 0, 1101, 0x14).overload(v));
    // c3 range full scale (frame range 4 = 2 MOhm here): 2.0001 MOhm over, 2.0000 not; 2400-count 2.4 MOhm
    assert!(r(0xB, 0x08, 0, 20001, 0x14).overload(v));
    assert!(!r(0xB, 0x08, 0, 20000, 0x14).overload(v));
    assert!(!r(0xB, 0x08, 0, 20001, 0x14).overload(u));
    assert!(r(0xB, 0x08, 0, 24001, 0x14).overload(u));
    // kOhm unit (b7 0x11) on range 4: full scale 2.000 in the unit of the frame -> 1101 kOhm (exp 1) over
    assert!(r(0xB, 0, 0, 1101, 0x11).overload(v));
    assert!(!r(0xB, 0x08, 0, 19999, 0x11).overload(v));
    // Range 0 open-lead frame of this chip (count 0, captured on the device) is not OL.
    // HYPOTHESIS: an open lead reads count 0; a resistor on the input would read count > 0 or OL.
    assert!(!decode(&[0xB0, 0, 0, 0, 0, 0x20, 0]).unwrap().overload(v));
    // range 6: the 110 MOhm limit
    let t = |count| decode(&pl(0xB, 6, count, 0x20, 0, 0, 0)).unwrap().overload(v);
    assert!(t(11001) && !t(11000));
    // cap range 7
    assert!(decode(&pl(0xE, 7, 1, 0, 0, 0x80, 0)).unwrap().overload(v));
    assert!(
        !decode(&pl(0xE, 7, 1, 0, 0, 0x80, 0))
            .unwrap()
            .overload(Variant { count2400: false, cap_20mf: true })
    );
    assert!(!decode(&pl(0xE, 6, 1, 0, 0, 0x80, 0)).unwrap().overload(v));
}

// ---------------------------------------------------------------- switch lines

#[test]
fn pattern_lines() {
    assert_eq!(
        lines(Pattern::V),
        Lines {
            pb7: true,
            pb6: true,
            pd6: false,
            pb5: false,
            aux_bit1: false,
            pb8: true,
            pd3: false
        }
    );
    assert_eq!(
        lines(Pattern::Cap),
        Lines {
            pb7: false,
            pb6: false,
            pd6: false,
            pb5: true,
            aux_bit1: true,
            pb8: true,
            pd3: false
        }
    );
    use Pattern::*;
    let all = [V, MilliV, A, MilliA, Spare4, Ohm, Cap, Spare7];
    for (i, a) in all.into_iter().enumerate() {
        for b in &all[..i] {
            assert_ne!(lines(a), lines(*b), "{a:?} {b:?}");
        }
    }
}

// ---------------------------------------------------------------- plans against a chip model

/// Chip model (C5, C6): a pattern selects the input and resets the function to the group's first; SELECT cycles.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Chip(State);

impl Chip {
    fn run(&mut self, p: &Plan) {
        for s in p.steps() {
            match *s {
                Step::Pattern(n) => {
                    self.0 = match n {
                        Pattern::V => State { func: Func::Dcv, input: Input::V },
                        Pattern::MilliV => State { func: Func::Dcv, input: Input::MilliV },
                        Pattern::A => State { func: Func::Dca, input: Input::A },
                        Pattern::MilliA => State { func: Func::Dca, input: Input::MilliA },
                        Pattern::Ohm => State { func: Func::Ohm, input: Input::Res },
                        Pattern::Cap => State { func: Func::Cap, input: Input::Cap },
                        n => panic!("pattern {n:?}"),
                    }
                }
                Step::Key(ChipKey::Select) => {
                    self.0.func = match self.0.func {
                        Func::Dcv => Func::Acv,
                        Func::Acv => Func::Dcv,
                        Func::Dca => Func::Aca,
                        Func::Aca => Func::Dca,
                        Func::Ohm => Func::Cont,
                        Func::Cont => Func::Diode,
                        Func::Diode => Func::Ohm,
                        Func::Cap => Func::Cap,
                    }
                }
                _ => {}
            }
        }
    }
}

fn all_states() -> Vec<State> {
    let mut v = vec![];
    for f in [Func::Dcv, Func::Acv] {
        for i in [Input::V, Input::MilliV] {
            v.push(State { func: f, input: i });
        }
    }
    for f in [Func::Dca, Func::Aca] {
        for i in [Input::A, Input::MilliA, Input::MicroA] {
            v.push(State { func: f, input: i });
        }
    }
    for f in [Func::Ohm, Func::Cont, Func::Diode] {
        v.push(State { func: f, input: Input::Res });
    }
    v.push(State { func: Func::Cap, input: Input::Cap });
    v
}

fn all_targets() -> Vec<Target> {
    let mut v = vec![];
    for f in [Func::Dcv, Func::Acv, Func::Dca, Func::Aca] {
        for low in [false, true] {
            v.push(Target { func: f, low });
        }
    }
    for f in [Func::Ohm, Func::Cont, Func::Diode, Func::Cap] {
        v.push(Target { func: f, low: false });
    }
    v
}

fn reached(c: State, t: Target) -> bool {
    c.func == t.func
        && (!matches!(t.func.group(), Group::Volt | Group::Curr) || c.input.is_low() == t.low)
}

fn gaps_ok(p: &Plan) {
    // every action after the first is preceded by a wait
    let s = p.steps();
    for w in s.windows(2) {
        assert!(matches!(w[0], Step::WaitMs(_)) || matches!(w[1], Step::WaitMs(_)), "{s:?}");
    }
}

#[test]
fn plan_reaches_every_target_from_every_state() {
    for c in all_states() {
        for t in all_targets() {
            let p = plan_to(Some(c), t);
            gaps_ok(&p);
            let mut chip = Chip(c);
            chip.run(&p);
            assert!(reached(chip.0, t), "{c:?} -> {t:?}: {:?} ends {:?}", p.steps(), chip.0);
            if reached(c, t) {
                assert!(p.steps().is_empty(), "{c:?} -> {t:?}: {:?}", p.steps());
            }
            // unknown start: the plan must not rely on the state
            let p = plan_to(None, t);
            let mut chip = Chip(c);
            chip.run(&p);
            assert!(reached(chip.0, t), "None({c:?}) -> {t:?}: {:?}", p.steps());
        }
    }
}

#[test]
fn plan_same_input_no_pattern() {
    // ACV on the mV input -> DCV on the mV input: one SELECT, no pattern (the pattern would reset the relay path)
    let p = plan_to(
        Some(State { func: Func::Acv, input: Input::MilliV }),
        Target { func: Func::Dcv, low: true },
    );
    assert_eq!(p.steps(), &[Step::Key(ChipKey::Select)]);
    // Cont -> Ohm: two SELECT along the cycle
    let p = plan_to(
        Some(State { func: Func::Cont, input: Input::Res }),
        Target { func: Func::Ohm, low: false },
    );
    assert_eq!(
        p.steps(),
        &[Step::Key(ChipKey::Select), Step::WaitMs(STEP_GAP_MS), Step::Key(ChipKey::Select)]
    );
    // Cap -> Diode: pattern 5 + two SELECT
    let p = plan_to(
        Some(State { func: Func::Cap, input: Input::Cap }),
        Target { func: Func::Diode, low: false },
    );
    assert_eq!(p.steps().iter().filter(|s| matches!(s, Step::Key(ChipKey::Select))).count(), 2);
    assert_eq!(p.steps()[0], Step::Pattern(Pattern::Ohm));
}

#[test]
fn mode_plan_is_mode_key() {
    // the mode entry = power on, 500 ms, 0xEE, pattern 0; no power-off, no 0xCC (start).
    assert_eq!(
        mode_plan().steps(),
        &[
            Step::Power(true),
            Step::WaitMs(POWER_MS),
            Step::Tx(TX_MODE),
            Step::WaitMs(STEP_GAP_MS),
            Step::Pattern(Pattern::V),
        ]
    );
    assert!(!mode_plan().steps().contains(&Step::Power(false)));
    assert!(!mode_plan().steps().contains(&Step::Tx(TX_START)));
}

#[test]
fn key_plans_and_refusals() {
    let st = |func, input| Some(State { func, input });
    assert_eq!(range_plan(st(Func::Dcv, Input::MilliV)), None);
    assert_eq!(range_plan(st(Func::Dca, Input::MilliA)), None);
    assert_eq!(
        range_plan(st(Func::Dca, Input::MicroA)).unwrap().steps(),
        &[Step::Key(ChipKey::Range)]
    );
    assert_eq!(
        range_plan(st(Func::Ohm, Input::Res)).unwrap().steps(),
        &[Step::Key(ChipKey::Range)]
    );
    assert_eq!(rel_plan(st(Func::Acv, Input::V), false), None);
    assert_eq!(rel_plan(st(Func::Aca, Input::A), false), None);
    assert_eq!(rel_plan(st(Func::Dcv, Input::V), true), None);
    assert_eq!(
        rel_plan(st(Func::Cap, Input::Cap), false).unwrap().steps(),
        &[Step::Key(ChipKey::Rel)]
    );
    assert_eq!(auto_plan().steps(), &[Step::Key(ChipKey::Auto), Step::WaitMs(AUTO_WAIT_MS)]);
    assert_eq!(kick_plan().steps(), &[Step::Key(ChipKey::Range), Step::WaitMs(KICK_WAIT_MS)]);
}

#[test]
fn fkeys_menu() {
    let st = |func, input| Some(State { func, input });
    let t = |func, low| Some(Target { func, low });
    assert_eq!(fkey_target(1, st(Func::Dcv, Input::MilliV)), t(Func::Acv, true));
    assert_eq!(fkey_target(1, st(Func::Acv, Input::V)), t(Func::Dcv, false));
    assert_eq!(fkey_target(1, st(Func::Cap, Input::Cap)), t(Func::Dcv, false));
    assert_eq!(fkey_target(1, None), t(Func::Dcv, false));
    assert_eq!(fkey_target(2, st(Func::Dca, Input::MicroA)), t(Func::Aca, true));
    assert_eq!(fkey_target(2, st(Func::Ohm, Input::Res)), t(Func::Dca, false));
    assert_eq!(fkey_target(3, st(Func::Acv, Input::V)), t(Func::Acv, true));
    assert_eq!(fkey_target(3, st(Func::Dca, Input::MilliA)), t(Func::Dca, false));
    assert_eq!(fkey_target(3, st(Func::Ohm, Input::Res)), None);
    let mut f = st(Func::Ohm, Input::Res);
    for want in [Func::Cont, Func::Diode, Func::Cap, Func::Ohm] {
        let tt = fkey_target(4, f).unwrap();
        assert_eq!(tt.func, want);
        let input = if want == Func::Cap { Input::Cap } else { Input::Res };
        f = st(want, input);
    }
    assert_eq!(fkey_target(4, st(Func::Dcv, Input::V)), t(Func::Ohm, false));
    assert_eq!(fkey_target(5, None), None);
}

#[test]
fn unit_texts() {
    assert_eq!(Unit::None.text(), "E");
    assert_eq!(Unit::KOhm.text(), "kΩ");
    assert_eq!(Unit::V as u8, 13);
}

#[test]
fn reader_never_emits_short_payloads() {
    let mut r = Reader::new();
    let ev = feed(&mut r, &frame(&[1, 2, 3, 4, 5, 6]));
    assert!(
        ev.iter().all(|e| !matches!(e, Event::Frame(f) if f.bytes().len() < PAYLOAD_MIN)),
        "{ev:?}"
    );
}

/// Open leads in continuity / diode = frame b0 ff ff (count 0xFFFF) was shown 655.35 Ohm /
/// 6.5535 V; it is the chip's overload marker = OL like Ohm.
#[test]
fn ffff_count_is_overload_in_cont_and_diode() {
    let v = Variant::default();
    // continuity: code B range 0, count ff ff, exp 2 (b4 bit5), b7 bit3 = cont
    let cont = decode(&[0xB0, 0xFF, 0xFF, 0x20, 0x00, 0x20, 0x08]).unwrap();
    assert_eq!(cont.func, Some(Func::Cont));
    assert!(cont.overload(v));
    // diode: count ff ff, exp 4 (b4 bit3), b7 bit1 = diode
    let diode = decode(&[0xB0, 0xFF, 0xFF, 0x08, 0x00, 0x20, 0x02]).unwrap();
    assert_eq!(diode.func, Some(Func::Diode));
    assert!(diode.overload(v));
    // a real reading in range is not
    let ok = decode(&[0xB0, 0x00, 0x7B, 0x20, 0x00, 0x20, 0x08]).unwrap();
    assert!(!ok.overload(v));
}
