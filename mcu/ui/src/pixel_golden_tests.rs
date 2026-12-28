//! Pixel goldens: one CRC-32 per named state of the product screen over the whole 320 x 240 frame,
//! taken twice (the screen swept band by band in order, and every band drawn alone in reverse order
//! into a fresh buffer). The table is `pixel_golden_table.rs`; a changed picture fails by state
//! name.

extern crate std;
use crate::BandFrame;
use crate::fixture::run_peak;
use crate::menu::{Key, Setting};
use crate::menu_harness::{Menu, every_menu_page};
use crate::screen::{self, FftShown, Overlay, Page, Screen};
use crate::{BAND_BYTES, BANDS, FRAME_BYTES, Frame, Image};
use scope_core::timebase::Tb;
use std::boxed::Box;
use std::format;
use std::string::String;
use std::vec::Vec;

#[path = "pixel_golden_table.rs"]
mod table;

/// One state: what `screen::draw` needs, owned.
struct Case {
    name: String,
    menu: Menu,
    fx: crate::fixture::Fixture,
    page: Page,
    overlay: Overlay<crate::about::About<'static>>,
    held: bool,
    /// Changes of the screen fields the fixture does not hold.
    edit: for<'a> fn(Screen<'a>) -> Screen<'a>,
}

fn same<'a>(v: Screen<'a>) -> Screen<'a> {
    v
}

impl Case {
    fn new(name: impl Into<String>) -> Case {
        Case {
            name: name.into(),
            menu: Menu::default(),
            fx: crate::fixture::Fixture::default(),
            page: Page::Scope,
            overlay: Overlay::None,
            held: false,
            edit: same,
        }
    }

    fn draw(&self, f: &mut Frame) {
        let v = self.fx.screen(self.page, &self.menu.menu, &self.menu.user, self.overlay);
        let v = (self.edit)(Screen { trig_means: [3, -4], ..v });
        screen::draw(f, &v, self.held);
    }
}

/// CRC-32 (IEEE, reflected) of `bytes`.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The screen swept band by band, 0 to 29, through one buffer (as the firmware draws a full frame).
fn swept(c: &Case) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut Frame::new(), |f| c.draw(f));
    img
}

/// Every band drawn alone, last first, each into its own buffer.
fn banded(c: &Case) -> Vec<u8> {
    let mut out = std::vec![0u8; FRAME_BYTES];
    for b in (0..BANDS).rev() {
        let mut f = Box::new(Frame::new());
        f.begin(b);
        c.draw(&mut f);
        out[b * BAND_BYTES..(b + 1) * BAND_BYTES].copy_from_slice(f.as_bytes());
    }
    out
}

fn menu_after(keys: &[Key]) -> Menu {
    let mut m = Menu::default();
    for (i, k) in keys.iter().enumerate() {
        m.key(*k, 100 * (i as u32 + 1));
    }
    m
}

/// Every page of every menu level under `user`'s choices, the menu open over the scope screen.
/// `only` keeps the states whose name has it.
fn menu_page_cases(user: &crate::menu::UserSettings, prefix: &str, only: &str) -> Vec<Case> {
    every_menu_page(user)
        .into_iter()
        .filter(|(label, _)| label.contains(only))
        .map(|(label, menu)| Case { menu, ..Case::new(format!("{prefix}{label}")) })
        .collect()
}

/// The scope screen with the channels: default, one channel off, both off, AC and GND coupling,
/// 10X probe.
fn channel_cases() -> Vec<Case> {
    use scope_core::fe::Coupling;
    let mut out = Vec::new();
    out.push(Case::new("scope default"));
    let mut c = Case::new("scope CH1 only");
    c.fx.shown.ch[1].on = false;
    out.push(c);
    let mut c = Case::new("scope CH2 only");
    c.fx.shown.ch[0].on = false;
    out.push(c);
    let mut c = Case::new("scope both off");
    c.fx.shown.ch[0].on = false;
    c.fx.shown.ch[1].on = false;
    out.push(c);
    let mut c = Case::new("scope AC and GND coupling");
    c.fx.shown.ch[0].coupling = Coupling::Ac;
    c.fx.shown.ch[1].coupling = Coupling::Gnd;
    out.push(c);
    let mut c = Case::new("scope 10X probe CH1, range 5");
    c.menu.set(Setting::Ch1Probe, 2);
    c.fx.shown.ch[0].range = 5;
    out.push(c);
    out
}

/// The scope screen of the acquisition: stopped, single, normal sweep with a falling slope, peak
/// detect on a slow timebase, a fast timebase, not triggered.
fn acquisition_cases() -> Vec<Case> {
    use scope_core::acq::{AcqMode, Slope, Sweep};
    let mut out = Vec::new();
    let mut c = Case::new("scope stopped");
    c.held = true;
    out.push(c);
    let mut c = Case::new("scope stopped single");
    c.held = true;
    c.fx.shown.sweep = Sweep::Single;
    out.push(c);
    let mut c = Case::new("scope normal sweep, falling, source CH2");
    c.fx.shown.sweep = Sweep::Normal;
    c.fx.shown.slope = Slope::Falling;
    c.fx.shown.trig_source = scope_core::channel::ChannelId::Ch2;
    out.push(c);
    let mut c = Case::new("scope peak detect, slow timebase");
    c.fx.shown.mode = AcqMode::Peak;
    c.fx.shown.tb = Tb::Ms500;
    out.push(c);
    let mut c = Case::new("scope fast timebase");
    c.fx.shown.tb = Tb::Ns20;
    out.push(c);
    let mut c = Case::new("scope not triggered");
    c.edit = |v| Screen { triggered: false, ..v };
    out.push(c);
    out
}

/// The scope screen with the counter (with and without a reading) and with each cursor type.
fn counter_and_cursor_cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut c = Case::new("scope no counter reading");
    c.menu.set(Setting::Counter, 1);
    c.edit = |v| Screen { counter_freq: None, ..v };
    out.push(c);
    let mut c = Case::new("scope counter");
    c.menu.set(Setting::Counter, 1);
    out.push(c);
    for (name, kind) in [("cursor CH1 V", 1), ("cursor CH2 V", 2), ("cursor time", 3)] {
        let mut c = Case::new(format!("scope {name}"));
        c.menu.set(Setting::CursorType, kind);
        out.push(c);
    }
    out
}

/// The scope screen with FFT (alone and with cursors), XY, Math, the measurements and a reference
/// wave.
fn analysis_cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut c = Case::new("scope FFT");
    c.edit = |v| Screen {
        fft: FftShown {
            cfg: Some(scope_core::fft::Fft { on: true, ..scope_core::fft::Fft::default() }),
            peak: run_peak(1000, 100),
            ..FftShown::default()
        },
        ..v
    };
    out.push(c);
    let mut c = Case::new("scope FFT with cursors");
    c.menu.set(Setting::CursorType, 3);
    c.edit = |v| Screen {
        fft: FftShown {
            cfg: Some(scope_core::fft::Fft { on: true, ..scope_core::fft::Fft::default() }),
            peak: run_peak(1000, 100),
            ..FftShown::default()
        },
        ..v
    };
    out.push(c);
    let mut c = Case::new("scope XY");
    c.fx.shown.xy = true;
    out.push(c);
    let mut c = Case::new("scope math A+B");
    c.menu.user.set_math(1);
    out.push(c);
    let mut c = Case::new("scope measure all");
    c.menu.user.set_show(3);
    out.push(c);
    let mut c = Case::new("scope measure stats");
    c.menu.user.set_show(2);
    c.menu.user.set_measures(0b11_1111);
    out.push(c);
    let mut c = Case::new("scope REF A");
    c.edit = |v| {
        let mut refs = crate::refs::RefShown::new();
        refs.set_shown(
            0,
            scope_core::refwave::Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 },
        );
        Screen { refs, ..v }
    };
    out.push(c);
    out
}

/// The scope screen with the battery low on external power, a full battery, and each note tone
/// short and long over the open menu.
fn power_and_note_cases() -> Vec<Case> {
    use crate::note::{Note, Tone};
    let mut out = Vec::new();
    let mut c = Case::new("scope battery low and external power");
    c.edit = |v| Screen {
        power: crate::main_screen::PowerInput {
            battery_bars: Some(0),
            external: true,
            low_battery_off: true,
        },
        ..v
    };
    out.push(c);
    let mut c = Case::new("scope battery full");
    c.edit = |v| Screen {
        power: crate::main_screen::PowerInput {
            battery_bars: Some(4),
            external: false,
            low_battery_off: false,
        },
        ..v
    };
    out.push(c);
    for (name, tone) in [("info", Tone::Info), ("hint", Tone::Hint), ("error", Tone::Error)] {
        let mut c = Case::new(format!("scope note {name}"));
        c.fx.note = Note::showing("Saved to slot 3", tone);
        out.push(c);
        let mut c = Case::new(format!("scope note {name} long, menu open"));
        c.fx.note = Note::showing("A rather long note text that has to fit its line", tone);
        c.menu = menu_after(&[Key::Trigger]);
        out.push(c);
    }
    out
}

/// The scope screen with the About and the image panels, and every test screen.
fn panel_cases() -> Vec<Case> {
    let mut out = Vec::new();
    let mut c = Case::new("scope About panel");
    c.overlay = Overlay::About(crate::about::About {
        model: "HDS307S",
        serial: "0123456",
        firmware: "t",
        image_id: 0x1234,
        v3: Some((1, 2)),
        on_ms: 5000,
    });
    out.push(c);
    for (name, n) in [
        (
            "missing",
            crate::fpga_image::ImageNote {
                missing: true,
                ready: 0,
                id: 0,
                map_rev: 0,
                expect: fpgamap::image::EXPECTED,
                kind: None,
            },
        ),
        (
            "other id",
            crate::fpga_image::ImageNote {
                missing: false,
                ready: 1,
                id: 7,
                map_rev: 3,
                expect: fpgamap::image::EXPECTED,
                kind: None,
            },
        ),
    ] {
        let mut c = Case::new(format!("scope image panel {name}"));
        c.overlay = Overlay::Image(n);
        out.push(c);
    }
    for (i, (name, _)) in crate::screens::ALL.iter().enumerate() {
        let mut c = Case::new(format!("test screen {name}"));
        c.page = Page::Test(i);
        out.push(c);
    }
    out
}

/// Every state of the scope screen: channels, acquisition, counter and cursors, FFT and Math, power
/// and notes, the panels and the test screens.
fn scope_cases() -> Vec<Case> {
    let mut out = Vec::new();
    out.extend(channel_cases());
    out.extend(acquisition_cases());
    out.extend(counter_and_cursor_cases());
    out.extend(analysis_cases());
    out.extend(power_and_note_cases());
    out.extend(panel_cases());
    out
}

/// Popups, prompts and the Upgrade box of the open menu over the scope screen, and the decode bus
/// row.
fn popup_cases() -> Vec<Case> {
    use crate::menu::{Act, UpgradeState};
    let mut out = Vec::new();
    let mut c = Case::new("popup Type list, first item");
    c.menu = menu_after(&[Key::Measure, Key::F1, Key::F3]);
    assert!(c.menu.list_open());
    out.push(c);
    let mut c = Case::new("popup Type list, three checked, highlight moved");
    c.menu = menu_after(&[
        Key::Measure,
        Key::F1,
        Key::F3,
        Key::F3,
        Key::F3,
        Key::F3,
        Key::Down,
        Key::Down,
    ]);
    assert!(c.menu.list_open());
    out.push(c);
    let mut c = Case::new("popup measure cursor page, radio B");
    c.menu = menu_after(&[Key::Measure, Key::F2, Key::F1, Key::F3]);
    out.push(c);
    let mut c = Case::new("popup Save File note Saved");
    c.menu = menu_after(&[Key::Save, Key::F3]);
    c.menu.set_note(Act::SaveFile, "Saved");
    out.push(c);
    let mut c = Case::new("popup Save File note error");
    c.menu = menu_after(&[Key::Save, Key::F3]);
    c.menu.set_note(Act::SaveFile, "No drive");
    out.push(c);
    let open_upgrade = || menu_after(&[Key::System, Key::F2]);
    let mut c = Case::new("upgrade Again? prompt");
    c.menu = open_upgrade();
    c.menu.key(Key::F3, 1000);
    out.push(c);
    let mut c = Case::new("upgrade armed");
    c.menu = open_upgrade();
    c.menu.menu.set_inputs(c.menu.menu.inputs().with_upgrade(UpgradeState::Armed));
    out.push(c);
    let mut c = Case::new("upgrade error");
    c.menu = open_upgrade();
    c.menu.menu.set_inputs(c.menu.menu.inputs().with_upgrade(UpgradeState::Error));
    out.push(c);
    let mut c = Case::new("upgrade armed, note shown");
    c.menu = open_upgrade();
    c.menu.menu.set_inputs(c.menu.menu.inputs().with_upgrade(UpgradeState::Armed));
    c.fx.note = crate::note::Note::showing("Upgrade armed", crate::note::Tone::Info);
    out.push(c);
    // Measure > Decode > UART, on: the bus row (menu closed), with and without entries
    let decode_on =
        || menu_after(&[Key::Measure, Key::F4, Key::F1, Key::F1, Key::Return, Key::Return]);
    let mut c = Case::new("decode UART on, empty bus row");
    c.menu = decode_on();
    assert!(c.menu.decode().on && !c.menu.is_open());
    out.push(c);
    let mut c = Case::new("decode UART held with entries");
    c.menu = decode_on();
    c.held = true;
    c.edit = |v| {
        use scope_core::decode::uart::{Entry, Fault};
        static ENTRIES: [Entry; 2] =
            [Entry::uart(400, 800, 0x41, Fault::None), Entry::uart(900, 1100, 0x42, Fault::Parity)];
        Screen {
            decode: screen::Decoded {
                entries: &ENTRIES,
                per_px_q8: 4 * 256,
                stamp: 1,
                idle: None,
                page: None,
            },
            ..v
        }
    };
    out.push(c);
    out.push(dali_case());
    out
}

/// The bus row of DALI: a query, its answer, a level for all lamps and a broken frame.
fn dali_case() -> Case {
    let mut c = Case::new("decode DALI held with entries");
    let dali = scope_core::decode::menu::Protocol::ALL.len() as u8;
    let o = scope_core::decode::menu::DecodeItem::Decode.put(c.menu.decode(), dali);
    c.menu.user.set_decode(o);
    c.held = true;
    c.edit = |v| {
        use scope_core::decode::list::{Entry, Fault, Kind};
        static ENTRIES: [Entry; 6] = [
            Entry::new(Kind::Device, 140, 499, 0x07, Fault::None),
            Entry::new(Kind::Command, 500, 819, 0xA0, Fault::None),
            Entry::new(Kind::Data, 960, 1319, 0xFE, Fault::None),
            Entry::new(Kind::Device, 1460, 1819, 0xFE, Fault::None),
            Entry::new(Kind::Command, 1820, 2139, 0x80, Fault::None),
            Entry::new(Kind::Error, 2280, 2799, 0, Fault::Length),
        ];
        Screen {
            decode: screen::Decoded {
                entries: &ENTRIES,
                per_px_q8: 10 * 256,
                stamp: 1,
                idle: None,
                page: None,
            },
            ..v
        }
    };
    c
}

/// The meter page: link states, every function, hold, REL, statistics, notes. Payloads b1..b7 as
/// the chip sends them (dmm_tests `pl`: code / range nibbles, count big endian, b4..b7).
fn dmm_cases() -> Vec<Case> {
    use dmm::{Link, Session};
    fn running() -> Session {
        let mut d = Session::new();
        let _ = d.enter();
        d.set_link(Link::Running);
        d
    }
    fn case(name: &str, d: Session) -> Case {
        let mut c = Case::new(format!("meter {name}"));
        c.page = Page::Dmm;
        c.fx.dmm_ui = d;
        c
    }
    let frame = |payload: [u8; 7]| {
        let mut d = running();
        let _ = d.frame(&payload);
        d
    };
    let dcv = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0];
    let mut out = Vec::new();
    out.push(case("off", Session::new()));
    let mut d = Session::new();
    let _ = d.enter();
    out.push(case("starting", d));
    out.push(case("started, no reading", frame([0x30, 0, 0, 0, 0, 0x20, 0])));
    out.push(case("DC V", frame(dcv)));
    let mut d = frame(dcv);
    d.set_hold(true);
    out.push(case("DC V hold", d));
    let mut d = frame(dcv);
    d.set_note(dmm::Note::NoRangeSteps);
    out.push(case("DC V note", d));
    let mut d = frame(dcv);
    let _ = crate::dmm_screen::key(&mut d, Key::Return);
    let _ = d.frame(&dcv);
    out.push(case("DC V statistics", d));
    out.push(case("DC V REL", frame([0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0x40])));
    out.push(case("AC V", frame([0x32, 0x04, 0xD2, 0x10, 0x02, 0x20, 0])));
    out.push(case("DC mV", frame([0x12, 0x01, 0xF4, 0x03, 0x01, 0x20, 0])));
    out.push(case("DC A", frame([0x52, 0x00, 0x64, 0x10, 0x01, 0x20, 0])));
    out.push(case("DC mA", frame([0x72, 0x00, 0x64, 0x10, 0x01, 0x20, 0])));
    out.push(case("DC uA", frame([0x92, 0x00, 0x0C, 0x00, 0x01, 0x20, 0])));
    out.push(case("AC mA", frame([0x72, 0x00, 0x64, 0x10, 0x02, 0x20, 0])));
    out.push(case("ohm 2k", frame([0xB1, 0x04, 0xD2, 0x10, 0x00, 0x20, 0x10])));
    out.push(case("ohm overload", frame([0xB1, 0xFF, 0xFF, 0x10, 0x00, 0x20, 0x10])));
    out.push(case("continuity", frame([0xB0, 0x00, 0x12, 0x20, 0x00, 0x20, 0x08])));
    out.push(case("continuity overload", frame([0xB0, 0xFF, 0xFF, 0x20, 0x00, 0x20, 0x08])));
    out.push(case("diode", frame([0xB0, 0x02, 0x58, 0x08, 0x00, 0x20, 0x02])));
    out.push(case("capacitance uF", frame([0xE2, 0x00, 0x64, 0x10, 0x00, 0x40, 0])));
    out.push(case("capacitance nF", frame([0xE2, 0x00, 0x64, 0x10, 0x00, 0x80, 0])));
    // only the System key opens a menu over the meter page
    for (name, keys) in [
        ("DC V with System menu", &[Key::System][..]),
        ("DC V with System > System menu", &[Key::System, Key::F2][..]),
    ] {
        let mut c = case(name, frame(dcv));
        for (i, k) in keys.iter().enumerate() {
            let e = c.menu.overlay_key(*k, 10 * i as u32, false);
            assert!(i > 0 || e == crate::menu::Event::Redraw);
        }
        out.push(c);
    }
    out
}

/// The generator page: every shape, the modulation modes, the ARB preview (built-in, loaded file,
/// no table), the row cursor, the output state, the menus over it.
#[expect(
    clippy::vec_init_then_push,
    reason = "the test appends the golden cases one by one, each with its own check in between; a vec! literal would lose that"
)]
fn gen_cases() -> Vec<Case> {
    use scope_core::gen::{Arb, Gen, Shape};
    use scope_core::gen_settings::{Kind, ModMode};
    fn case(name: &str, shape: Shape, f_uhz: u64) -> Case {
        let mut c = Case::new(format!("generator {name}"));
        c.page = Page::Gen;
        let crate::fixture::Fixture { gen, gen_ui, .. } = &mut c.fx;
        gen_ui.take(gen, Some(&Gen { shape, f_uhz, ..Gen::default() }));
        c
    }
    let pulse = Shape::Pulse { duty: 400, rise_ns: 20_000, fall_ns: 50_000 };
    let mut out = Vec::new();
    out.push(case("sine", Shape::Sine, 1_000_000_000));
    out.push(case("square", Shape::Square { duty: 300 }, 1_000_000_000));
    out.push(case("ramp", Shape::Ramp { symmetry: 250 }, 1_000_000_000));
    out.push(case("pulse", pulse, 10_000_000_000));
    let mut c = case("pulse, rows scrolled", pulse, 10_000_000_000);
    for _ in 0..6 {
        let crate::fixture::Fixture { gen, gen_ui, .. } = &mut c.fx;
        gen_ui.key(gen, Key::F4);
    }
    out.push(c);
    let mut c = case("sine output off", Shape::Sine, 1_000_000_000);
    c.fx.gen.on = false;
    out.push(c);
    let mut c = case("sine 50 ohm, rows moved", Shape::Sine, 1_000_000_000);
    c.fx.gen.set_high_z(false);
    for _ in 0..8 {
        let crate::fixture::Fixture { gen, gen_ui, .. } = &mut c.fx;
        gen_ui.key(gen, Key::F4);
    }
    out.push(c);
    let mut c = case("DC", Shape::Sine, 1_000_000_000);
    c.fx.gen.set_kind(Kind::Dc);
    out.push(c);
    for (name, mode) in [
        ("sweep", ModMode::Sweep),
        ("AM", ModMode::Am),
        ("FM", ModMode::Fm),
        ("burst", ModMode::Burst),
    ] {
        let mut c = case(&format!("sine {name}"), Shape::Sine, 1_000_000_000);
        c.fx.gen.set_mod_mode(mode);
        out.push(c);
    }
    out.push(case("ARB built-in", Shape::Arb(Arb::ALL[2]), 1_000_000_000));
    let mut c = case("ARB file loaded", Shape::File(3), 1_000_000_000);
    for i in 0..scope_core::gen::TABLE_LEN {
        c.fx.arb_table
            .sample(i, scope_core::gen::sample(Shape::Ramp { symmetry: 700 }, 1_000_000_000, i));
    }
    c.fx.arb_table.done(3);
    out.push(c);
    out.push(case("ARB file not loaded", Shape::File(3), 1_000_000_000));
    let mut c = case("sine note", Shape::Sine, 1_000_000_000);
    c.fx.note = crate::note::Note::showing("Amplitude limited to 2.5 Vpp", crate::note::Tone::Hint);
    out.push(c);
    for (name, keys) in [
        ("pulse with Save menu", &[Key::Save][..]),
        ("pulse with Save > File page", &[Key::Save, Key::F3][..]),
        ("pulse with System menu", &[Key::System][..]),
        ("pulse with System > System page", &[Key::System, Key::F2][..]),
    ] {
        let mut c = case(name, pulse, 10_000_000_000);
        for (i, k) in keys.iter().enumerate() {
            let e = c.menu.overlay_key(*k, 10 * i as u32, true);
            assert!(i > 0 || e == crate::menu::Event::Redraw);
        }
        out.push(c);
    }
    out
}

fn corpus() -> Vec<Case> {
    let mut out = popup_cases();
    out.extend(scope_cases());
    out.extend(dmm_cases());
    out.extend(gen_cases());
    out.extend(menu_page_cases(&crate::menu::UserSettings::new(), "menu ", ""));
    for &p in scope_core::decode::menu::Protocol::ALL {
        let mut u = crate::menu::UserSettings::new();
        let on = scope_core::decode::menu::DecodeOptions {
            on: true,
            ..scope_core::decode::menu::DEFAULT
        };
        u.set_decode(scope_core::decode::menu::with_protocol(on, p));
        out.extend(menu_page_cases(&u, &format!("menu decode {} ", p.name()), ">Decode"));
    }
    out
}

#[test]
fn the_screens_keep_their_pixels() {
    let cases = corpus();
    let mut seen = std::collections::BTreeSet::new();
    let mut got: Vec<(String, u32)> = Vec::new();
    let mut bad: Vec<String> = Vec::new();
    for c in &cases {
        assert!(seen.insert(c.name.clone()), "two states are named '{}'", c.name);
        let img = swept(c);
        let crc = crc32(img.as_bytes());
        // Review aid: PIXEL_GOLDEN_PPM=<empty dir> writes one picture per state (key colour dark
        // grey).
        if let Some(dir) = std::env::var_os("PIXEL_GOLDEN_PPM") {
            let file = c.name.replace(|ch: char| !ch.is_ascii_alphanumeric(), "_");
            crate::tests::write_ppm(
                &img,
                std::path::Path::new(&dir).join(format!("{file}.ppm")).to_str().unwrap(),
            );
        }
        if crc32(&banded(c)) != crc {
            bad.push(format!(
                "{}: the bands drawn alone give another picture than the swept frame",
                c.name
            ));
        }
        got.push((c.name.clone(), crc));
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    // A state that looks like another proves nothing for its own change: the pairs below look alike
    // on purpose (the Info and Hint tones are both white; XY and the stop / single marks draw no
    // overlay pixel of their own; test screen 2 holds the number of the deleted skeleton with an
    // all-key screen).
    const ALIKE: [(&str, &str); 5] = [
        ("test screen key", "test screen reserved"),
        ("scope note hint", "scope note info"),
        ("scope note hint long, menu open", "scope note info long, menu open"),
        ("scope XY", "scope default"),
        ("scope stopped single", "scope stopped"),
    ];
    for (i, (a, ha)) in got.iter().enumerate() {
        for (b, hb) in &got[i + 1..] {
            // a Decode page that holds no protocol item is the same page of every protocol
            let allowed = (a.starts_with("menu decode ") && b.starts_with("menu decode "))
                || ALIKE.iter().any(|&(x, y)| (x == a && y == b) || (x == b && y == a));
            assert!(
                ha != hb || allowed,
                "'{a}' and '{b}' draw the same picture: the state does not show what it is named for"
            );
        }
    }
    if std::env::var_os("PIXEL_GOLDEN_RENEW").is_some() {
        let mut text = String::from(
            "//! CRC-32 of the frame bytes of each named state (`pixel_golden_tests.rs`).\n\npub(super) const GOLDEN: &[(&str, u32)] = &[\n",
        );
        for (n, h) in &got {
            text.push_str(&format!("    ({n:?}, {h:#010X}),\n"));
        }
        text.push_str("];\n");
        std::fs::write(concat!(env!("CARGO_MANIFEST_DIR"), "/src/pixel_golden_table.rs"), text)
            .unwrap();
        // a run with the variable set never passes: it only writes the table, and the comparison
        // below would read the old compiled-in one; a gate with the variable set in its environment
        // fails here
        panic!("the table is renewed: run again without PIXEL_GOLDEN_RENEW to compare against it");
    }
    let mut fails = Vec::new();
    for (n, h) in &got {
        match table::GOLDEN.iter().find(|(g, _)| g == n) {
            None => fails.push(format!("{n}: not in the table (got {h:#010X})")),
            Some((_, w)) if w != h => {
                fails.push(format!("{n}: {h:#010X}, the table has {w:#010X}"));
            }
            _ => {}
        }
    }
    for (g, _) in table::GOLDEN {
        if !got.iter().any(|(n, _)| n == g) {
            fails.push(format!("{g}: in the table, no longer drawn"));
        }
    }
    assert!(
        fails.is_empty(),
        "{} state(s) look different:\n{}\nIf the change is wanted, look at the host render of each state, then renew the table with\n  cd hds307s/mcu && PIXEL_GOLDEN_RENEW=1 cargo test -p ui --target x86_64-unknown-linux-gnu the_screens_keep_their_pixels\n(this run ends with a failure once the table is written), run the test again without the variable and commit the diff of ui/src/pixel_golden_table.rs.",
        fails.len(),
        fails.join("\n")
    );
}
