//! Host tests of the generator screen (ui/src/gen_screen.rs).
extern crate std;
use crate::Code;
use crate::gen_screen::page;
use crate::gen_screen::*;
use crate::menu::Key;
use scope_core::gen::{Arb, Gen, Load, Shape};

// GEN page drawing tests.
#[path = "fresh_look/gen_page_tests.rs"]
mod fresh_page;

/// The tests' pair of the app's generator settings (`App::gen`) and the screen state
/// (`App::gen_ui`); the settings methods are reached through Deref, the screen's take the settings
/// from the pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) struct Rig {
    pub s: GenSettings,
    pub ui: GenUi,
}
impl core::ops::Deref for Rig {
    type Target = GenSettings;
    fn deref(&self) -> &GenSettings {
        &self.s
    }
}
impl core::ops::DerefMut for Rig {
    fn deref_mut(&mut self) -> &mut GenSettings {
        &mut self.s
    }
}
impl Rig {
    pub(crate) fn new() -> Rig {
        Rig::default()
    }
    pub(crate) fn key(&mut self, key: Key) -> GenEvent {
        self.ui.key(&mut self.s, key)
    }
    pub(crate) fn value_text(&self, f: Field) -> (crate::quantity::QuantityBuf, Option<usize>) {
        self.ui.value_text(&self.s, f)
    }
    pub(crate) fn field(&self) -> Field {
        self.ui.field(&self.s).expect("a shape row")
    }
    pub(crate) fn cursor(&self, f: Field) -> Option<i32> {
        self.ui.cursor(&self.s, f)
    }
    pub(crate) fn limit_refused(&self) -> Option<(u32, Option<u16>)> {
        self.ui.limit_refused(&self.s)
    }
    pub(crate) fn edge_refused(&self) -> bool {
        self.ui.edge_refused()
    }
    pub(crate) fn offset_limit_refused(&self) -> Option<u32> {
        self.ui.offset_limit_refused(&self.s)
    }
    pub(crate) fn freq_limit_refused(&self) -> Option<FreqLimit> {
        self.ui.freq_limit_refused(&self.s)
    }
    /// F4 (next row) until `row` is selected; fails when the shape and the mode have no such row.
    #[track_caller]
    pub(crate) fn select(&mut self, row: Row) {
        let first = self.ui.row(&self.s);
        while self.ui.row(&self.s) != row {
            self.key(Key::F4);
            assert_ne!(self.ui.row(&self.s), first, "no {row:?} row");
        }
    }
    pub(crate) fn sel_for_test(&mut self, i: u8) {
        self.ui.sel_for_test(i);
    }
    pub(crate) fn draw(&self, f: &mut crate::Frame) {
        draw(f, &view(&self.s, &self.ui));
    }
}

fn val(g: &Rig, f: Field) -> (std::string::String, Option<usize>) {
    let (t, i) = g.value_text(f);
    // the split the format made is the one the page draws: the first byte outside the number
    let (parts, split) = (
        crate::gen_screen::page::value_parts(t.as_str(), t.number_len()),
        crate::gen_screen::page::value_split(t.as_str()),
    );
    assert_eq!(parts, split, "{:?}", t.as_str());
    (t.as_str().into(), i)
}

#[test]
fn default_is_gen_default() {
    let g = Rig::new();
    assert_eq!(g.gen(), Gen::default());
    assert_eq!(g.field(), Field::Freq);
    assert_eq!(val(&g, Field::Freq), ("1.0000kHz".into(), Some(0)));
    assert_eq!(val(&g, Field::Ampl), ("1.000Vpp".into(), Some(0)));
    assert_eq!(val(&g, Field::Offset), ("0.000V".into(), Some(2)));
    assert_eq!(val(&g, Field::Ohm), (std::format!("50{}", page::LOAD_UNIT), Some(0)));
}

#[test]
fn frequency_digits() {
    let mut g = Rig::new();
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 2_000_000_000);
    // Free over all digits, the leading zeros reach up to the cursor.
    assert_eq!(g.key(Key::Left), GenEvent::Redraw);
    assert_eq!(val(&g, Field::Freq), ("02.0000kHz".into(), Some(0)));
    g.key(Key::Left);
    assert_eq!(g.cursor(Field::Freq), Some(5));
    g.key(Key::Right);
    g.key(Key::Up);
    assert_eq!(g.gen().f_uhz, 12_000_000_000);
    assert_eq!(val(&g, Field::Freq), ("12.0000kHz".into(), Some(0)));
    // Down to the 0.1 Hz digit and no lower.
    for _ in 0..10 {
        g.key(Key::Right);
    }
    assert_eq!(g.cursor(Field::Freq), Some(-1));
    assert_eq!(val(&g, Field::Freq).1, Some(6));
    g.key(Key::Down);
    assert_eq!(g.gen().f_uhz, 11_999_900_000);
    assert_eq!(val(&g, Field::Freq).0, "11.9999kHz");
}

/// The frequency limits: the shape's top (Sine 30 MHz, Square 6 MHz, Ramp 1 MHz) and the 0.1 Hz
/// minimum cut an entry or a step (a changed setting) or refuse it, and set `freq_limit_refused`
/// (Period: direction reversed); a step that fits and the other fields set none.
#[test]
fn frequency_limits_follow_the_shape_and_set_the_refused_limit() {
    use scope_core::gen::MIN_UHZ;
    let mut g = Rig::new();
    assert_eq!(g.field(), Field::Freq);
    let max = g.gen().shape.max_uhz();
    // Sine max 30 MHz: an entry past it is cut
    g.set(Field::Freq, 30_000_000_000_000);
    assert_eq!(val(&g, Field::Freq).0, "30.000000MHz");
    g.set(Field::Freq, 40_000_000_000_000);
    assert_eq!(g.gen().f_uhz, 30_000_000_000_000);
    g.set(Field::Freq, 0);
    assert_eq!(val(&g, Field::Freq).0, "0000.1Hz");
    // 25 MHz + 10 MHz is cut to the limit (a changed setting), the next step is refused
    g.set(Field::Freq, 25_000_000_000_000);
    press(&mut g, Key::Left, 4);
    assert_eq!(g.cursor(Field::Freq), Some(7));
    g.set(Field::Freq, 1_000_000_000);
    g.key(Key::Up);
    assert_eq!(g.freq_limit_refused(), None, "a step that fits");
    g.set(Field::Freq, 25_000_000_000_000);
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 30_000_000_000_000);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Max(max)));
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert_eq!(g.gen().f_uhz, 30_000_000_000_000);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Max(max)), "refused outright: still set");
    g.set(Field::Freq, max as i64 - 1);
    g.key(Key::Up);
    assert_eq!(g.get(Field::Freq), max as i64);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Max(max)));
    // Minimum 0.1 Hz: Down is refused on the 0.1 Hz digit and on a higher one.
    g.set(Field::Freq, MIN_UHZ as i64);
    g.key(Key::Down);
    assert_eq!(g.get(Field::Freq), MIN_UHZ as i64);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Min));
    g.key(Key::Left); // the next key clears it
    assert_eq!(g.freq_limit_refused(), None);
    g.set(Field::Freq, 0);
    assert_eq!(g.gen().f_uhz, 100_000);
    press(&mut g, Key::Right, 20);
    assert_eq!(g.cursor(Field::Freq), Some(-1));
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert_eq!(g.gen().f_uhz, 100_000);
    g.key(Key::Left);
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert_eq!(g.gen().f_uhz, 100_000);
    // A step across the limit lands on it.
    g.set(Field::Freq, 500_000);
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 100_000);
    // The shape's own top: square 6 MHz, the shape change cuts, Up stays at the limit.
    g.set(Field::Freq, 40_000_000_000_000);
    assert_eq!(g.key(Key::F1), GenEvent::Changed); // Square: 6 MHz
    assert_eq!(g.kind, Kind::Square);
    assert_eq!(g.gen().shape, Shape::Square { duty: 500 });
    let sq = g.gen().shape.max_uhz();
    assert_eq!(sq, 6_000_000_000_000);
    assert_eq!(g.gen().f_uhz, sq as i64 as u64);
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert_eq!(g.gen().f_uhz, 6_000_000_000_000);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Max(sq)));
    // Period (F2 on the Freq row): Up = longer = the lowest frequency, Down = shorter = the top.
    g.key(Key::F2);
    assert_eq!(g.field(), Field::Period);
    g.set(Field::Freq, MIN_UHZ as i64);
    g.key(Key::Up);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Min));
    g.set(Field::Freq, sq as i64);
    g.key(Key::Down);
    assert_eq!(g.freq_limit_refused(), Some(FreqLimit::Max(sq)));
    g.set(Field::Freq, 1_000_000_000);
    g.key(Key::Up);
    assert_eq!(g.freq_limit_refused(), None);
    // Other fields: none (Amplitude row at its limit)
    g.select(Row::Ampl);
    assert_eq!(g.field(), Field::Ampl);
    g.set(Field::Ampl, 2500);
    g.key(Key::Up);
    assert_eq!(g.freq_limit_refused(), None);
    assert_eq!(g.offset_limit_refused(), None);
    // Ramp max 1 MHz
    g.set(Field::Freq, sq as i64);
    g.key(Key::F1);
    assert_eq!(g.kind, Kind::Ramp);
    assert_eq!(g.gen().f_uhz, 1_000_000_000_000);
}

#[test]
fn period_view_is_exact() {
    let mut g = Rig::new();
    assert_eq!(g.key(Key::F2), GenEvent::Redraw);
    assert_eq!(g.field(), Field::Period);
    assert_eq!(val(&g, Field::Period), ("1.000000ms".into(), Some(0)));
    g.key(Key::Up);
    assert_eq!(g.get(Field::Period), 2_000_000);
    assert_eq!(g.gen().f_uhz, 500_000_000);
    // 3 ms: the frequency is derived (333.333 Hz), the period stays exact.
    g.key(Key::Up);
    assert_eq!(g.get(Field::Period), 3_000_000);
    assert_eq!(g.gen().f_uhz, 333_333_333);
    // Back to frequency: the same setting.
    g.key(Key::F2);
    assert_eq!(g.field(), Field::Freq);
    // The cursor (kHz digit) is above the leading digit: leading zero, the prefix of the value.
    assert_eq!(val(&g, Field::Freq), ("0333.3Hz".into(), Some(0)));
    g.key(Key::Right);
    assert_eq!(val(&g, Field::Freq), ("333.3Hz".into(), Some(0)));
}

/// A row that cuts at the lowest cursor digit reads 0.1Hz while 0.143 Hz plays (30 % off).
#[test]
fn frequency_below_the_cursor_digits_reads_as_it_plays() {
    let mut g = Rig::new();
    let row = |g: &mut Rig, uhz: i64| {
        g.set(Field::Freq, uhz);
        val(g, Field::Freq)
    };
    for _ in 0..4 {
        g.key(Key::Right);
    }
    assert_eq!(g.cursor(Field::Freq), Some(-1));
    // Periods of 7 s and 0.95 s, then what a host can set; the cursor stays on the 0.1 Hz digit.
    for (period_ns, text) in [(7_000_000_000, "0.1429Hz"), (950_000_000, "1.053Hz")] {
        g.set(Field::Period, period_ns);
        assert_eq!(val(&g, Field::Freq), (text.into(), Some(2)));
    }
    assert_eq!(row(&mut g, 12_345_000), ("12.35Hz".into(), Some(3)));
    assert_eq!(row(&mut g, 9_999_900), ("10.000Hz".into(), Some(3)));
    // No digits below 0.1 Hz: as short as the cursor allows.
    assert_eq!(row(&mut g, 1_200_000), ("1.2Hz".into(), Some(2)));
    // A step moves the 0.1 Hz digit and keeps the ones below it.
    g.set(Field::Period, 7_000_000_000);
    g.key(Key::Up);
    assert_eq!((g.gen().f_uhz, val(&g, Field::Freq).0), (242_857, "0.2429Hz".into()));
    // The cursor on the 10 MHz digit: the widest text still fits its slot, number and unit split.
    for _ in 0..8 {
        g.key(Key::Left);
    }
    let (t, cursor) = g.value_text(Field::Freq);
    assert_eq!(page::value_parts(t.as_str(), t.number_len()), ("00000000.2429", "Hz"));
    assert_eq!(cursor, Some(0));
}

/// Zeros in front of a value that use up its digits: 0.1 Hz reads 00000000Hz, 100 ns reads 0 ns.
#[test]
fn a_cursor_above_the_value_only_adds_zeros_in_front() {
    let mut g = Rig::new();
    let left = |g: &mut Rig| {
        for _ in 0..4 {
            g.key(Key::Left);
        }
    };
    let row = |g: &mut Rig, f: Field, v: i64| {
        g.set(f, v);
        let (t, cursor) = g.value_text(f);
        assert_eq!(cursor, Some(0));
        let (number, unit) = page::value_parts(t.as_str(), t.number_len());
        (std::string::String::from(number), std::string::String::from(unit))
    };
    left(&mut g);
    assert_eq!(g.cursor(Field::Freq), Some(7));
    for (uhz, number, unit) in [
        (100_000, "00000000.1", "Hz"),
        (1_200_000, "00000001.2", "Hz"),
        (1_234_567_800_000, "01.2345678", "MHz"),
        // More than 8 digits: cut at the eighth.
        (12_345_678_900_000, "12.345679", "MHz"),
    ] {
        assert_eq!(row(&mut g, Field::Freq, uhz), (number.into(), unit.into()));
    }
    g.key(Key::F2);
    left(&mut g);
    assert_eq!(g.cursor(Field::Period), Some(1));
    for (ns, number, unit) in [(100, "00000000100", "ns"), (1_234_567, "00001.234567", "ms")] {
        assert_eq!(row(&mut g, Field::Period, ns), (number.into(), unit.into()));
    }
}

#[test]
fn levels_at_the_load() {
    let mut g = Rig::new();
    g.select(Row::Ampl);
    assert_eq!(g.field(), Field::Ampl);
    // 50 ohm: 5 Vpp open circuit = 2.5 Vpp at the load.
    for _ in 0..5 {
        g.key(Key::Up);
    }
    assert_eq!(g.gen().ampl_mv, 2500);
    g.set(Field::Ampl, 1000);
    // High level: the low level stays.
    g.key(Key::F2);
    assert_eq!(g.field(), Field::High);
    assert_eq!(val(&g, Field::High), ("0.500V".into(), Some(2)));
    g.key(Key::Up);
    assert_eq!((g.get(Field::High), g.get(Field::Low)), (600, -500));
    assert_eq!((g.gen().ampl_mv, g.gen().offset_mv), (1100, 50));
    // Offset row: shifts both, clamped at the peak (1250 mV).
    g.select(Row::Offset);
    assert_eq!(g.field(), Field::Offset);
    g.set(Field::Offset, 2000);
    assert_eq!((g.get(Field::High), g.get(Field::Low)), (1250, 150));
    g.set(Field::Offset, -2000);
    assert_eq!((g.get(Field::High), g.get(Field::Low)), (-150, -1250));
    assert_eq!(val(&g, Field::Offset).0, "-0.700V");
    // Amplitude can not grow past the peak with this offset.
    g.set(Field::Ampl, 5000);
    assert_eq!(g.get(Field::Low), -1250);
    // Low level floor: amplitude >= 10 mV.
    g.set(Field::Low, 0);
    assert_eq!(g.get(Field::High) - g.get(Field::Low), 10);
}

/// With an odd amplitude, Up / Down on the 1 mV digit of the Offset row crosses zero one mV at a
/// time and shows no limit note.
#[test]
fn offset_row_steps_one_mv_across_zero_without_a_note() {
    let mut g = Rig::new();
    g.set_high_z(true);
    g.select(Row::Ampl);
    g.set(Field::Ampl, 1001);
    g.key(Key::F2); // High level
    g.select(Row::Offset);
    assert_eq!(g.field(), Field::Offset);
    for _ in 0..6 {
        if g.cursor(Field::Offset) == Some(-3) {
            break;
        }
        g.key(Key::Right);
    }
    assert_eq!(g.cursor(Field::Offset), Some(-3));
    g.set(Field::Offset, 2);
    for want in [1, 0, -1, -2, -1, 0, 1, 2] {
        g.key(if want < g.get(Field::Offset) { Key::Down } else { Key::Up });
        assert_eq!(g.get(Field::Offset), want);
        assert_eq!(g.offset_limit_refused(), None, "note at {want}");
    }
}

#[test]
fn load_row() {
    let mut g = Rig::new();
    g.key(Key::F3); // the previous row of the first is the last
    assert_eq!(g.ui.row(&g.s), Row::Noise);
    g.select(Row::Load);
    assert_eq!(g.field(), Field::Ohm);
    g.key(Key::Down); // 40 ohm
    assert_eq!(g.gen().load, Load::Ohm(40));
    assert_eq!(g.key(Key::F2), GenEvent::Changed);
    assert_eq!(g.field(), Field::HighZ);
    assert_eq!(g.gen().load, Load::HighZ);
    assert_eq!(val(&g, Field::HighZ), ("High Z".into(), None));
    // High Z: 5 Vpp at the load.
    g.set(Field::Ampl, 9000);
    assert_eq!(g.gen().ampl_mv, 5000);
    // Back to 40 ohm: 5000 x 40 / 90 = 2222 mVpp at most; levels re-clamped.
    g.key(Key::F2);
    assert_eq!(g.gen().load, Load::Ohm(40));
    assert_eq!((g.get(Field::High), g.get(Field::Low)), (1111, -1111));
    g.set(Field::Ohm, 20_000);
    assert_eq!(g.gen().load, Load::Ohm(10_000));
    assert_eq!(val(&g, Field::Ohm).0, std::format!("10000{}", page::LOAD_UNIT));
}

#[test]
fn arb_type() {
    let mut g = Rig::new();
    for _ in 0..4 {
        g.key(Key::F1);
    }
    assert_eq!(g.kind, Kind::Arb);
    g.select(Row::Type);
    assert_eq!(g.field(), Field::Type);
    assert_eq!(val(&g, Field::Type).0, "AmpALT");
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.gen().shape, Shape::Arb(Arb::AttAlt));
    g.key(Key::F2);
    assert_eq!(g.gen().shape, Shape::Arb(Arb::ALL[2]));
    g.key(Key::Down);
    g.key(Key::Down);
    g.key(Key::Down);
    // The list wraps through UART / LIN / CAN (Type 24..26): below the first entry is CAN
    // (decode::patterns pattern 3)
    assert_eq!(g.gen().shape, Shape::Bits(3));
    assert_eq!(g.arb(), 26);
    for _ in 0..3 {
        g.key(Key::Down);
    }
    assert_eq!(g.gen().shape, Shape::File(8), "then ARB8");
    for _ in 0..8 {
        g.key(Key::Down);
    }
    assert_eq!(g.gen().shape, Shape::Arb(Arb::ALL[15]));
    assert_eq!(g.key(Key::Left), GenEvent::Ignored);
    // Back to Sine (Arb -> DC -> Sine): the row index clamps into the shorter list.
    g.key(Key::F1);
    assert_eq!(g.kind, Kind::Dc);
    g.key(Key::F1);
    assert_eq!(g.kind, Kind::Sine);
    assert_eq!(
        g.field(),
        Field::Ampl,
        "the DC list has 2 rows: the selection (Load, row 1) clamps there, then row 1 of Sine"
    );
}

/// The frames only a PC message sets (pattern 2 / 4 = Type 27 / 28, past the list's end): a Next /
/// Up step from either lands on the first entry (AmpALT), not on entry 1 or 2.
#[test]
fn type_step_up_from_the_unlisted_frames_lands_on_the_first_entry() {
    for (pattern, at) in [(2u8, 27u8), (4, 28)] {
        for key in [Key::F2, Key::Up] {
            let mut g = Rig::new();
            for _ in 0..4 {
                g.key(Key::F1);
            }
            g.select(Row::Type);
            g.s.set_arb(at);
            assert_eq!(g.gen().shape, Shape::Bits(pattern), "the unlisted frame keeps its Type");
            g.select(Row::Type);
            g.key(key);
            assert_eq!(g.arb(), 0, "Type {at} + {key:?}");
        }
    }
}

#[test]
fn pulse_rows() {
    let mut g = Rig::new();
    for _ in 0..3 {
        g.key(Key::F1);
    }
    assert_eq!(g.kind, Kind::Pulse);
    g.select(Row::Width);
    assert_eq!(g.field(), Field::Width);
    // 1 kHz: width resolution 1 us (period / 1000), cursor can not go lower.
    for _ in 0..10 {
        g.key(Key::Right);
    }
    assert_eq!(g.cursor(Field::Width), Some(-6));
    assert_eq!(val(&g, Field::Width), ("500μs".into(), Some(2)));
    g.key(Key::Up);
    assert_eq!(g.gen().shape, Shape::Pulse { duty: 501, rise_ns: 0, fall_ns: 0 });
    g.key(Key::F2);
    assert_eq!(g.field(), Field::Duty);
    assert_eq!(val(&g, Field::Duty), ("50.1%".into(), Some(0)));
    g.set(Field::Duty, 1000);
    assert_eq!(g.get(Field::Duty), 999);
    g.select(Row::Edge);
    assert_eq!(g.field(), Field::Rise);
    // the low part is 1 us: both edges together are at most 2 us
    g.set(Field::Rise, 20_000);
    assert_eq!(g.get(Field::Rise), 2000);
    g.set(Field::Duty, 500);
    g.set(Field::Rise, 20);
    g.key(Key::F2);
    assert_eq!(g.field(), Field::Fall);
    g.key(Key::Up);
    assert_eq!(g.gen().shape, Shape::Pulse { duty: 500, rise_ns: 20, fall_ns: 1 });
    // Edges at most half the period.
    g.set(Field::Fall, 10_000_000);
    assert_eq!(g.get(Field::Fall), 500_000);
    // Symmetry of the ramp: F2 does nothing.
    for _ in 0..5 {
        g.key(Key::F1); // Pulse -> Arb -> DC -> Sine -> Square -> Ramp
    }
    assert_eq!(g.kind, Kind::Ramp);
    g.select(Row::Symmetry);
    assert_eq!(g.field(), Field::Symmetry);
    assert_eq!(g.key(Key::F2), GenEvent::Ignored);
    g.key(Key::Down);
    assert_eq!(g.gen().shape, Shape::Ramp { symmetry: 400 });
}

#[test]
fn output_key() {
    let mut g = Rig::new();
    assert_eq!(g.key(Key::RunStop), GenEvent::Output(true));
    assert!(g.on);
    assert_eq!(g.key(Key::RunStop), GenEvent::Output(false));
    assert_eq!(g.key(Key::Mode), GenEvent::Ignored);
    assert_eq!(g.key(Key::Save), GenEvent::Ignored);
    assert_eq!(g.key(Key::System), GenEvent::Ignored);
}

/// CH1/2, HOR and Cursor on the GEN screen are refused with the scope-key note (the fw shows it on
/// the note line); the generator setting and the output state do not move.
#[test]
fn scope_keys_are_refused_with_a_note() {
    let mut g = Rig::new();
    let before = (g.gen(), g.on);
    for k in [Key::Ch1, Key::Ch2, Key::Chan, Key::Hor, Key::Cursor] {
        assert_eq!(g.key(k), GenEvent::Redraw, "{k:?}");
        assert!(crate::note::scope_key_refused(k), "{k:?}");
        assert_eq!((g.gen(), g.on), before, "{k:?}");
    }
    for k in [Key::Save, Key::System, Key::Mode] {
        assert_eq!(g.key(k), GenEvent::Ignored, "{k:?}");
        assert!(!crate::note::scope_key_refused(k), "{k:?}");
    }
}

fn press(g: &mut Rig, key: Key, n: usize) {
    for _ in 0..n {
        g.key(key);
    }
}

/// 1 kHz -> 10 MHz = Left x4, Up, Right x4, Down = 10 presses.
#[test]
fn one_khz_to_ten_mhz_takes_ten_presses() {
    let mut g = Rig::new();
    assert_eq!(g.gen().f_uhz, 1_000_000_000);
    let mut presses = 0;
    press(&mut g, Key::Left, 4);
    presses += 4;
    assert_eq!(g.cursor(Field::Freq), Some(7));
    // 1 kHz + 10 MHz, the cursor on the 10 MHz digit.
    g.key(Key::Up);
    presses += 1;
    assert_eq!(g.gen().f_uhz, 10_001_000_000_000);
    press(&mut g, Key::Right, 4);
    presses += 4;
    assert_eq!(g.cursor(Field::Freq), Some(3));
    g.key(Key::Down);
    presses += 1;
    assert_eq!(g.gen().f_uhz, 10_000_000_000_000);
    assert_eq!(presses, 10);
}

/// Left/Right move over all digits of every numeric field, the digits stay in place (the prefix
/// follows the value).
#[test]
fn free_cursor_fixed_digits() {
    let mut g = Rig::new();
    // 1 kHz, the cursor on the 10^6 digit: "0001.0000kHz", the cursor on the first 0.
    press(&mut g, Key::Left, 3);
    assert_eq!(val(&g, Field::Freq), ("0001.0000kHz".into(), Some(0)));
    // The leading zeros reach up to the cursor digit and no further; the prefix stays that of the
    // value.
    press(&mut g, Key::Right, 1);
    assert_eq!(val(&g, Field::Freq), ("001.0000kHz".into(), Some(0)));
    press(&mut g, Key::Right, 2);
    assert_eq!(val(&g, Field::Freq), ("1.0000kHz".into(), Some(0)));
    press(&mut g, Key::Right, 1);
    assert_eq!(val(&g, Field::Freq), ("1.0000kHz".into(), Some(2)));
    press(&mut g, Key::Left, 1);
    // Up/Down only the cursor digit: 1 kHz + 10 Hz.
    press(&mut g, Key::Right, 2);
    assert_eq!(g.cursor(Field::Freq), Some(1));
    g.key(Key::Up);
    assert_eq!(g.gen().f_uhz, 1_010_000_000);
    // Beyond the ends the cursor stays.
    press(&mut g, Key::Left, 20);
    assert_eq!(g.cursor(Field::Freq), Some(7));
    press(&mut g, Key::Right, 20);
    assert_eq!(g.cursor(Field::Freq), Some(-1));
    // The load row: digits 1..10000 Ohm, all free.
    g.select(Row::Load);
    assert_eq!(g.field(), Field::Ohm);
    press(&mut g, Key::Left, 9);
    assert_eq!(g.cursor(Field::Ohm), Some(4));
    assert_eq!(val(&g, Field::Ohm), (std::format!("00050{}", page::LOAD_UNIT), Some(0)));
}

#[test]
fn carry_up_and_borrow_down_across_digits() {
    let mut g = Rig::new();
    g.set(Field::Freq, 999_000_000);
    press(&mut g, Key::Right, 3); // 1 Hz digit
    assert_eq!(g.cursor(Field::Freq), Some(0));
    assert_eq!(val(&g, Field::Freq), ("999.0Hz".into(), Some(2)));
    // 999 Hz + 1 Hz = 1000 Hz: the carry runs through all three digits; the prefix follows the
    // value.
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 1_000_000_000);
    assert_eq!(val(&g, Field::Freq), ("1.0000kHz".into(), Some(4)));
    // 1000 Hz - 1 Hz = 999 Hz: the borrow.
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 999_000_000);
    assert_eq!(val(&g, Field::Freq), ("999.0Hz".into(), Some(2)));
    // The tens digit: 995 Hz + 10 Hz = 1005 Hz.
    g.set(Field::Freq, 995_000_000);
    g.key(Key::Left);
    g.key(Key::Up);
    assert_eq!(g.gen().f_uhz, 1_005_000_000);
    // Period: 9 ms + 1 ms = 10 ms on the ms digit, and back down.
    g.key(Key::F2);
    g.set(Field::Period, 9_000_000);
    assert_eq!(g.field(), Field::Period);
    assert_eq!(g.cursor(Field::Period), Some(-3));
    g.key(Key::Up);
    assert_eq!(g.get(Field::Period), 10_000_000);
    g.key(Key::Down);
    assert_eq!(g.get(Field::Period), 9_000_000);
}

#[test]
fn clamp_at_the_amplitude_limit_sets_the_refused_note() {
    let mut g = Rig::new(); // 5 Vpp open circuit, 50 Ohm: 2.500 Vpp at the load
    g.select(Row::Ampl);
    assert_eq!(g.field(), Field::Ampl);
    g.set(Field::Ampl, 2000);
    assert_eq!(g.cursor(Field::Ampl), Some(0));
    // 2.000 + 1 V is cut to the limit: changed, with the note; the next Up is refused, with the
    // note.
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.get(Field::Ampl), 2500);
    assert_eq!(g.limit_refused(), Some((2500, Some(50))));
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert_eq!(g.get(Field::Ampl), 2500);
    assert_eq!(g.limit_refused(), Some((2500, Some(50))));
    // A step that fits sets no note.
    g.key(Key::Right);
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.get(Field::Ampl), 2400);
    assert_eq!(g.limit_refused(), None);
    // The minimum 0.010 Vpp: Down at the lowest digit is refused (no note text for the lower
    // limit).
    g.set(Field::Ampl, 10);
    press(&mut g, Key::Right, 5);
    assert_eq!(g.cursor(Field::Ampl), Some(-3));
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert_eq!(g.get(Field::Ampl), 10);
    assert_eq!(g.limit_refused(), None);
    // A High Z load: the open-circuit limit (5.000 Vpp).
    g.set_high_z(true);
    g.set(Field::Ampl, 4500);
    press(&mut g, Key::Left, 3);
    assert_eq!(g.cursor(Field::Ampl), Some(0));
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.get(Field::Ampl), 5000);
    assert_eq!(g.limit_refused(), Some((5000, None)));
}

/// Batch2 an Offset step past the level limit sets `offset_limit_refused` (largest offset magnitude
/// = peak - amplitude / 2), a step that fits and the other fields set none.
#[test]
fn clamp_at_the_offset_limit_sets_the_refused_value() {
    let mut g = Rig::new(); // 2.500 Vpp at 50 Ohm: peak 1.250 V
    g.set(Field::Ampl, 2000);
    g.set(Field::Offset, 200);
    g.select(Row::Offset);
    assert_eq!(g.field(), Field::Offset);
    // Up from 200 mV: 250 mV is the limit.
    let mut hit = false;
    for _ in 0..40 {
        let before = g.get(Field::Offset);
        g.key(Key::Up);
        if g.offset_limit_refused().is_some() {
            hit = true;
            break;
        }
        assert!(g.get(Field::Offset) > before, "a step that fits sets none");
    }
    assert!(hit, "no refusal");
    assert_eq!(g.get(Field::Offset), 250);
    assert_eq!(g.offset_limit_refused(), Some(250));
    // The refused repeat keeps it; the next key clears it; Down is the same limit mirrored.
    g.key(Key::Up);
    assert_eq!(g.offset_limit_refused(), Some(250));
    g.set(Field::Offset, -200);
    let mut seen = false;
    for _ in 0..40 {
        g.key(Key::Down);
        if g.offset_limit_refused().is_some() {
            seen = true;
            break;
        }
    }
    assert!(seen);
    assert_eq!(g.get(Field::Offset), -250);
    assert_eq!(g.offset_limit_refused(), Some(250));
    g.key(Key::Left);
    assert_eq!(g.offset_limit_refused(), None);
    assert_eq!(g.freq_limit_refused(), None);
    // Other rows: no offset value.
    g.select(Row::Freq);
    assert_eq!(g.field(), Field::Freq);
    g.key(Key::Up);
    assert_eq!(g.offset_limit_refused(), None);
}

/// The Type list has 27 entries (16 built-in names, ARB1..ARB8, then UART / LIN / CAN); the row and
/// the top bar show ARB<n>.
#[test]
fn type_list_file_slots_and_top_bar() {
    let mut g = Rig::new();
    for _ in 0..4 {
        g.key(Key::F1);
    }
    g.select(Row::Type);
    assert_eq!(g.field(), Field::Type);
    let mut names = std::vec::Vec::new();
    for _ in 0..27 {
        names.push(val(&g, Field::Type).0);
        g.key(Key::F2); // Next
    }
    assert_eq!(&names[..2], ["AmpALT", "AttALT"]);
    assert_eq!(
        &names[16..],
        ["ARB1", "ARB2", "ARB3", "ARB4", "ARB5", "ARB6", "ARB7", "ARB8", "UART", "LIN", "CAN"]
    );
    assert_eq!(g.arb(), 0, "the 27th Next wraps to the first entry");
    // ARB3 = Type 18: the shape is the file slot 3 (never a built-in table), the top bar "Arb ARB3"
    g.s.set(Field::Type, 18);
    assert_eq!(g.gen().shape, Shape::File(3));
    assert_eq!(g.file_slot(), Some(3));
    assert_eq!(val(&g, Field::Type).0, "ARB3");
    assert_eq!(view(&g.s, &g.ui).title(), "Arb ARB3");
    g.s.set(Field::Type, 5);
    assert_eq!(g.file_slot(), None);
    assert_eq!(view(&g.s, &g.ui).title(), std::format!("Arb {}", Arb::ALL[5].name()));
    // a Sine with a file Type is a sine (the Type row is the Arb kind's)
    g.s.set(Field::Type, 23);
    g.s.set_kind(Kind::Sine);
    assert_eq!(
        (g.file_slot(), g.gen().shape, view(&g.s, &g.ui).title()),
        (None, Shape::Sine, "Sine")
    );
}

/// The failed last file slot, then Up: the step past the end wraps to the first entry, which is the
/// shown one, so it goes on to the second (before, the key did nothing).
#[test]
fn type_step_that_wraps_onto_the_shown_value_goes_on() {
    let mut g = Rig::new();
    for _ in 0..4 {
        g.key(Key::F1);
    }
    g.select(Row::Type);
    assert_eq!(g.arb(), 0);
    g.ui.type_failed(scope_core::gen_settings::TYPE_COUNT as u8 - 1);
    g.key(Key::Up);
    assert_eq!(g.arb(), 1);
}

// ---- the Mod row, the per-mode rows and the 6-row scroll window ----

use scope_core::gen_settings::{ModField, ModMode};

fn vw(g: &Rig) -> GenView {
    view(&g.s, &g.ui)
}
/// (label, value) of the visible row `i`.
fn rowv(g: &Rig, i: usize) -> (std::string::String, std::string::String) {
    let v = vw(g);
    let (l, t) = v.row(i);
    (l.into(), t.into())
}
#[track_caller]
fn is(g: &Rig, i: usize, label: &str, value: &str) {
    assert_eq!(rowv(g, i), (label.into(), value.into()), "visible row {i}");
}
/// A Sine rig with the selection on the Mod row.
fn on_mod() -> Rig {
    let mut g = Rig::new();
    g.select(Row::Mod);
    g
}
/// The mode set through the Mod row's Up key, the cursor then on the mode's first row.
#[track_caller]
fn mode(g: &mut Rig, m: ModMode) {
    let mut n = 0;
    while g.modulation().mode() != m {
        assert_eq!(g.key(Key::Up), GenEvent::Changed);
        n += 1;
        assert!(n < 6);
    }
    g.key(Key::F4);
}

#[test]
fn mod_row_follows_load_and_scrolls_the_window() {
    // Pulse: 6 rows + Mod = 7 > 6: the window scrolls one row when the cursor reaches Mod.
    let mut g = Rig::new();
    press(&mut g, Key::F1, 3);
    assert_eq!(g.kind, Kind::Pulse);
    assert_eq!((vw(&g).n_rows(), vw(&g).sel(), vw(&g).more()), (6, 0, (false, true)));
    is(&g, 0, field_label(Field::Freq), &val(&g, Field::Freq).0);
    press(&mut g, Key::F4, 5);
    is(&g, 5, field_label(Field::Ohm), &val(&g, Field::Ohm).0);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (5, (false, true)));
    g.key(Key::F4); // Mod: the window moves down by one (Noise is below)
    assert_eq!(g.ui.row(&g.s), Row::Mod);
    assert_eq!((vw(&g).n_rows(), vw(&g).sel(), vw(&g).more()), (6, 5, (true, true)));
    is(&g, 0, field_label(Field::Ampl), &val(&g, Field::Ampl).0);
    is(&g, 5, "Mod", "Off");
    // F4 goes on to Noise, then wraps to the top: the window returns.
    g.key(Key::F4);
    assert_eq!(g.ui.row(&g.s), Row::Noise);
    g.key(Key::F4);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (0, (false, true)));
    is(&g, 0, field_label(Field::Freq), &val(&g, Field::Freq).0);
    // F3 wraps back to Noise, then Mod.
    g.key(Key::F3);
    assert_eq!(g.ui.row(&g.s), Row::Noise);
    g.key(Key::F3);
    assert_eq!(g.ui.row(&g.s), Row::Mod);
    // Going up inside the window does not move it until the cursor leaves it.
    g.key(Key::F3);
    g.key(Key::F3);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (2, (true, false)));
    press(&mut g, Key::F3, 2);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (0, (true, false)));
    g.key(Key::F3);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (0, (true, true)));
    g.key(Key::F3);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (0, (false, true)));
    // The scroll marks and the rows draw.
    let f = crate::tests::image(|b| g.draw(b));
    let marks = page::MARK_X as usize..320;
    let ink = |f: &crate::Image| {
        (page::MARK_X as usize..320)
            .map(|x| (0..240).filter(|&y| f.get(x, y) == page::MARK_INK).count())
            .sum::<usize>()
    };
    assert!(marks.into_iter().any(|x| (0..240).any(|y| f.get(x, y) == page::MARK_INK)));
    // a DC page holds every row: no mark ink at x >= MARK_X from anything else on the page
    let mut dc = Rig::new();
    dc.ui.set_kind(&mut dc.s, Kind::Dc);
    assert_eq!(vw(&dc).more(), (false, false));
    let dc_img = crate::tests::image(|b| dc.draw(b));
    assert_eq!(ink(&dc_img), 0, "no scroll mark without scrolling");
    assert!(ink(&f) > 0);
    // Pulse + Sweep: 10 rows with Noise; the cursor goes to Mod, then Spacing is two rows below.
    g.key(Key::F3);
    g.key(Key::F3);
    g.key(Key::Up);
    assert_eq!(g.modulation().mode(), ModMode::Sweep);
    press(&mut g, Key::F4, 2);
    assert_eq!(g.ui.row(&g.s), Row::Spacing);
    assert_eq!((vw(&g).n_rows(), vw(&g).sel(), vw(&g).more()), (6, 5, (true, true)));
    is(&g, 3, "Mod", "Sweep");
    is(&g, 4, "Stop", "10.000kHz");
    is(&g, 5, "Spacing", "Lin");
    // A shape change to a shorter menu keeps the cursor on a row (the index: Spacing's, now Noise)
    // (Arb: 5 + Mod + 2 + Noise = 9 rows).
    g.key(Key::F1);
    assert_eq!(g.kind, Kind::Arb);
    assert_eq!(g.ui.row(&g.s), Row::Noise);
    assert_eq!((vw(&g).sel(), vw(&g).more()), (5, (true, false)));
}

#[test]
fn mod_row_cycles_the_modes_and_shows_the_rows_of_each() {
    let mut g = on_mod();
    // Off: Mod, then Noise; no per-mode rows.
    assert_eq!((vw(&g).n_rows(), vw(&g).sel()), (6, 4));
    is(&g, 4, "Mod", "Off");
    assert_eq!(vw(&g).alternate(), None);
    for (m, name, n, labels) in [
        (ModMode::Sweep, "Sweep", 6, "Frequency Amplitude Offset Load Mod Stop"),
        (ModMode::Am, "AM", 6, "Frequency Amplitude Offset Load Mod Depth"),
        (ModMode::Fm, "FM", 6, "Frequency Amplitude Offset Load Mod Deviation"),
        (ModMode::Burst, "Burst", 6, "Frequency Amplitude Offset Load Mod Cycles"),
    ] {
        assert_eq!(g.key(Key::Up), GenEvent::Changed);
        assert_eq!(g.modulation().mode(), m);
        assert_eq!(g.ui.row(&g.s), Row::Mod);
        // Sine: 4 + Mod + the mode's rows (Sweep 2, others 1) in a window of at most 6.
        assert_eq!(vw(&g).n_rows(), n);
        let sel = vw(&g).sel();
        assert_eq!(rowv(&g, sel), ("Mod".into(), name.into()));
        let shown: std::vec::Vec<_> = (0..n).map(|i| rowv(&g, i).0).collect();
        assert_eq!(shown.join(" "), labels, "{name}");
    }
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.modulation().mode(), ModMode::Off);
    assert_eq!(vw(&g).n_rows(), 6);
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.modulation().mode(), ModMode::Burst);
    // Left / Right / F2 on the Mod row do nothing.
    assert_eq!(g.key(Key::F2), GenEvent::Ignored);
    assert_eq!(g.key(Key::Left), GenEvent::Ignored);
    // The old rows up to Load are untouched (6 rows fit: no scrolling).
    is(&g, 0, field_label(Field::Freq), &val(&g, Field::Freq).0);
}

#[test]
fn sweep_rows() {
    let mut g = on_mod();
    mode(&mut g, ModMode::Sweep);
    assert_eq!(g.ui.row(&g.s), Row::Stop);
    assert_eq!(vw(&g).alternate(), Some("Time"));
    let (l, v) = rowv(&g, vw(&g).sel());
    assert_eq!((l.as_str(), v.as_str()), ("Stop", "10.000kHz"));
    // Digit edit: the cursor at 1 kHz, Up +1 kHz; Left moves to the 10 kHz digit.
    g.key(Key::Up);
    assert_eq!(g.modulation().stop_hz(), 11_000);
    g.key(Key::Left);
    g.key(Key::Down);
    assert_eq!(g.modulation().stop_hz(), 1_000);
    // F2: Time (1 ms .. 100 s).
    assert_eq!(g.key(Key::F2), GenEvent::Redraw);
    assert_eq!(vw(&g).alternate(), Some("Stop"));
    let sel = vw(&g).sel();
    assert_eq!(rowv(&g, sel), ("Time".into(), "1000ms".into()));
    g.key(Key::Up);
    assert_eq!(g.modulation().sweep_time_ms(), 1100);
    press(&mut g, Key::Down, 20);
    assert_eq!(g.modulation().sweep_time_ms(), 1);
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    // Finest digit: 1 ms steps up from the minimum.
    press(&mut g, Key::Right, 3);
    assert_eq!(rowv(&g, sel), ("Time".into(), "1ms".into()));
    g.key(Key::Up);
    assert_eq!(g.modulation().sweep_time_ms(), 2);
    // F2 again: back to Stop; the cursor of Stop stayed.
    g.key(Key::F2);
    assert_eq!(rowv(&g, sel).0, "Stop");
    // Spacing: Up / Down toggles Lin / Log.
    g.select(Row::Spacing);
    let sel = vw(&g).sel();
    assert_eq!(rowv(&g, sel), ("Spacing".into(), "Lin".into()));
    assert_eq!(vw(&g).alternate(), None);
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert!(g.modulation().log());
    assert_eq!(rowv(&g, sel), ("Spacing".into(), "Log".into()));
    g.key(Key::Down);
    assert!(!g.modulation().log());
    assert_eq!(g.key(Key::F2), GenEvent::Ignored);
    // The stop frequency is at most 30 MHz.
    g.select(Row::Stop);
    g.s.set_mod(ModField::Stop, 29_999_999);
    press(&mut g, Key::Left, 7);
    press(&mut g, Key::Up, 3);
    assert_eq!(g.modulation().stop_hz(), 30_000_000);
}

#[test]
fn am_rows() {
    let mut g = on_mod();
    mode(&mut g, ModMode::Am);
    assert_eq!(g.ui.row(&g.s), Row::Depth);
    assert_eq!(vw(&g).alternate(), Some("Rate"));
    let sel = vw(&g).sel();
    assert_eq!(rowv(&g, sel), ("Depth".into(), "50.0%".into()));
    // 10 % digit: Up x5 = 100.0 %, then the clamp.
    press(&mut g, Key::Up, 5);
    assert_eq!(g.modulation().depth(), 1000);
    assert_eq!(rowv(&g, sel), ("Depth".into(), "100.0%".into()));
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    press(&mut g, Key::Down, 20);
    assert_eq!(g.modulation().depth(), 0);
    assert_eq!(rowv(&g, sel), ("Depth".into(), "00.0%".into())); // the cursor digit (10 %) shows
    // Rate: 0.1 Hz .. 20 kHz.
    g.key(Key::F2);
    assert_eq!(vw(&g).alternate(), Some("Depth"));
    assert_eq!(rowv(&g, sel), ("Rate".into(), "1.0Hz".into()));
    press(&mut g, Key::Up, 9);
    assert_eq!(g.modulation().rate_dhz(), 100);
    assert_eq!(rowv(&g, sel), ("Rate".into(), "10.0Hz".into()));
    press(&mut g, Key::Left, 9); // the cursor stops at the 10 kHz digit
    press(&mut g, Key::Up, 2);
    assert_eq!(g.modulation().rate_dhz(), 200_000);
    assert_eq!(rowv(&g, sel), ("Rate".into(), "20000.0Hz".into()));
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert_eq!(g.modulation().rate_dhz(), 200_000);
    press(&mut g, Key::Down, 3);
    press(&mut g, Key::Right, 9);
    assert_eq!(g.modulation().rate_dhz(), 1);
    assert_eq!(rowv(&g, sel), ("Rate".into(), "0.1Hz".into()));
}

#[test]
fn fm_rows() {
    let mut g = on_mod();
    mode(&mut g, ModMode::Fm);
    assert_eq!(g.ui.row(&g.s), Row::Deviation);
    assert_eq!(vw(&g).alternate(), Some("Rate"));
    let sel = vw(&g).sel();
    assert_eq!(rowv(&g, sel).0, "Deviation");
    // Sine 1 kHz: the deviation stays below the carrier (999 Hz), `dev_limit_hz`.
    let lim = scope_core::gen_settings::GenMod::dev_limit_hz(g.f_uhz(), g.shape().max_uhz());
    assert_eq!(lim, 999);
    // the mode starts with the deviation the output has (not the 10 kHz of power-up): Up at the
    // limit does not move it
    assert_eq!(g.modulation().dev_hz(), lim);
    g.key(Key::Up);
    assert_eq!(g.modulation().dev_hz(), lim);
    press(&mut g, Key::Right, 3);
    g.key(Key::Down);
    assert_eq!(g.modulation().dev_hz(), 998);
    // A 10 MHz carrier allows more: limit = min(fc, max - fc) = 10 MHz at most.
    g.s.set(Field::Freq, 10_000_000_000_000); // uHz
    g.key(Key::Up);
    assert_eq!(g.modulation().dev_hz(), 999);
    press(&mut g, Key::Left, 3);
    press(&mut g, Key::Up, 12);
    assert_eq!(g.modulation().dev_hz(), 12_999);
    let lim = scope_core::gen_settings::GenMod::dev_limit_hz(g.f_uhz(), g.shape().max_uhz());
    assert_eq!(lim, 9_999_999); // fc - 0.1 Hz resolution
    press(&mut g, Key::Left, 4);
    press(&mut g, Key::Up, 5);
    assert_eq!(g.modulation().dev_hz(), lim);
    // Rate as in AM.
    g.key(Key::F2);
    assert_eq!(rowv(&g, sel), ("Rate".into(), "1.0Hz".into()));
    press(&mut g, Key::Up, 20);
    assert_eq!(g.modulation().rate_dhz(), 210);
}

#[test]
fn burst_rows_and_manual_at_the_lowest_period_step() {
    let mut g = on_mod();
    mode(&mut g, ModMode::Burst);
    assert_eq!(g.ui.row(&g.s), Row::Cycles);
    assert_eq!(vw(&g).alternate(), Some("Period"));
    let sel = vw(&g).sel();
    assert_eq!(rowv(&g, sel), ("Cycles".into(), "1".into()));
    press(&mut g, Key::Up, 4);
    assert_eq!(g.modulation().count(), 5);
    g.key(Key::Down);
    press(&mut g, Key::Down, 9);
    assert_eq!(g.modulation().count(), 1);
    press(&mut g, Key::Left, 4);
    press(&mut g, Key::Up, 9);
    press(&mut g, Key::Up, 9);
    let f = g.f_uhz();
    // the most cycles of the carrier in BURST_US_MAX
    let top = scope_core::gen_mod::burst_max_count(f);
    assert_eq!(g.modulation().count(), top);
    assert_eq!(rowv(&g, sel), ("Cycles".into(), "34359".into()));
    // More cycles pushed the period to the shortest for that many cycles.
    assert!(g.modulation().burst_period_us() > scope_core::gen_settings::BURST_US_MAX - 1_000_000);
    g.s.set_mod(ModField::Cycles, 1);
    g.s.set_mod(ModField::Period, 1_000_000);
    // Period: the default 1 s; Down steps of 1 ms down to the shortest, then Manual.
    g.key(Key::F2);
    assert_eq!(vw(&g).alternate(), Some("Cycles"));
    assert_eq!(rowv(&g, sel).0, "Period");
    assert!(!g.modulation().manual());
    g.key(Key::Up);
    assert_eq!(g.modulation().burst_period_us(), 1_001_000);
    g.s.set_mod(ModField::Period, 0);
    let min = g.modulation().burst_min_us(g.f_uhz());
    assert_eq!(g.modulation().burst_period_us(), min);
    assert!((1000..1100).contains(&min), "{min}");
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert!(g.modulation().manual());
    assert_eq!(rowv(&g, sel), ("Period".into(), "Manual".into()));
    // Down stays on Manual; Up leaves it at the kept period.
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert!(g.modulation().manual());
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert!(!g.modulation().manual());
    assert!(g.modulation().burst_period_us() >= min);
    // More cycles lengthen the shortest period and push the period up.
    g.key(Key::F2);
    g.s.set_mod(ModField::Cycles, 1);
    g.s.set_mod(ModField::Period, 0);
    press(&mut g, Key::Left, 3);
    // at its shortest period: the key step below must push the period up
    g.s.set_mod(ModField::Cycles, 9);
    g.key(Key::Up);
    assert!(g.modulation().burst_period_us() >= g.modulation().burst_min_us(g.f_uhz()));
    // The mode's Manual period is shown and does not break the draw.
    g.key(Key::F2);
    let auto = crate::tests::image(|b| g.draw(b));
    g.s.set_mod_manual(true);
    let manual = crate::tests::image(|b| g.draw(b));
    assert!(
        crate::tests::differs_in(&auto, &manual, 0..crate::WIDTH, 0..crate::HEIGHT),
        "the Manual period is drawn"
    );
}

// ---- the file preview from the loaded table ----

/// A key edit of the carrier (frequency Down = longer carrier period) keeps the burst period >= its
/// carrier-derived minimum (clamped up, as a Cycles step does), in every mode; the sweep time is
/// left alone.
#[test]
fn carrier_key_edit_keeps_burst_period_at_the_minimum() {
    let mut g = Rig::new();
    g.s.set_mod_mode(ModMode::Burst);
    let f = g.f_uhz();
    g.s.set_mod(ModField::Cycles, 9);
    g.s.set_mod(ModField::Period, 0);
    let min0 = g.modulation().burst_min_us(f);
    assert_eq!(g.modulation().burst_period_us(), min0);
    // 1 kHz -> 900 Hz (digit 100 Hz): 9 cycles take 10 ms instead of 9 ms
    g.key(Key::Right);
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.gen().f_uhz, 900_000_000);
    let min1 = g.modulation().burst_min_us(g.f_uhz());
    assert!(min1 > min0, "{min0} {min1}");
    assert_eq!(g.modulation().burst_period_us(), min1);
    // a shorter carrier period leaves the (longer) period alone
    g.key(Key::Up);
    g.key(Key::Up);
    assert_eq!(g.modulation().burst_period_us(), min1);
    // Sweep mode: the sweep time stays, the (hidden) burst period still follows the carrier
    g.s.set_mod_mode(ModMode::Sweep);
    g.s.set_mod(ModField::Time, 100);
    g.s.set_mod(ModField::Period, 0);
    g.key(Key::Down);
    assert_eq!(g.modulation().sweep_time_ms(), 100);
    assert_eq!(g.modulation().burst_period_us(), g.modulation().burst_min_us(g.f_uhz()));
}

/// The Mod row keys through every mode touch neither the sweep time nor the burst period; a sub-ms
/// burst period never shows as the sweep time.
#[test]
fn mod_row_keeps_sweep_time_and_burst_period() {
    let mut g = on_mod();
    g.set_mod(ModField::Cycles, 1);
    g.set_mod(ModField::Period, 1); // 1 cycle of 1 kHz + 1 clock: 1001 us
    g.set_mod(ModField::Time, 2500);
    assert_eq!(g.modulation().burst_period_us(), 1001);
    // Off -> Sweep -> AM -> FM -> Burst -> Off (Up wraps), then back down through all
    for _ in 0..5 {
        assert_eq!(g.key(Key::Up), GenEvent::Changed);
        assert_eq!(
            (g.modulation().sweep_time_ms(), g.modulation().burst_period_us()),
            (2500, 1001),
            "{:?}",
            g.modulation().mode()
        );
    }
    assert_eq!(g.modulation().mode(), ModMode::Off);
    for _ in 0..4 {
        g.key(Key::Down);
    }
    assert_eq!(g.modulation().mode(), ModMode::Sweep);
    assert_eq!((g.modulation().sweep_time_ms(), g.modulation().burst_period_us()), (2500, 1001));
}

// ---- the Noise row (gen_mode noise_lvl) ----

/// A Sine rig with the selection on the Noise row.
fn on_noise() -> Rig {
    let mut g = Rig::new();
    g.select(Row::Noise);
    g
}

#[test]
fn noise_row_steps_levels_and_shows_mvpp_at_the_load() {
    let mut g = on_noise();
    is(&g, 5, "Noise", "Off");
    assert_eq!(g.noise(), 0);
    // Up: the 7 levels as the added amplitude (default 1 Vpp at 50 ohm = top band, 369 uV / code
    // open circuit), then wraps to Off
    for (k, text) in [
        (1, "2.94 mVpp"),
        (2, "5.88 mVpp"),
        (3, "11.8 mVpp"),
        (4, "23.5 mVpp"),
        (5, "47.0 mVpp"),
        (6, "94.1 mVpp"),
        (7, "188 mVpp"),
    ] {
        assert_eq!(g.key(Key::Up), GenEvent::Changed);
        assert_eq!(g.noise(), k);
        is(&g, 5, "Noise", text);
    }
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    is(&g, 5, "Noise", "Off");
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.noise(), 7);
    // other keys on the row do nothing
    assert_eq!(
        (g.key(Key::F2), g.key(Key::Left), g.key(Key::Right)),
        (GenEvent::Ignored, GenEvent::Ignored, GenEvent::Ignored)
    );
}

#[test]
fn noise_row_follows_load_and_amplitude_band() {
    let mut g = on_noise();
    g.s.set_noise(7);
    // High Z: no divider
    g.s.set_high_z(true);
    is(&g, 5, "Noise", "376 mVpp");
    // a small amplitude is on band 0 (60 uV / code open circuit; 100 mVpp at the 50 ohm load = 200
    // mV open circuit)
    g.s.set_high_z(false);
    g.s.set(Field::Ampl, 100);
    is(&g, 5, "Noise", "30.6 mVpp");
}

// ---- the DC kind ----

/// DC shows Offset and Load only (no Frequency, Amplitude, Mod or Noise row).
#[test]
fn dc_shows_offset_and_load_only() {
    let mut g = Rig::new();
    g.ui.set_kind(&mut g.s, Kind::Dc);
    assert_eq!(vw(&g).n_rows(), 2);
    is(&g, 0, "Offset", "0.000V");
    assert_eq!(rowv(&g, 1).0, "Load");
    assert_eq!(g.s.gen().shape, Shape::Dc);
    // the selection stays inside the two rows; F4 walks Offset -> Load -> Offset
    g.key(Key::F4);
    assert_eq!(g.ui.row(&g.s), Row::Load);
    g.key(Key::F4);
    assert_eq!(g.ui.row(&g.s), Row::Offset);
}

/// DC has no Low level: with the Offset row on its F2 choice in Sine (`alt` survives F1) the DC row
/// is still the Offset (name, value, Up / Down move it) and F2 neither offers nor makes a change to
/// Low; back in Sine the choice is unchanged.
#[test]
fn dc_offset_row_stays_the_offset_whatever_f2_chose_in_sine() {
    let mut g = Rig::new();
    g.select(Row::Offset);
    g.key(Key::F2);
    assert_eq!(g.field(), Field::Low, "Sine: F2 on the Offset row offers Low");
    g.ui.set_kind(&mut g.s, Kind::Dc);
    g.select(Row::Offset);
    assert_eq!(g.field(), Field::Offset, "DC: the Offset row is the Offset");
    let at = rowv(&g, 0);
    assert_eq!(at, ("Offset".into(), "0.000V".into()));
    assert_eq!(g.key(Key::Up), GenEvent::Changed, "Up moves the DC level");
    assert_ne!(rowv(&g, 0).1, at.1);
    assert_eq!(g.limit_refused(), None);
    assert_eq!(g.key(Key::F2), GenEvent::Ignored, "DC: F2 offers no Low");
    assert_eq!(g.field(), Field::Offset);
    assert_eq!(rowv(&g, 0).0, "Offset");
    g.ui.set_kind(&mut g.s, Kind::Sine);
    g.select(Row::Offset);
    assert_eq!(g.field(), Field::Low, "Sine: the choice made there is as it was");
}

/// DC: F2 on the Offset row (alt never set in DC) leaves `alt` unchanged and the row the Offset.
#[test]
fn dc_f2_on_the_offset_row_does_nothing() {
    let mut g = Rig::new();
    g.ui.set_kind(&mut g.s, Kind::Dc);
    assert_eq!(g.key(Key::F2), GenEvent::Ignored);
    assert_eq!(g.field(), Field::Offset);
    assert_eq!(g.ui.state().alt, 0);
}

/// A modulation step the limit cut short (AM depth 95 %, digit 10 %, Up: 100 %) sets the edge note
/// like a shape row's step does (`GenUi::edge_refused`); the next step that fits clears it.
#[test]
fn a_modulation_step_cut_short_at_the_limit_sets_the_edge_note() {
    let mut g = on_mod();
    mode(&mut g, ModMode::Am);
    press(&mut g, Key::Up, 4); // 90 %, digit 10 %
    g.key(Key::Right); // digit 1 %
    press(&mut g, Key::Up, 5); // 95 %
    assert!(!g.edge_refused());
    g.key(Key::Left); // digit 10 %
    assert_eq!(g.key(Key::Up), GenEvent::Changed, "95 -> 100 %: it moved");
    assert_eq!(g.modulation().get(ModField::Depth), 1000);
    assert!(g.edge_refused(), "cut short at 100 %");
    g.key(Key::Down);
    assert!(!g.edge_refused(), "a step that fits clears it");
}

/// A pulse width at 2.5 kHz (period 400 us, duty 500 permille) on the 1 us digit: the width is
/// whole permille, so a step is rounded (503 permille = 201.2 us) and sets no limit note; a step
/// the duty limit cuts does.
fn width_rig() -> Rig {
    let mut g = Rig::new();
    for _ in 0..3 {
        g.key(Key::F1);
    }
    g.select(Row::Width);
    g.set(Field::Freq, 2_500_000_000);
    g.set(Field::Duty, 500);
    press(&mut g, Key::Right, 10);
    assert_eq!(g.cursor(Field::Width), Some(-6));
    g
}

/// A row that cuts at the width's lowest cursor digit reads 0 us while 0.4 us plays.
#[test]
fn a_width_below_its_cursor_digits_reads_as_it_plays() {
    let mut g = width_rig();
    // The cursor stays on the lowest digit: 1 us at 2.5 kHz and 1 kHz, 10 us at 300 Hz.
    for (uhz, duty, text, cursor) in [
        (2_500_000_000, 1, "0.400μs", 0),
        (2_500_000_000, 503, "201.2μs", 2),
        (300_000_000, 10, "0.03333ms", 3),
        (1_000_000_000, 500, "500μs", 2),
    ] {
        g.set(Field::Freq, uhz);
        g.set(Field::Duty, duty);
        assert_eq!(val(&g, Field::Width), (text.into(), Some(cursor)));
    }
}

#[test]
fn a_rounded_width_step_sets_no_limit_note() {
    let mut g = width_rig();
    assert_eq!(g.get(Field::Width), 200_000);
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.get(Field::Duty), 503, "201 us rounds to 503 permille");
    assert!(!g.edge_refused(), "Up");
    assert_eq!(g.key(Key::Down), GenEvent::Changed);
    assert_eq!(g.get(Field::Duty), 501, "200.2 us rounds to 501 permille");
    assert!(!g.edge_refused(), "Down");
}

/// Period 900 ns: the shown width is cut to whole ns, so one step of 1 ns up from 501 permille
/// (450.9 ns, shown 450) rounds back to 501; the key still moves the width.
#[test]
fn a_width_step_that_rounds_back_moves_one_permille() {
    let mut g = width_rig();
    g.set(Field::Period, 900);
    g.set(Field::Duty, 501);
    press(&mut g, Key::Right, 10);
    assert_eq!(g.cursor(Field::Width), Some(-9));
    assert_eq!(g.get(Field::Width), 450);
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.get(Field::Duty), 502);
    assert!(!g.edge_refused(), "no limit is near");
}

#[test]
fn a_width_step_at_the_duty_limit_sets_the_limit_note() {
    let mut g = width_rig();
    g.set(Field::Duty, 999);
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert_eq!(g.get(Field::Duty), 999);
    assert!(g.edge_refused(), "999 permille, Up");
    g.set(Field::Duty, 1);
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert!(g.edge_refused(), "1 permille, Down");
    // a step the limit cuts short moves and still shows the note
    g.set(Field::Duty, 998);
    assert_eq!(g.key(Key::Up), GenEvent::Changed);
    assert_eq!(g.get(Field::Duty), 999);
    assert!(g.edge_refused(), "998 -> 999 permille cut");
}

/// An Up / Down that does not move at a limit sets the edge note on the modulation rows, High, Low
/// and the smallest Amplitude; a step that moves sets none.
#[test]
fn up_and_down_at_a_limit_set_the_edge_note() {
    // Amplitude: the smallest value, Down refused; a step that fits sets none
    let mut g = Rig::new();
    g.select(Row::Ampl);
    g.set(Field::Ampl, 10);
    press(&mut g, Key::Right, 5);
    assert_eq!(g.key(Key::Down), GenEvent::Redraw);
    assert!(g.edge_refused(), "Down at the smallest amplitude");
    assert_eq!(g.limit_refused(), None);
    g.set(Field::Ampl, 1000);
    g.key(Key::Down);
    assert!(!g.edge_refused(), "a step that moves");
    // High and Low: F2 on the Amplitude row, then the same steps to a limit
    let mut g = Rig::new();
    g.select(Row::Ampl);
    g.key(Key::F2);
    let f = g.field();
    assert!(matches!(f, Field::High | Field::Low), "{f:?}");
    for key in [Key::Up, Key::Down] {
        let mut hit = false;
        for _ in 0..200 {
            let ev = g.key(key);
            if ev == GenEvent::Redraw && g.edge_refused() {
                hit = true;
                break;
            }
        }
        assert!(hit, "{f:?} {key:?}: a note at the limit");
    }
    // Modulation rows: AM depth at 100.0 % and 0.0 %, the rate at both ends
    let mut g = on_mod();
    mode(&mut g, ModMode::Am);
    press(&mut g, Key::Up, 5);
    assert!(!g.edge_refused());
    assert_eq!(g.key(Key::Up), GenEvent::Redraw);
    assert!(g.edge_refused(), "depth Up at 100 %");
    press(&mut g, Key::Down, 20);
    assert!(g.edge_refused(), "depth Down at 0 %");
    g.key(Key::Up);
    assert!(!g.edge_refused(), "a step that moves clears it");
    // Mod and Noise wrap and never refuse
    let mut g = on_mod();
    g.key(Key::Up);
    assert!(!g.edge_refused());
    let mut g = Rig::new();
    g.select(Row::Noise);
    for key in [Key::Up, Key::Down] {
        for _ in 0..9 {
            assert_eq!(g.key(key), GenEvent::Changed, "Noise {key:?}");
            assert!(!g.edge_refused(), "Noise {key:?} wraps, never refuses");
        }
    }
}

/// The note line of the last key.
fn note(g: &Rig) -> Option<std::string::String> {
    g.ui.limit_message(&g.s).map(|m| std::format!("{m}"))
}

/// F1 to a shape with a lower top frequency plays another frequency than the one set: the note says
/// which. A shape that plays it has none.
#[test]
fn a_shape_key_that_cuts_the_frequency_says_so() {
    let mut g = Rig::new();
    g.set(Field::Freq, 10_000_000_000_000);
    g.key(Key::F1);
    assert_eq!((g.kind, g.f_uhz()), (Kind::Square, 6_000_000_000_000));
    assert_eq!(note(&g).as_deref(), Some("Max 6.000MHz for Square"));
    g.set(Field::Freq, 1_000_000_000_000);
    g.key(Key::F1);
    assert_eq!((g.kind, note(&g)), (Kind::Ramp, None));
}

/// A smaller load cuts the levels, which stand in other rows: without the note the user goes on
/// with another voltage than the one set. High Z does not bring them back, and a key that moves
/// only its own value has no note.
#[test]
fn a_key_that_cuts_the_levels_says_so() {
    let mut g = Rig::new();
    g.set_high_z(true);
    g.set(Field::Freq, 10_000_000_000);
    g.set(Field::High, 2000);
    g.select(Row::Load);
    assert_eq!(g.key(Key::F2), GenEvent::Changed);
    assert_eq!((g.get(Field::High), note(&g).as_deref()), (1250, Some("Levels changed")));
    g.key(Key::F2);
    assert_eq!((g.get(Field::High), note(&g)), (1250, None));
    for (row, alternate_key) in
        [(Row::Ampl, Key::Down), (Row::Offset, Key::Down), (Row::Freq, Key::Up)]
    {
        g.select(row);
        for (alternate, key) in [(false, Key::Down), (true, alternate_key)] {
            assert_eq!(g.key(key), GenEvent::Changed);
            assert_eq!(note(&g), None, "{row:?} alternate {alternate}");
            g.key(Key::F2);
        }
    }
}

/// The edges of a pulse follow the Duty, the period and each other: the note says so when a key of
/// another row cuts them, or when one edge cuts the other, also at that edge's own limit.
#[test]
fn a_key_that_cuts_the_edges_of_a_pulse_says_so() {
    let pulse = || {
        let mut g = Rig::new();
        g.ui.set_kind(&mut g.s, Kind::Pulse);
        g.set(Field::Freq, 1_000_000_000);
        g.set(Field::Duty, 500);
        g.set(Field::Rise, 500_000);
        g.set(Field::Fall, 500_000);
        g
    };
    let edges = |g: &Rig| (g.get(Field::Rise), g.get(Field::Fall));

    let mut g = pulse();
    g.select(Row::Width);
    if g.field() == Field::Width {
        g.key(Key::F2);
    }
    g.key(Key::Down);
    assert_eq!((g.get(Field::Duty), edges(&g)), (400, (400_000, 400_000)));
    assert_eq!(note(&g).as_deref(), Some("Edges changed"));
    g.key(Key::Up);
    assert_eq!((g.get(Field::Duty), note(&g)), (500, None));

    // Rise 300 us + Fall 500 us fill the room of 40 %: more Rise takes from Fall
    let mut g = pulse();
    g.set(Field::Duty, 400);
    g.set(Field::Rise, 300_000);
    g.set(Field::Fall, 500_000);
    g.select(Row::Edge);
    assert_eq!(g.field(), Field::Rise);
    let (rise, fall) = edges(&g);
    g.key(Key::Up);
    assert!(g.get(Field::Rise) > rise && g.get(Field::Fall) < fall, "{:?}", edges(&g));
    assert_eq!(note(&g).as_deref(), Some("Edges changed"));

    // the step that reaches the limit of Rise names the edge it cut, the next one the limit
    g.set(Field::Rise, 499_995);
    g.set(Field::Fall, 300_005);
    g.key(Key::Left);
    g.key(Key::Up);
    assert_eq!((edges(&g), g.edge_refused()), ((500_000, 300_000), false));
    assert_eq!(note(&g).as_deref(), Some("Edges changed"));
    g.key(Key::Up);
    assert_eq!(note(&g).as_deref(), Some("At limit"));

    // the edges of a sine are not shown
    let mut g = pulse();
    g.ui.set_kind(&mut g.s, Kind::Sine);
    g.set(Field::Freq, 1_000_000_000);
    g.select(Row::Freq);
    let before = edges(&g);
    g.key(Key::Up);
    assert_ne!(edges(&g), before);
    assert_eq!(note(&g), None);
}

/// The F2 label of the selected row (`GenView::alternate`) is shown exactly when the F2 key does
/// something.
#[track_caller]
fn assert_f2_label_matches_key(g: &Rig, what: &str) {
    // what the screen shows: the visible rows (label and value), the selection, the F2 label
    fn shown(g: &Rig) -> std::vec::Vec<std::string::String> {
        let v = vw(g);
        let mut out: std::vec::Vec<_> = (0..v.n_rows())
            .map(|i| {
                let (l, t) = v.row(i);
                std::format!("{l}={t}")
            })
            .collect();
        out.push(std::format!("sel {} F2 {:?}", v.sel(), v.alternate()));
        out
    }
    let label = vw(g).alternate();
    let mut c = *g;
    let ev = c.key(Key::F2);
    assert_eq!(
        label.is_some(),
        ev != GenEvent::Ignored,
        "{what}: row {:?} label {label:?} F2 {ev:?}",
        g.ui.row(&g.s)
    );
    // the label names a change the key makes (the row's label / value or the F2 label flips), and
    // no label means the screen stays unchanged: the event alone cannot tell a label that does
    // nothing
    let (before, after) = (shown(g), shown(&c));
    assert_eq!(
        before != after,
        label.is_some(),
        "{what}: row {:?} label {label:?}: shown {before:?} -> {after:?}",
        g.ui.row(&g.s)
    );
}

#[test]
fn the_f2_label_is_shown_exactly_when_the_key_changes_something() {
    for &from in Kind::ALL.iter() {
        for &kind in Kind::ALL.iter() {
            for mode in ModMode::ALL {
                for presses in 0..2 {
                    // The F2 choices made in `from` stay when F1 moves to `kind`.
                    let mut g = Rig::new();
                    g.ui.set_kind(&mut g.s, from);
                    for _ in 0..12 {
                        for _ in 0..presses {
                            g.key(Key::F2);
                        }
                        g.key(Key::F4);
                    }
                    g.ui.set_kind(&mut g.s, kind);
                    g.s.set_mod_mode(mode);
                    for _ in 0..12 {
                        let what = std::format!("{from:?} -> {kind:?} {mode:?} x{presses}");
                        assert_f2_label_matches_key(&g, &what);
                        g.key(Key::F2);
                        assert_f2_label_matches_key(&g, &what);
                        g.key(Key::F4);
                    }
                }
            }
        }
    }
}
