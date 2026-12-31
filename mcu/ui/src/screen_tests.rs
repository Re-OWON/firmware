//! ui::screen::draw against a reference composition of the scope stages (`legacy`: the same calls
//! in the same order, copied from fw/src/pass/screen.rs): the z-order must stay and every frame
//! byte of those stages be equal. Stats, All, trend, mask, segment readout and event list are not
//! in the copy; they have their own tests.

use crate::band_work::{BandWork, Direct};
use crate::fixture::{fft_texts, run_peak};
use crate::screen::{self, FftShown, LabelInputs, Overlay, Page, RunMarks, Screen, SpectrumTexts};
use crate::*;
use core::cell::Cell;
use scope_core::channel::ChannelId;
use scope_core::measure::LevelUnit;
use scope_core::measure::Source;
use scope_core::setup::Setup;
use scope_core::timebase::Tb;
use scope_core::user::Probe;
extern crate std;
use std::boxed::Box;

/// A running acquisition, not triggered.
const RUN: RunMarks = RunMarks { started: true, held: false, triggered: false };

struct Own {
    menu: crate::menu_harness::Menu, // the menu + its choices (the fw: Menu + App::settings)
    fx: crate::fixture::Fixture,
}

impl core::ops::Deref for Own {
    type Target = crate::fixture::Fixture;
    fn deref(&self) -> &crate::fixture::Fixture {
        &self.fx
    }
}

impl core::ops::DerefMut for Own {
    fn deref_mut(&mut self) -> &mut crate::fixture::Fixture {
        &mut self.fx
    }
}

fn own() -> Own {
    Own { menu: crate::menu_harness::Menu::default(), fx: crate::fixture::Fixture::default() }
}

/// Every kind of `source` at `milli_hz`.
fn meas_all(source: Source, milli_hz: u64) -> screen::MeasShown {
    let value = Some(scope_core::measure::Value::MilliHz(milli_hz));
    screen::MeasShown { source, values: [value; _], ..screen::MeasShown::NEW }
}

fn view<'a>(o: &'a Own, page: Page, overlay: Overlay<about::About<'a>>) -> Screen<'a> {
    Screen { trig_means: [3, -4], ..o.fx.screen(page, &o.menu.menu, &o.menu.user, overlay) }
}

/// The reference composition of the scope screen, call for call.
fn legacy(frame: &mut Frame, v: &Screen<'_>, held: bool) {
    let Screen { menu, user, cursors, shown, split, tb, .. } = *v;
    let mut text = main_screen::LiveText::new();
    let held = v.running && held;
    let run = RunMarks { started: v.running, held, triggered: v.triggered };
    let live = main_screen::live(
        &screen::live_input(menu, user, (shown, split, tb), run, v.power, v.trig_means),
        &mut text,
        main_screen::TextBlocks::ALL,
    );
    // The look's status cells over an open menu (above the tray)
    let plot = v.fft.plot(user, shown);
    let live = main_screen::MainView { menu_open: menu.is_open(), plot, ..live };
    main_screen::draw(frame, &live);
    let cursor_kind = cursor::Kind::on_picture(user, shown);
    let math_label = screen::math_label(user, shown, v.fft.is_on());
    let block = fft_label::Block::shown(v.fft.label().block(), math_label.is_some());
    let bottom = screen::meas_bottom(menu);
    let places = main_screen::left_texts((user, shown), cursors, block, &v.refs, bottom);
    fft_label::draw(frame, v.fft.label());
    fft_label::draw_axis(frame, v.fft.label(), |cell| {
        cell.x1 < crate::readouts::counter_row_start(screen::counter_on(user), v.mask.is_some())
            && cursor::clear_of_lines(cursors, cursor_kind, cell)
            && places.leave(cell, bottom)
    });
    fft_label::draw_math(
        frame,
        scope_core::chan_math::MATH_OPTIONS.get(user.math() as usize),
        math_label,
        user.math_level_unit(),
        Direct,
    );
    cursor::draw_stacked(
        frame,
        cursors,
        cursor_kind,
        (&screen::cursor_scale(user, shown, tb), Direct),
        cursor::Active::from_menu(user),
        v.cursor_focus,
        places.readout,
    );
    let refs = &v.refs;
    if refs.mask() != 0 || refs.missing().is_some() {
        main_screen::ref_info(frame, refs, places.ref_top);
    }
    let src = user.measure_source();
    let mv = measure_view::MeasureView {
        mask: user.measures_shown(),
        ch: src,
        values: v.meas_values.of(src),
        unit: user.level_unit(),
        edge_limit_ps: scope_core::measure::edge_limit_ps(shown),
        lines: places.measure_lines,
    };
    measure_view::draw(frame, &mv, bottom, Direct);
    if user.get(menu::Setting::Counter) == 1 {
        readouts::draw_counter(frame, shown.trig_source, v.counter_freq, Direct);
    }
    decode_view::draw(
        frame,
        &decode_view::view(
            menu,
            user,
            v.decode.entries,
            v.decode.idle,
            v.decode.per_px_q8,
            v.decode.part,
        ),
    );
    if menu.is_open() {
        main_screen::menu_cells(frame, &live);
    }
    menu::draw(frame, &menu::view(menu, user, screen::fft_items(v.fft.cfg())));
    if menu.selfcal_running() {
        menu::selfcal_panel(frame);
    }
    match v.overlay {
        Overlay::About(a) => about::draw(frame, &a),
        Overlay::Image(n) => fpga_image::draw(frame, &n),
        Overlay::None => {}
    }
    v.note.draw(frame);
}

fn render(f: impl FnMut(&mut Frame)) -> Box<Image> {
    let mut img = Box::new(Image::new());
    img.render(&mut Frame::new(), f);
    img
}

fn same_as_legacy(v: &Screen<'_>, held: bool) {
    let old = render(|f| legacy(f, v, held));
    let new = render(|f| screen::draw(f, v, held));
    assert!(
        old.as_bytes() == new.as_bytes(),
        "ui::screen::draw differs from the legacy composition"
    );
}

#[test]
fn scope_screen_equals_the_legacy_composition() {
    let o = own();
    same_as_legacy(&view(&o, Page::Scope, Overlay::None), false);
    same_as_legacy(&view(&o, Page::Scope, Overlay::None), true);
}

#[test]
fn scope_screen_with_menu_cursors_counter_and_note_equals_the_legacy_composition() {
    let mut o = own();
    o.menu.set(menu::Setting::CursorType, 1);
    o.menu.set(menu::Setting::Counter, 1);
    o.menu.set(menu::Setting::MeasureOn, 1);
    o.menu.key(menu::Key::Measure, 0);
    assert!(o.menu.is_open());
    same_as_legacy(&view(&o, Page::Scope, Overlay::None), false);
    o.menu.key(menu::Key::Cursor, 0);
    same_as_legacy(&view(&o, Page::Scope, Overlay::None), true);
}

#[test]
fn overlays_equal_the_legacy_composition_and_about_beats_nothing() {
    let o = own();
    let a = about::About {
        model: "HDS307S",
        tag: "HDS272SE_1",
        serial: "0",
        firmware: "t",
        image_id: 0x1234,
        v3: Some((1, 2)),
        on_ms: 5000,
        display: scope_core::display_id::DisplayKind::Type1,
    };
    let n = fpga_image::ImageNote {
        missing: false,
        ready: 1,
        id: 7,
        map_rev: 3,
        expect: fpgamap::image::EXPECTED,
        kind: None,
    };
    same_as_legacy(&view(&o, Page::Scope, Overlay::About(a)), false);
    same_as_legacy(&view(&o, Page::Scope, Overlay::Image(n)), false);
    let plain = render(|f| screen::draw(f, &view(&o, Page::Scope, Overlay::None), false));
    let with = render(|f| screen::draw(f, &view(&o, Page::Scope, Overlay::Image(n)), false));
    assert!(plain.as_bytes() != with.as_bytes(), "the image panel is drawn");
}

#[test]
fn other_pages_draw_their_own_screen() {
    let o = own();
    let gv = view(&o, Page::Gen, Overlay::None);
    let gen = render(|f| {
        gen_screen::draw(
            f,
            &gen_screen::view(&o.gen, &o.gen_ui)
                .with_power(crate::main_screen::PowerShown::of(gv.power)),
        );
    });
    assert!(gen.as_bytes() == render(|f| screen::draw(f, &gv, false)).as_bytes());
    let dv = view(&o, Page::Dmm, Overlay::None);
    let dmm = render(|f| {
        dmm_screen::draw(
            f,
            &dmm_screen::view(&o.dmm_ui).with_power(crate::main_screen::PowerShown::of(dv.power)),
        );
    });
    assert!(dmm.as_bytes() == render(|f| screen::draw(f, &dv, false)).as_bytes());
    let test = render(|f| (screens::ALL[0].1)(f));
    assert!(
        test.as_bytes()
            == render(|f| screen::draw(f, &view(&o, Page::Test(0), Overlay::None), false))
                .as_bytes()
    );
    // an out-of-range test screen index is the live screen
    let live = render(|f| screen::draw(f, &view(&o, Page::Scope, Overlay::None), false));
    assert!(
        live.as_bytes()
            == render(|f| screen::draw(f, &view(&o, Page::Test(usize::MAX), Overlay::None), false))
                .as_bytes()
    );
}

#[test]
fn meas_bottom_is_above_the_open_menu_bar() {
    let mut m = crate::menu_harness::Menu::default();
    assert_eq!(screen::meas_bottom(&m), cursor::ROW_MAX - 1);
    m.key(menu::Key::Measure, 0);
    assert_eq!(screen::meas_bottom(&m), menu::BAR_TOP - 2);
}

#[test]
fn cursor_scale_and_tip_vdiv_follow_the_probe_factor() {
    // a different probe, range and position per channel, so that a swapped channel or an ignored
    // factor changes a literal below (VDIV_UV[9] = 500 mV, VDIV_UV[6] = 50 mV)
    let mut m = crate::menu_harness::Menu::default();
    m.user.set(menu::Setting::Ch1Probe, 2); // 1000X
    m.user.set(menu::Setting::Ch2Probe, 3); // 100X
    let mut s = Setup::default();
    s.ch[0].range = 9;
    s.ch[1].range = 6;
    s.ch[0].pos = 25;
    s.ch[1].pos = -7;
    let sc = screen::cursor_scale(&m.user, &s, s.tb);
    assert_eq!(sc.vdiv_uv, [500_000_000, 5_000_000]);
    assert_eq!(sc.trig_col, i64::from(cursor::COL_MIN + 150));
    let centre = (cursor::ROW_MIN + cursor::ROW_MAX) / 2;
    assert_eq!(sc.zero_row, [centre - 25, centre + 7]);
}

/// A time cursor on the trigger marker's column reads 0 at every horizontal position and timebase,
/// the next column reads one pixel of time, the largest positions at the fastest timebase do not
/// overflow.
#[test]
#[expect(
    clippy::field_reassign_with_default,
    reason = "the test starts from the default and sets only the fields it is about; a struct-update literal would repeat the unrelated fields at each step"
)]
fn time_cursor_on_the_trigger_marker_reads_zero() {
    fn cursor_scale_at(m: &crate::menu_harness::Menu, s: &Setup, h: i64) -> cursor::Scale<'static> {
        screen::cursor_scale(&m.user, &Setup { h_pos_ps: h, ..*s }, s.tb)
    }
    let m = crate::menu_harness::Menu::default();
    let px = i64::from(cursor::PX_PER_DIV);
    for tb in Tb::ALL {
        let mut s = Setup::default();
        s.tb = tb;
        let tb_ps = screen::cursor_scale(&m.user, &s, s.tb).tb_ps as i64;
        for h in [0, tb_ps / 3, -tb_ps * 2, tb_ps * 5, -tb_ps * 4 - tb_ps / 2, i64::MAX, i64::MIN] {
            s.h_pos_ps = h;
            let sc = screen::cursor_scale(&m.user, &s, s.tb);
            let col = crate::main_screen::trig_time_col(h, sc.tb_ps);
            let on_screen = col > cursor::COL_MIN + 4 && col < cursor::COL_MAX - 4;
            let c = cursor::Cursors { rows: [0, 0], cols: [col, col + 1] };
            let v = c.values(cursor::Kind::Time, &sc).unwrap();
            if on_screen {
                assert_eq!(v, [0, tb_ps / px], "tb {tb:?} h {h}");
            }
            // lines at the screen edges: the time from the trigger also with the trigger off the
            // screen (no clamp), within one column of the exact (c - TRIG_COL) px - h; the distance
            // of the lines does not depend on h
            let c = cursor::Cursors { rows: [0, 0], cols: [cursor::COL_MIN, cursor::COL_MAX] };
            let v = c.values(cursor::Kind::Time, &sc).unwrap();
            let d0 = c.values(cursor::Kind::Time, &cursor_scale_at(&m, &s, 0)).unwrap();
            if h.unsigned_abs() < 1 << 50 {
                for i in 0..2 {
                    let exact = i64::from(c.cols[i] - cursor::TRIG_COL) * tb_ps / px - h;
                    assert!(
                        (v[i] - exact).abs() <= tb_ps / px + 1,
                        "tb {tb:?} h {h} line {i}: {} vs {exact}",
                        v[i]
                    );
                }
                assert!(((v[1] - v[0]) - (d0[1] - d0[0])).abs() <= 1, "tb {tb:?} h {h}");
            }
        }
    }
}

#[test]
fn live_input_marks_run_and_stop_and_takes_the_trigger_mean_of_the_source() {
    let m = crate::menu_harness::Menu::default();
    let s = Setup::default();
    let p = main_screen::PowerInput { battery_bars: None, external: true, low_battery_off: false };
    let run = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [7, 9]);
    assert!(run.running && run.status != main_screen::Status::Stop);
    let stop =
        screen::live_input(&m, &m.user, (&s, 0, s.tb), RunMarks { held: true, ..RUN }, p, [7, 9]);
    assert!(!stop.running && stop.status == main_screen::Status::Stop);
    let none = screen::live_input(
        &m,
        &m.user,
        (&s, 0, s.tb),
        RunMarks { started: false, held: true, ..RUN },
        p,
        [7, 9],
    );
    assert!(!none.running && none.status != main_screen::Status::Stop);
    assert_eq!(run.trig_mean_px, [7, 9][s.trig_source.index()]);
}

/// The record bar of a roll says where its picture is: the newest samples while it runs, moved by
/// the position once it is stopped.
#[test]
fn the_record_bar_of_a_roll_is_its_picture() {
    let m = crate::menu_harness::Menu::default();
    let p = main_screen::PowerInput { battery_bars: None, external: true, low_battery_off: false };
    let tb = scope_core::acq::ROLL_FROM_TB;
    let mut s = Setup { tb, ..Setup::default() };
    let end = |s: &Setup, held| {
        let run = RunMarks { held, ..RUN };
        let bar = screen::live_input(&m, &m.user, (s, 0, tb), run, p, [0; 2]).record;
        i64::from(bar.first) + i64::from(bar.shown)
    };
    let depth = i64::from(s.depth.samples());
    s.h_pos_ps = 100 * s.acq().derive().sample_ps() as i64;
    assert!(s.roll());
    assert_eq!((end(&s, false), end(&s, true)), (depth, depth - 100));
}

/// A position beyond the pan range of a centred record puts the trigger off the middle of the
/// record: the trigger mark of the record bar goes with it.
#[test]
fn the_trigger_mark_of_the_record_bar_is_at_the_trigger_sample() {
    let m = crate::menu_harness::Menu::default();
    let p = main_screen::PowerInput { battery_bars: None, external: true, low_battery_off: false };
    let mut s = Setup { depth: scope_core::acq::Depth::S8K, tb: Tb::Ms1, ..Setup::default() };
    let len = s.depth.samples() as i32;
    let (c0, c1) = crate::main_chrome::MEMORY_LINE;
    let (lo, hi) = scope_core::window::Window::h_range_ps(&s.acq());
    for h_pos_ps in [lo, hi] {
        s.h_pos_ps = h_pos_ps;
        let split = scope_core::window::Window::split_for(&s.acq(), h_pos_ps) as i16;
        let trig = s.record_acq(split).derive().trig_sample;
        assert!((trig - len / 2).abs() > len / 4, "trigger sample {trig} of {len}");
        let inp = screen::live_input(&m, &m.user, (&s, split, s.tb), RUN, p, [0; 2]);
        let mut t = main_screen::LiveText::new();
        let mark = main_screen::live(&inp, &mut t, main_screen::TextBlocks::ALL).trig_col_bar;
        assert_eq!(mark, c0 + ((c1 - c0) * trig + len / 2) / len, "trigger sample {trig}");
    }
}

/// With the Serial trigger the level marker / readout (trig_source, mean) name the engine's lane
/// (I2C: the data lane CH2) although the edge Source item says CH1; the lane swap bit moves it to
/// CH1; Edge keeps the Source item.
#[test]
fn live_input_names_the_serial_engine_lane_for_the_trigger_level() {
    use scope_core::acq::{TrigKind, TrigQual};
    use scope_core::decode::menu::{self as dm, Protocol};
    let m = crate::menu_harness::Menu::default();
    let mut s = Setup::default();
    s.ch[0].pos = 25;
    s.ch[1].pos = 0;
    s.trig_source = ChannelId::Ch1;
    let p = main_screen::PowerInput { battery_bars: None, external: true, low_battery_off: false };
    let i2c = dm::with_protocol(dm::DEFAULT, Protocol::I2c);
    s.trig_qual = TrigQual { kind: TrigKind::Serial, ..TrigQual::EDGE };
    s.trig_decode = dm::PackedOptions::new(i2c);
    let v = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [7, 9]);
    assert_eq!((v.trig_source, v.trig_mean_px, v.ch[1].pos_px), (ChannelId::Ch2, 9, 0));
    s.trig_decode = dm::PackedOptions::new(dm::with_lanes_swapped(i2c, true));
    let v = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [7, 9]);
    assert_eq!((v.trig_source, v.trig_mean_px), (ChannelId::Ch1, 7));
    s.trig_qual.kind = TrigKind::Edge;
    let v = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [7, 9]);
    assert_eq!((v.trig_source, v.trig_mean_px), (ChannelId::Ch1, 7));
    s.trig_source = ChannelId::Ch2;
    let v = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [7, 9]);
    assert_eq!((v.trig_source, v.trig_mean_px), (ChannelId::Ch2, 9));
}

#[test]
fn fft_label_is_none_without_a_config() {
    assert!(LabelInputs::new(&Setup::default(), [Probe::X1; 2], &FftShown::default()).is_none());
}

// ---- ui::screen::dirty, one test per widget band (a change marks its band, nothing else)

fn drawn(v: &Screen<'_>) -> screen::Drawn {
    screen::Drawn::of(v, false)
}

fn rows(r: (i32, i32)) -> BandMask {
    band_mask(r.0, r.1)
}

fn about(on_ms: u64) -> about::About<'static> {
    about::About {
        model: "HDS307S",
        tag: "HDS272SE_1",
        serial: "1",
        firmware: "fw",
        image_id: 0x55,
        v3: None,
        on_ms,
        display: scope_core::display_id::DisplayKind::Type1,
    }
}

/// `Drawn` is a hand mirror of `Screen`, and a `Screen` field left out of `Drawn::of` means stale
/// bands with no compiler error. This exhaustive pattern (no `..`) stops compiling when a field is
/// added to `Screen`; the author then decides here which `Drawn` member mirrors it (or why none
/// does) and extends `screen::dirty`.
#[test]
fn every_screen_field_is_accounted_for_in_drawn() {
    let o = own();
    let v = view(&o, Page::Scope, Overlay::None);
    let Screen {
        page: _,         // Drawn::page
        menu: _,         // Drawn::menu
        user: _,         // Drawn::user (+ fft_items from fft_cfg)
        cursors: _,      // Drawn::cursors
        shown: _,        // Drawn::shown
        split: _,        // Drawn::split
        tb: _,           // Drawn::tb
        running: _,      // Drawn::running, held
        cursor_focus: _, // Drawn::cursor_focus
        gen: _,          // Drawn::gen
        gen_ui: _,       // Drawn::gen_ui
        generator: _,    // set once at boot
        arb_table: _,    // Drawn::arb_count (a load counts at its start and its end)
        gen_preview: _,  // not mirrored: filled from gen before the draw, a change redraws it
        dmm_ui: _,       // Drawn::dmm_ui
        counter_freq: _, // Drawn::counter
        mask: _,         // Drawn::mask
        meas_values: _,  // Drawn::meas
        meas_stats: _,   // Drawn::stamp, trend_labels (the change stamps)
        bode_label: _,   // Drawn::trend_labels
        power: _,        // Drawn::power
        triggered: _,    // Drawn::triggered
        trig_means: _,   // Drawn::trig_mean
        ets: _,          // Drawn::ets
        fft: _,          // Drawn::fft (the label key includes the peak table), fft_items
        refs: _,         // Drawn::refs
        overlay: _,      // Drawn::overlay
        note: _,         // Drawn::note
        decode: _,       // Drawn::decode
    } = v;
}

#[test]
fn dirty_same_values_mark_nothing() {
    let o = own();
    for page in [Page::Scope, Page::Dmm, Page::Gen, Page::Test(0)] {
        assert_eq!(
            screen::dirty(
                &drawn(&view(&o, page, Overlay::None)),
                &drawn(&view(&o, page, Overlay::None))
            ),
            0
        );
    }
}

#[test]
fn dirty_note_marks_the_note_band_on_every_page() {
    let mut o = own();
    for page in [Page::Scope, Page::Dmm, Page::Gen, Page::Test(0)] {
        o.note = note::Note::default();
        let a = drawn(&view(&o, page, Overlay::None));
        o.note.show(0, crate::note::Message::NoSignal);
        assert_eq!(
            screen::dirty(&a, &drawn(&view(&o, page, Overlay::None))),
            band_mask(note::BAND.y0, note::BAND.y1),
            "{page:?}"
        );
    }
}

#[test]
fn dirty_counter_marks_its_line() {
    let mut o = own();
    o.menu.set(menu::Setting::Counter, 1);
    let v = view(&o, Page::Scope, Overlay::None);
    let w = Screen { counter_freq: Some(2_000_000), ..v.clone() };
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&w)), rows(readouts::COUNTER_ROWS));
    // Counter off: the line is not drawn, its value is no change
    o.menu.set(menu::Setting::Counter, 0);
    let v = view(&o, Page::Scope, Overlay::None);
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&Screen { counter_freq: Some(2_000_000), ..v.clone() })),
        0
    );
    // the Mask counts stand on the same line
    let counts = |tested| Some(scope_core::hold::MaskCounts { tested, failed: 0 });
    let (a, b) = (Screen { mask: counts(1), ..v.clone() }, Screen { mask: counts(2), ..v.clone() });
    assert_eq!(screen::dirty(&drawn(&a), &drawn(&b)), rows(readouts::COUNTER_ROWS));
}

/// A finished segment, the end of the record and another shown segment mark the readout row, and
/// the menu bar while its Segment item shows them.
#[test]
fn dirty_segment_readout_marks_its_line_and_the_segment_item() {
    use crate::menu::Key;
    let mut page3 = own();
    for key in [Key::Hor, Key::F4, Key::F4] {
        page3.menu.key(key, 0);
    }
    let seg = |held, finished, k| menu::SegShown {
        count: 8,
        max: 16,
        held,
        finished,
        k,
        ts_clocks: u64::from(k) * 1000,
    };
    let steps = [seg(false, 2, 0), seg(false, 3, 0), seg(true, 8, 0), seg(true, 8, 1)];
    for (o, want) in [
        (own(), rows(readouts::SEG_ROWS)),
        (page3, rows(readouts::SEG_ROWS) | rows(screen::MENU_ROWS)),
    ] {
        for pair in steps.windows(2) {
            let mut old = o.menu.menu.clone();
            old.set_inputs(old.inputs().with_segments(pair[0]));
            let mut new = o.menu.menu.clone();
            new.set_inputs(new.inputs().with_segments(pair[1]));
            let v = view(&o, Page::Scope, Overlay::None);
            let (a, b) = (Screen { menu: &old, ..v.clone() }, Screen { menu: &new, ..v.clone() });
            let (dirty, differ) =
                assert_dirty_covers(&std::format!("{pair:?}"), &a, pair[0].held, &b, pair[1].held);
            assert_ne!(differ & rows(readouts::SEG_ROWS), 0, "{pair:?}: the readout changes");
            let top = if pair[0].held == pair[1].held { 0 } else { rows(screen::TOP_BAR_ROWS) };
            assert_eq!(dirty, want | top, "{pair:?}");
        }
    }
}

#[test]
fn dirty_measure_values_mark_the_readout_rows() {
    let mut o = own();
    o.menu.user.set_show(1); // the rows of the lines shown (two types = two lines)
    o.menu.user.set_measures(0b11);
    let a = drawn(&view(&o, Page::Scope, Overlay::None));
    o.meas.source = Source::CH2; // the other channel's values = '-'
    let want = rows(measure_view::rows_lines(screen::meas_bottom(&o.menu.menu), 2));
    assert_eq!(screen::dirty(&a, &drawn(&view(&o, Page::Scope, Overlay::None))), want);
}

#[test]
fn dirty_power_symbol_marks_the_top_bar_only_on_a_shown_change() {
    let o = own();
    let v = view(&o, Page::Scope, Overlay::None);
    let bars = |b: u8| Screen {
        power: main_screen::PowerInput { battery_bars: Some(b), ..v.power },
        ..v.clone()
    };
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&bars(0))), rows(screen::TOP_BAR_ROWS));
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&bars(3))), 0);
    let ext = Screen { power: main_screen::PowerInput { external: true, ..v.power }, ..v.clone() };
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&ext)), rows(screen::TOP_BAR_ROWS));
    // The low-battery warning is part of the shown state (the '!' is shown with 0 bars on the
    // battery)
    assert_ne!(
        main_screen::PowerShown::of(bars(1).power),
        main_screen::PowerShown::of(bars(0).power)
    );
    assert_eq!(screen::dirty(&drawn(&bars(1)), &drawn(&bars(0))), rows(screen::TOP_BAR_ROWS));
}

#[test]
fn dirty_about_panel_marks_the_panel_per_minute() {
    let o = own();
    let a = drawn(&view(&o, Page::Scope, Overlay::About(about(0))));
    assert_eq!(screen::dirty(&a, &drawn(&view(&o, Page::Scope, Overlay::About(about(59_999))))), 0);
    let panel = band_mask(about::PANEL.y0, about::PANEL.y1);
    assert_eq!(
        screen::dirty(&a, &drawn(&view(&o, Page::Scope, Overlay::About(about(60_000))))),
        panel
    );
    // opening / closing a panel: everything under it
    assert_eq!(screen::dirty(&drawn(&view(&o, Page::Scope, Overlay::None)), &a), ALL_BANDS);
}

/// About and the image-mismatch panel show on the DMM and GEN screens too (their next key only
/// closes the panel): the pixels change, and opening, the minute step and closing are marked for
/// the sweep.
#[test]
fn overlay_panels_show_on_the_dmm_and_gen_pages() {
    let o = own();
    let panel = band_mask(about::PANEL.y0, about::PANEL.y1);
    for page in [Page::Dmm, Page::Gen] {
        let none = view(&o, page, Overlay::None);
        let open = view(&o, page, Overlay::About(about(0)));
        let px = |v: &Screen<'_>| render(|f| screen::draw(f, v, false));
        assert!(px(&none).as_bytes() != px(&open).as_bytes(), "{page:?}: About is drawn");
        assert_eq!(screen::dirty(&drawn(&none), &drawn(&open)), ALL_BANDS, "{page:?}: open");
        assert_eq!(screen::dirty(&drawn(&open), &drawn(&none)), ALL_BANDS, "{page:?}: close");
        assert_eq!(
            screen::dirty(&drawn(&open), &drawn(&view(&o, page, Overlay::About(about(60_000))))),
            panel,
            "{page:?}: minute"
        );
    }
}

/// System > Display, the page with the Turned-on item.
fn open_turned_on_page(o: &mut Own) {
    for key in [menu::Key::System, menu::Key::F1, menu::Key::F4] {
        o.menu.key(key, 0);
    }
    assert!(o.menu.is_open());
}

#[test]
fn dirty_menu_bar_items_mark_the_bar() {
    let mut o = own();
    open_turned_on_page(&mut o);
    let a = drawn(&view(&o, Page::Scope, Overlay::None));
    o.menu.menu.set_inputs(o.menu.menu.inputs().with_on_ms(120_000));
    assert_eq!(
        screen::dirty(&a, &drawn(&view(&o, Page::Scope, Overlay::None))),
        rows(screen::MENU_ROWS)
    );
    // a closed menu: a new uptime minute is not drawn (no Turned-on item shown)
    let mut c = own();
    let a = drawn(&view(&c, Page::Scope, Overlay::None));
    c.menu.menu.set_inputs(c.menu.menu.inputs().with_on_ms(120_000));
    assert_eq!(screen::dirty(&a, &drawn(&view(&c, Page::Scope, Overlay::None))), 0);
    // a menu value: the chrome / readouts read it anywhere
    c.menu.set(menu::Setting::MeasureSource, 1);
    assert_eq!(screen::dirty(&a, &drawn(&view(&c, Page::Scope, Overlay::None))), ALL_BANDS);
}

#[test]
fn dirty_dmm_page_marks_only_the_menu_bar_and_the_power_symbol() {
    let mut o = own();
    open_turned_on_page(&mut o);
    let a = drawn(&view(&o, Page::Dmm, Overlay::None));
    // a menu-Bar-only change (the Turned-on minute): the bar rows
    o.menu.menu.set_inputs(o.menu.menu.inputs().with_on_ms(120_000));
    let v = view(&o, Page::Dmm, Overlay::None);
    assert_eq!(screen::dirty(&a, &drawn(&v)), rows(screen::MENU_ROWS));
    // a shown power change (3 bars -> 0 bars): the top bar rows alone
    let bars = |b: u8| Screen {
        power: main_screen::PowerInput { battery_bars: Some(b), ..v.power },
        ..v.clone()
    };
    assert_eq!(screen::dirty(&drawn(&bars(3)), &drawn(&bars(0))), rows(screen::TOP_BAR_ROWS));
    // both at once: the union
    assert_eq!(
        screen::dirty(&a, &drawn(&bars(0))),
        rows(screen::MENU_ROWS) | rows(screen::TOP_BAR_ROWS)
    );
}

/// The running Self-cal's panel ("any key cancels", menu.rs `selfcal_panel`) stands on every live
/// page (a run started on the DMM or GEN page goes on: loophold.rs), is drawn over the menu, not on
/// a `SCREEN n` test screen, and its start and its end mark every band.
#[test]
fn selfcal_run_panel_stands_on_every_live_page() {
    let (x0, x1, y0, y1) = (40, 279, 80, 140); // menu.rs selfcal_panel's rectangle
    let panel_up = |v: &Screen<'_>| {
        let f = render(|f| screen::draw(f, v, false));
        let at = |x: i32, y: i32| f.get(x as usize, y as usize);
        at(x0, 100) == Code::WHITE
            && at(x1, 100) == Code::WHITE
            && at(100, y0) == Code::WHITE
            && at(100, y1) == Code::WHITE
            && at(x0 + 3, y0 + 3) == carbon::SURFACE
    };
    let mut o = own();
    o.menu.key(menu::Key::Ch1, 0);
    let before: [bool; 3] =
        [Page::Scope, Page::Dmm, Page::Gen].map(|p| panel_up(&view(&o, p, Overlay::None)));
    assert_eq!(before, [false; 3], "no run: no panel");
    let idle = [Page::Scope, Page::Dmm, Page::Gen, Page::Test(0)]
        .map(|p| drawn(&view(&o, p, Overlay::None)));
    o.menu.menu.set_selfcal_running();
    for (page, was) in [Page::Scope, Page::Dmm, Page::Gen, Page::Test(0)].into_iter().zip(&idle) {
        let v = view(&o, page, Overlay::None);
        assert_eq!(panel_up(&v), page != Page::Test(0), "{page:?}: the run's panel");
        if page != Page::Test(0) {
            assert_eq!(screen::dirty(was, &drawn(&v)), ALL_BANDS, "{page:?}: start");
            assert_eq!(screen::dirty(&drawn(&v), was), ALL_BANDS, "{page:?}: end");
        }
    }
}

#[test]
fn dirty_gen_page_marks_only_the_menu_bar_and_the_power_symbol() {
    let mut o = own();
    open_turned_on_page(&mut o);
    let a = drawn(&view(&o, Page::Gen, Overlay::None));
    // a menu-Bar-only change (the Turned-on minute): the bar rows
    o.menu.menu.set_inputs(o.menu.menu.inputs().with_on_ms(120_000));
    let v = view(&o, Page::Gen, Overlay::None);
    assert_eq!(screen::dirty(&a, &drawn(&v)), rows(screen::MENU_ROWS));
    // a shown power change (3 bars -> 0 bars): the top bar rows alone
    let bars = |b: u8| Screen {
        power: main_screen::PowerInput { battery_bars: Some(b), ..v.power },
        ..v.clone()
    };
    assert_eq!(screen::dirty(&drawn(&bars(3)), &drawn(&bars(0))), rows(screen::TOP_BAR_ROWS));
    // both at once: the union
    assert_eq!(
        screen::dirty(&a, &drawn(&bars(0))),
        rows(screen::MENU_ROWS) | rows(screen::TOP_BAR_ROWS)
    );
}

#[test]
fn dirty_chrome_inputs_mark_every_band() {
    let mut o = own();
    let a = drawn(&view(&o, Page::Scope, Overlay::None));
    let v = view(&o, Page::Scope, Overlay::None);
    for w in [Screen { cursor_focus: true, ..v.clone() }, Screen { page: Page::Dmm, ..v.clone() }] {
        assert_eq!(screen::dirty(&a, &drawn(&w)), ALL_BANDS);
    }
    // The Run / Stop / Trig'd marks are the top bar's alone
    for w in [Screen { running: false, ..v.clone() }, Screen { triggered: false, ..v.clone() }] {
        assert_eq!(screen::dirty(&a, &drawn(&w)), rows(screen::TOP_BAR_ROWS));
    }
    assert_eq!(screen::dirty(&a, &drawn(&v)), 0);
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&v)), 0);
    o.shown.trig_level_px += 1;
    assert_eq!(screen::dirty(&a, &drawn(&view(&o, Page::Scope, Overlay::None))), ALL_BANDS);
}

// ---- running / held / triggered mark the top bar rows, proven against the rendered bands

/// Assert every band whose image differs between the two passes is set in `screen::dirty` of their
/// `Drawn`s (a band draw is pure: Frame::begin clears); returns (dirty mask, mask of the bands
/// whose image differs).
fn assert_dirty_covers(
    what: &str,
    old: &Screen<'_>,
    old_held: bool,
    new: &Screen<'_>,
    new_held: bool,
) -> (BandMask, BandMask) {
    let (ha, hb) = (band_hashes(old, old_held), band_hashes(new, new_held));
    // the change counts of two texts do not compare: the new ones follow the old
    let fft = old.fft.then(new.fft);
    let new = Screen { fft: &fft, ..new.clone() };
    let dirty =
        screen::dirty(&screen::Drawn::of(old, old_held), &screen::Drawn::of(&new, new_held));
    let mut differ: BandMask = 0;
    for b in 0..BANDS {
        if ha[b] != hb[b] {
            differ |= 1 << b;
        }
    }
    assert_eq!(
        differ & !dirty,
        0,
        "{what}: bands drawn differently but not marked: differ {differ:#x} dirty {dirty:#x}"
    );
    (dirty, differ)
}

/// The scope-page contexts of the proof: each name -> its setup (`Own`), `ctx_view` adds the
/// view-only parts (FFT / REF / About overlay).
fn status_contexts() -> std::vec::Vec<(&'static str, Own)> {
    use crate::menu::Key;
    let mut out = std::vec::Vec::new();
    out.push(("plain", own()));
    let mut menu_open = own();
    menu_open.menu.key(Key::System, 0);
    menu_open.menu.key(Key::F1, 10);
    assert!(menu_open.menu.is_open());
    out.push(("menu open", menu_open));
    let mut noted = own();
    noted.note.show(0, crate::note::Message::NoSignal);
    out.push(("note shown", noted));
    let mut all = own();
    all.menu.user.set_show(3); // measure All
    all.menu.set(menu::Setting::Counter, 1);
    out.push(("measure All + counter", all));
    let mut stats = own();
    stats.menu.user.set_show(2);
    stats.menu.user.set_measures(0b11_1111);
    out.push(("measure Stats", stats));
    let mut time = own();
    time.menu.set(menu::Setting::CursorType, 3);
    out.push(("cursors + FFT + REF", time));
    let mut ac = own();
    ac.menu.set(menu::Setting::TriggerCoupling, 1);
    out.push(("AC trigger", ac));
    let mut dec = own();
    decode_on(&mut dec);
    out.push(("decode on", dec));
    out.push(("About overlay", own()));
    out
}

fn ctx_view<'a>(name: &str, o: &'a Own) -> Screen<'a> {
    use scope_core::fft::Fft;
    use scope_core::refwave::Info;
    match name {
        "cursors + FFT + REF" => {
            let mut refs = refs::RefShown::new();
            refs.set_shown(0, Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 });
            Screen {
                fft: fft_texts(
                    &o.shown,
                    &FftShown {
                        cfg: Some(Fft { on: true, ..Fft::default() }),
                        peak: run_peak(1000, 100),
                        ..FftShown::default()
                    },
                ),
                refs,
                ..view(o, Page::Scope, Overlay::None)
            }
        }
        "About overlay" => view(o, Page::Scope, Overlay::About(about(0))),
        _ => view(o, Page::Scope, Overlay::None),
    }
}

#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn dirty_covers_every_changed_band_on_status_flips() {
    for (name, o) in status_contexts() {
        let base = Screen { running: true, triggered: true, ..ctx_view(name, &o) };
        // (what, old (view, held), new (view, held)): each single flag both ways, then triggered +
        // held together
        let flips: [(&str, (Screen<'_>, bool), (Screen<'_>, bool)); 10] = [
            (
                "triggered off",
                (base.clone(), false),
                (Screen { triggered: false, ..base.clone() }, false),
            ),
            (
                "triggered on",
                (Screen { triggered: false, ..base.clone() }, false),
                (base.clone(), false),
            ),
            ("held on", (base.clone(), false), (base.clone(), true)),
            ("held off", (base.clone(), true), (base.clone(), false)),
            (
                "running off",
                (base.clone(), false),
                (Screen { running: false, ..base.clone() }, false),
            ),
            (
                "running on",
                (Screen { running: false, ..base.clone() }, false),
                (base.clone(), false),
            ),
            (
                "running off while held",
                (base.clone(), true),
                (Screen { running: false, ..base.clone() }, true),
            ),
            (
                "running on while held",
                (Screen { running: false, ..base.clone() }, true),
                (base.clone(), true),
            ),
            (
                "triggered off + held on",
                (base.clone(), false),
                (Screen { triggered: false, ..base.clone() }, true),
            ),
            (
                "triggered on + held off",
                (Screen { triggered: false, ..base.clone() }, true),
                (base.clone(), false),
            ),
        ];
        for (what, (a, ah), (b, bh)) in flips {
            let (dirty, differ) =
                assert_dirty_covers(&std::format!("{name}: {what}"), &a, ah, &b, bh);
            if name == "plain" {
                // the plain screen: exactly the top bar rows, and the flips are visible there (not
                // a vacuous pass)
                assert_eq!(dirty, rows(screen::TOP_BAR_ROWS), "{what}");
                // fresh look: Run vs Stop-less Running (held off) draws the same top strip; the
                // held flips show it
                let invisible_in_fresh = what.starts_with("running") && !what.contains("held");
                assert!(
                    invisible_in_fresh || differ != 0,
                    "{what}: the flip must change some band"
                );
                assert_eq!(differ & !dirty, 0, "{what}");
            }
        }
    }
}

#[test]
fn dirty_trigger_mean_counts_only_with_ac_trigger() {
    let mut o = own();
    let v = view(&o, Page::Scope, Overlay::None);
    // DC: not drawn
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&Screen { trig_means: [9, 9], ..v.clone() })), 0);
    o.menu.set(menu::Setting::TriggerCoupling, 1);
    let v = view(&o, Page::Scope, Overlay::None);
    // AC: only the bands of the old and the new marker row (mean 3 -> 9 on the trigger source)
    let moved = Screen { trig_means: [9, 9], ..v.clone() };
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&moved)),
        main_screen::level_marker_bands(3 + v.shown.trig_level_px)
            | main_screen::level_marker_bands(9 + v.shown.trig_level_px)
    );
}

/// The AC mean moves the level marker only (the one reader of `trig_mean_px`); every band that
/// renders differently is marked, so the incremental frame equals a full redraw.
#[test]
fn dirty_trigger_mean_marks_the_marker_bands_and_covers_every_changed_band() {
    let mut o = own();
    o.menu.set(menu::Setting::TriggerCoupling, 1);
    let v = view(&o, Page::Scope, Overlay::None);
    let level = v.shown.trig_level_px;
    let mut seen = 0;
    for (from, to) in [(3, 9), (9, 3), (-200, 200), (200, 250), (0, 1), (3, 3), (-4, -60)] {
        let (a, b) = (
            Screen { trig_means: [from; 2], ..v.clone() },
            Screen { trig_means: [to; 2], ..v.clone() },
        );
        let (dirty, differ) =
            assert_dirty_covers(&std::format!("mean {from} -> {to}"), &a, false, &b, false);
        let want = main_screen::level_marker_bands(from + level)
            | main_screen::level_marker_bands(to + level);
        assert_eq!(dirty, if from == to { 0 } else { want }, "mean {from} -> {to}");
        assert_ne!(dirty, ALL_BANDS, "mean {from} -> {to}");
        seen |= differ;
    }
    assert_ne!(seen, 0, "the marker move must change some band (not a vacuous pass)");
}

#[test]
fn dirty_other_pages_ignore_scope_values() {
    let mut o = own();
    for page in [Page::Dmm, Page::Gen, Page::Test(0)] {
        let a = drawn(&view(&o, page, Overlay::None));
        o.shown.trig_level_px += 1;
        o.meas.source = if o.meas.source == Source::CH1 { Source::CH2 } else { Source::CH1 };
        assert_eq!(screen::dirty(&a, &drawn(&view(&o, page, Overlay::None))), 0, "{page:?}");
    }
}

// ---- The held record's decode list on the bus row

/// Measure > Decode > UART, menu closed: the bus row is drawn.
fn decode_on(o: &mut Own) {
    use crate::menu::Key;
    for (i, k) in
        [Key::Measure, Key::F4, Key::F1, Key::F1, Key::Return, Key::Return].into_iter().enumerate()
    {
        o.menu.key(k, 1000 * (i as u32 + 1));
    }
    assert!(o.menu.decode().on && !o.menu.is_open());
}

#[test]
fn held_decode_entries_draw_boxes_at_their_span_columns() {
    use scope_core::decode::uart::{Entry, Fault};
    let mut o = own();
    decode_on(&mut o);
    // both right of the label panel ("UART 9600 8N1" to COL_MIN + 79, drawn over any box under it)
    let es =
        [Entry::uart(400, 800, 0x41, Fault::None), Entry::uart(900, 1100, 0x42, Fault::Parity)];
    // 4 window samples per plot column: entry columns COL_MIN + start / 4 ..= COL_MIN + end / 4
    let dec =
        screen::Decoded { entries: &es, per_px_q8: 4 * 256, stamp: 1, ..screen::Decoded::NONE };
    let with = render(|f| {
        screen::draw(f, &Screen { decode: dec, ..view(&o, Page::Scope, Overlay::None) }, true);
    });
    let without = render(|f| screen::draw(f, &view(&o, Page::Scope, Overlay::None), true));
    let px = |img: &Image, x: i32, y: i32| img.get(x as usize, y as usize);
    let (top, mid) = (decode_view::ROW_TOP, decode_view::ROW_TOP + 6);
    for (e, c) in es.iter().zip([carbon::MAGENTA, carbon::RED]) {
        let (x0, x1) = (cursor::COL_MIN + e.start as i32 / 4, cursor::COL_MIN + e.end() as i32 / 4);
        // the outline: top row from the chamfer in, the side lines at the span's end columns
        for (x, y) in [(x0 + 2, top), (x1 - 2, top), (x0, mid), (x1, mid)] {
            assert_eq!(px(&with, x, y), c, "{e:?} at ({x}, {y})");
            assert_ne!(px(&without, x, y), c, "no list: ({x}, {y}) not drawn");
        }
        // nothing of the box one column outside its span
        assert_ne!(px(&with, x0 - 1, mid), c, "{e:?}");
        assert_ne!(px(&with, x1 + 1, mid), c, "{e:?}");
    }
    // the screen draw equals the legacy composition with a list too
    same_as_legacy(&Screen { decode: dec, ..view(&o, Page::Scope, Overlay::None) }, true);
}

#[test]
fn dirty_decode_list_marks_the_bus_row() {
    let mut o = own();
    decode_on(&mut o);
    let v = view(&o, Page::Scope, Overlay::None);
    let es =
        [scope_core::decode::uart::Entry::uart(0, 40, 1, scope_core::decode::uart::Fault::None)];
    let w = Screen {
        decode: screen::Decoded { entries: &es, per_px_q8: 256, stamp: 3, ..screen::Decoded::NONE },
        ..v.clone()
    };
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&w)),
        band_mask(decode_view::ROW_TOP, decode_view::ROW_BOTTOM)
    );
}

#[test]
fn dirty_decode_idle_reason_marks_the_bus_row() {
    use scope_core::decode::job::Idle;
    let mut o = own();
    decode_on(&mut o);
    // RUN has a key (no idle reason)
    let v = Screen {
        decode: screen::Decoded { idle: None, ..screen::Decoded::NONE },
        ..view(&o, Page::Scope, Overlay::None)
    };
    let peak =
        Screen { decode: screen::Decoded { idle: Some(Idle::Peak), ..v.decode }, ..v.clone() };
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&peak)),
        band_mask(decode_view::ROW_TOP, decode_view::ROW_BOTTOM)
    );
    // RUN -> hold: no visible change, no redraw
    let hold =
        Screen { decode: screen::Decoded { idle: Some(Idle::LoopHold), ..v.decode }, ..v.clone() };
    assert_eq!(screen::dirty(&drawn(&v), &drawn(&hold)), 0);
}

/// Measure Source Math: the readout source index, probe and unit; the Math item Off measures
/// nothing (no unit, `measure_math` false) while the Source stays Math (the readout then shows '-',
/// measure::source_value).
#[test]
fn math_measure_source_follows_the_math_item() {
    let mut m = crate::menu_harness::Menu::default();
    let s = Setup::default();
    // 10X on CH1: the Math unit carries it, the readout applies none
    m.user.set(menu::Setting::Ch1Probe, 1);
    m.user.set(menu::Setting::MeasureSource, 2);
    assert_eq!(m.user.measure_source(), scope_core::measure::Source::Math);
    assert!(
        !m.user.measure_math() && m.user.math_unit(&s).is_none(),
        "Math item Off: nothing measured"
    );
    assert_eq!(m.user.level_unit(), LevelUnit::Probe(Probe::X1));
    m.user.set_math(1); // A+B
    assert!(m.user.measure_math());
    let tip = |c| screen::tip_vdiv_uv(&m.user, &s, c);
    assert_eq!(
        m.user.math_unit(&s),
        Some(scope_core::chan_math::Unit::Uv(tip(ChannelId::Ch1).max(tip(ChannelId::Ch2)))),
        "coarser tip V/div"
    );
    m.user.set(menu::Setting::MeasureSource, 0);
    assert_eq!(
        (m.user.measure_source(), m.user.level_unit()),
        (scope_core::measure::Source::CH1, LevelUnit::Probe(Probe::X10)),
        "CH1 keeps its own probe factor"
    );
    // the readout of the Math source does not show the values stored for CH1 (source index 0)
    let mut o = own();
    o.menu.user.set(menu::Setting::MeasureSource, 2);
    o.menu.user.set_show(1); // a type is shown (nothing shown = nothing marked)
    o.menu.user.set_measures(0b1);
    o.meas = meas_all(Source::CH1, 1_000_000);
    let v = view(&o, Page::Scope, Overlay::None);
    let other = meas_all(Source::CH1, 2_000_000);
    let w = Screen { meas_values: &other, ..v.clone() };
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&w)),
        0,
        "values of another source are not drawn: '-' either way"
    );
    let math = meas_all(Source::Math, 2_000_000);
    let x = Screen { meas_values: &math, ..v.clone() };
    assert_ne!(screen::dirty(&drawn(&v), &drawn(&x)), 0, "values of the Math source are drawn");
}

/// Five statistics pushes inside one 500 ms readout tick (the fw pushes every fresh 100 ms tick)
/// mark the Stats rows dirty once, at the latch; Trend labels follow the same stamp.
#[test]
fn dirty_stats_rows_follow_the_latched_stamp_not_each_push() {
    let mut o = own();
    o.menu.user.set_show(2);
    o.menu.user.set_measures(0b1_0101); // three types = four Stats lines shown
    let rows_of =
        |o: &Own| rows(measure_view::rows_lines(screen::meas_bottom(&o.menu.menu), 1 + 3));
    let before = drawn(&view(&o, Page::Scope, Overlay::None));
    let vals =
        [Some(scope_core::measure::Value::MilliHz(1_000_000)); scope_core::measure::Kind::COUNT];
    for _ in 0..5 {
        o.stats.push(&vals, None);
        assert_eq!(
            screen::dirty(&before, &drawn(&view(&o, Page::Scope, Overlay::None))),
            0,
            "a push alone marks nothing"
        );
    }
    o.stats.latch_shown();
    let after = drawn(&view(&o, Page::Scope, Overlay::None));
    assert_eq!(
        screen::dirty(&before, &after),
        rows_of(&o),
        "the 500 ms latch marks the Stats rows once"
    );
    o.stats.latch_shown();
    assert_eq!(
        screen::dirty(&after, &drawn(&view(&o, Page::Scope, Overlay::None))),
        0,
        "no push since: nothing"
    );
    o.menu.user.set_trend(true);
    let t0 = drawn(&view(&o, Page::Scope, Overlay::None));
    o.stats.push(&vals, None);
    assert_eq!(
        screen::dirty(&t0, &drawn(&view(&o, Page::Scope, Overlay::None))),
        0,
        "Trend labels wait for the latch too"
    );
    o.stats.latch_shown();
    assert_eq!(
        screen::dirty(&t0, &drawn(&view(&o, Page::Scope, Overlay::None))),
        rows_of(&o) | rows(measure_view::TREND_ROWS)
    );
}

/// While the Bode plot owns the Trend lane its own label stands in the place of "Mx:" / "Mn:", in
/// the plot's colour and only in their rows; each point and the end redraw these rows (a label that
/// is not redrawn shows an old count), a statistics change does not; the measure Trend's labels
/// come back with its lane.
#[test]
fn the_bode_label_stands_in_the_rows_of_the_trend_labels_and_follows_each_point() {
    use scope_core::bode::Label;
    let mut o = own();
    o.menu.user.set_measures(0b1);
    let vals =
        [Some(scope_core::measure::Value::MilliHz(1_000_000)); scope_core::measure::Kind::COUNT];
    o.stats.push(&vals, None);
    o.stats.latch_shown();
    let at = |done| Some(Label::Running { done, points: 0 });
    let end = Some(Label::Range { start: 1, stop: 2 });
    let frame = |o: &Own, bode_label| {
        let v = Screen { bode_label, ..view(o, Page::Scope, Overlay::None) };
        render(|f| screen::draw(f, &v, false))
    };
    let trend_off = frame(&o, None);
    assert!(frame(&o, end).as_bytes() == trend_off.as_bytes(), "Trend off: no label");
    o.menu.user.set_trend(true);
    let (first, last) = measure_view::TREND_ROWS;
    let differ = |a: &crate::Image, b: &crate::Image| -> std::vec::Vec<i32> {
        (0..240usize)
            .filter(|&y| (0..320usize).any(|x| a.get(x, y) != b.get(x, y)))
            .map(|y| y as i32)
            .collect()
    };
    let frames = [frame(&o, None), frame(&o, at(9)), frame(&o, at(10)), frame(&o, end)];
    let empty = [scope_core::spans::EMPTY; scope_core::spans::SPAN_COLS];
    let lane = [scope_core::spans::Span { top: 90, bottom: -90 }; scope_core::spans::SPAN_COLS];
    let refs = fpgamap::glass::compose::NO_REFS;
    let plot = fpgamap::glass::compose::Layers { spans: &[empty; 2], refs, lane2: Some(&lane) }
        .under(160, 120);
    for (i, a) in frames.iter().enumerate() {
        for b in frames[..i].iter().chain([&trend_off]) {
            let rows = differ(a, b);
            assert!(!rows.is_empty(), "label {i} is its own picture");
            assert!(rows.iter().all(|y| (first..=last).contains(y)), "label {i}: {rows:?}");
        }
        let in_plot_colour = (first as usize..=last as usize)
            .any(|y| (200..320).any(|x| crate::code_rgb565(a.get(x, y)) == Some(plot)));
        assert_eq!(in_plot_colour, i > 0, "label {i}: the plot's colour");
    }
    let drawn_of =
        |o: &Own, bode_label| drawn(&Screen { bode_label, ..view(o, Page::Scope, Overlay::None) });
    let trend_rows = rows(measure_view::TREND_ROWS);
    for (old, new) in [(None, at(0)), (at(0), at(1)), (at(49), end), (end, None)] {
        let marked = screen::dirty(&drawn_of(&o, old), &drawn_of(&o, new));
        assert_eq!(marked, trend_rows, "{old:?} -> {new:?}");
    }
    let before = drawn_of(&o, end);
    o.stats.push(&vals, None);
    o.stats.latch_shown();
    assert_eq!(screen::dirty(&before, &drawn_of(&o, end)), 0, "statistics under the Bode plot");
}

/// A Stats stamp change marks the rows of the lines shown, not the six-type panel; a change of the
/// type count (the user settings differ) repaints at least the rows of the larger panel.
#[test]
fn dirty_stats_marks_only_the_shown_lines() {
    let mut o = own();
    o.menu.user.set_show(2);
    o.menu.user.set_measures(0b1); // one type
    let bottom = screen::meas_bottom(&o.menu.menu);
    assert_eq!(bottom, 218, "menu closed: the panel ends above the trace area bottom");
    let vals =
        [Some(scope_core::measure::Value::MilliHz(1_000_000)); scope_core::measure::Kind::COUNT];
    let before = drawn(&view(&o, Page::Scope, Overlay::None));
    o.stats.push(&vals, None);
    o.stats.latch_shown();
    let after = drawn(&view(&o, Page::Scope, Overlay::None));
    let bands_24_27: BandMask = 0b1111 << 24;
    assert_eq!(
        rows(measure_view::rows_lines(bottom, 2)),
        bands_24_27,
        "rows 195-218 = bands 24-27"
    );
    assert_eq!(screen::dirty(&before, &after), bands_24_27, "one type: bands 24-27 only");
    // a value change of the On readout (Show = On) marks one line per type
    o.menu.user.set_show(1);
    let on0 = drawn(&view(&o, Page::Scope, Overlay::None));
    let other = meas_all(Source::CH1, 2_000_000);
    let w = Screen { meas_values: &other, ..view(&o, Page::Scope, Overlay::None) };
    assert_eq!(
        screen::dirty(&on0, &drawn(&w)),
        rows(measure_view::rows_lines(bottom, 1)),
        "On readout, one type: one line"
    );
    // six types -> one type: the user settings differ, every row of the 6-type panel is marked
    let mut six = own();
    six.menu.user.set_show(2);
    six.menu.user.set_measures(0b11_1111);
    let mut one = own();
    one.menu.user.set_show(2);
    one.menu.user.set_measures(0b1);
    let panel6 = rows(measure_view::rows_lines(bottom, measure_view::STATS_LINES));
    let m = screen::dirty(
        &drawn(&view(&six, Page::Scope, Overlay::None)),
        &drawn(&view(&one, Page::Scope, Overlay::None)),
    );
    assert_eq!(m & panel6, panel6, "6 -> 1 types: every row of the 6-type panel is marked");
}

// ---- the row guards of the Stats panel change no band image ----

/// FNV1a of each of the 30 band images of `v`.
fn band_hashes(v: &Screen<'_>, held: bool) -> [u64; BANDS] {
    let img = render(|f| screen::draw(f, v, held));
    let mut out = [0u64; BANDS];
    for (b, h) in out.iter_mut().enumerate() {
        *h = img.as_bytes()[b * BAND_BYTES..(b + 1) * BAND_BYTES]
            .iter()
            .fold(0xcbf2_9ce4_8422_2325u64, |a, &x| {
                (a ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3)
            });
    }
    out
}

/// Screen rows (inclusive) that can hold a formatted text of `v`: the top and bottom bar texts, the
/// label block (FFT or Math label, top right), the cursor readout box, the REF info lines.
fn text_rows(v: &Screen<'_>) -> std::vec::Vec<(i32, i32)> {
    let mut rows = std::vec![main_screen::TOP_BAR_TEXT_ROWS, main_screen::BOTTOM_BAR_TEXT_ROWS];
    // One block (single spectrum, both spectra, Math label) for the label and the boxes beside it
    let math_label = screen::math_label(v.user, v.shown, v.fft.is_on());
    let block = fft_label::Block::shown(v.fft.label().block(), math_label.is_some());
    let bottom = screen::meas_bottom(v.menu);
    let places = main_screen::left_texts((v.user, v.shown), v.cursors, block, &v.refs, bottom);
    if let Some(block) = block {
        rows.push((block.first_row(), block.last_row()));
    }
    rows.extend(places.readout.map(|place| place.rows));
    // The one-line readouts at the right: counter / mask on one row, segments below, Trend labels
    if screen::counter_on(v.user) || v.mask.is_some() {
        rows.push(readouts::COUNTER_ROWS);
    }
    if readouts::seg_line(v.menu.segments()).is_some() {
        rows.push(readouts::SEG_ROWS);
    }
    if v.user.trend() && v.user.measures() != 0 {
        rows.push(measure_view::TREND_ROWS);
    }
    let lines = main_screen::ref_info_lines(&v.refs);
    for i in 0..lines {
        let y = places.ref_top + main_screen::REF_INFO_PITCH * i as i32;
        rows.push((y, y + main_screen::REF_INFO_PITCH - 1));
    }
    rows
}

/// Counts the texts a draw formats.
#[derive(Clone, Copy)]
struct CountFormats<'a>(&'a Cell<usize>);

impl BandWork for CountFormats<'_> {
    fn format<T>(self, make: impl FnOnce() -> T) -> T {
        self.0.set(self.0.get() + 1);
        make()
    }
}

/// A band that hits no text row of `v` formats nothing (0 `BandWork::format` calls: chrome, cursor,
/// FFT and REF texts); a band with the top or bottom bar texts formats some.
fn check_formats_only_text_bands(name: &str, v: &Screen<'_>) {
    let rows = text_rows(v);
    let mut frame = Frame::new();
    let (mut silent, mut busy) = (0, 0);
    for b in 0..BANDS {
        frame.begin(b);
        let formats = Cell::new(0);
        screen::draw_through(&mut frame, v, false, CountFormats(&formats));
        let calls = formats.get();
        if rows.iter().any(|&(y0, y1)| frame.rows_hit(y0, y1)) {
            busy += 1;
        } else {
            silent += 1;
            assert_eq!(calls, 0, "{name}: band {b} hits no text row but formatted {calls} values");
        }
        if frame.rows_hit(main_screen::TOP_BAR_TEXT_ROWS.0, main_screen::TOP_BAR_TEXT_ROWS.1)
            || frame
                .rows_hit(main_screen::BOTTOM_BAR_TEXT_ROWS.0, main_screen::BOTTOM_BAR_TEXT_ROWS.1)
        {
            assert!(calls > 0, "{name}: band {b} holds bar texts but formatted none");
        }
    }
    assert!(
        silent > 0 && busy > 0,
        "{name}: the corpus screen must have both kinds of band ({silent} silent, {busy} busy)"
    );
}

/// The label of `fft` at `shown`, probes 1X.
fn label_of(shown: &Setup, fft: &FftShown) -> Option<fft_label::FftLabel> {
    LabelInputs::new(shown, [Probe::X1; 2], fft).and_then(|i| screen::fft_label_of(&i))
}

/// A channel with a current probe reads its FFT levels in dBA (the amperes every other readout of
/// the channel shows), beside a voltage channel in dBV; the console reply names the unit of each.
#[test]
fn current_probe_fft_levels_read_dba() {
    use scope_core::fft::{Fft, Unit};
    let mut shown = Setup::default();
    shown.ch[0].on = true;
    shown.ch[1].on = true;
    shown.ch[0].range = 10; // 1 V/div
    shown.ch[1].range = 10;
    let peak = run_peak(100, -64).map(|r| r.peak); // -3.0 dBFS = 8.2 dBV
    let cfg = Fft {
        on: true,
        unit: Unit::DbV,
        source: scope_core::fft::Source::Both { next_ch2: false },
        ..Fft::default()
    };
    let fft = FftShown { cfg: Some(cfg), lanes: [peak; 2], ..FftShown::default() };
    // 1 / 10 / 100 / 1000 mV per ampere = 1000 / 100 / 10 / 1 A per volt
    for (option, ampere) in [(2, "68.2"), (3, "48.2"), (4, "28.2"), (5, "8.2")] {
        let probe = [Probe::X1, Probe::of_option(option)];
        let l =
            LabelInputs::new(&shown, probe, &fft).and_then(|i| screen::fft_label_of(&i)).unwrap();
        let [mut a, mut b, mut q] = [(); 3].map(|()| std::string::String::new());
        l.body_line(0, &mut a).unwrap();
        l.body_line(1, &mut b).unwrap();
        l.query(&mut q, None).unwrap();
        assert!(a.ends_with(" 8.2dBV"), "{a}");
        assert!(b.ends_with(&std::format!(" {ampere}dBA")), "probe option {option}: {b}");
        assert!(q.contains(" peak_db 8.2 peak_unit dBV peak2_hz "), "{q}");
        assert!(q.ends_with(&std::format!(" peak2_db {ampere} peak2_unit dBA")), "{q}");
    }
}

fn view_with<'a>(
    o: &'a Own,
    fft_cfg: Option<scope_core::fft::Fft>,
    refs: refs::RefShown,
) -> Screen<'a> {
    Screen {
        fft: fft_texts(
            &o.shown,
            &FftShown { cfg: fft_cfg, peak: run_peak(1000, 100), ..FftShown::default() },
        ),
        refs,
        ..view(o, Page::Scope, Overlay::None)
    }
}

#[test]
fn bands_without_text_rows_format_no_values() {
    use scope_core::fft::Fft;
    let o = own();
    check_formats_only_text_bands("plain", &view(&o, Page::Scope, Overlay::None));
    let mut volt = own();
    volt.menu.set(menu::Setting::CursorType, 1);
    check_formats_only_text_bands("volt cursors", &view(&volt, Page::Scope, Overlay::None));
    let mut time = own();
    time.menu.set(menu::Setting::CursorType, 3);
    let fft = Some(Fft { on: true, ..Fft::default() });
    let mut refs = refs::RefShown::new();
    refs.set_shown(0, scope_core::refwave::Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 });
    check_formats_only_text_bands("fft + time cursors + refs", &view_with(&time, fft, refs));
    // Each one-line readout on its own (the widgets that once formatted in all bands)
    let mut counter = own();
    counter.menu.user.set(menu::Setting::Counter, 1);
    check_formats_only_text_bands("counter", &view(&counter, Page::Scope, Overlay::None));
    let counts = scope_core::hold::MaskCounts { tested: 120, failed: 3 };
    check_formats_only_text_bands(
        "mask",
        &Screen { mask: Some(counts), ..view(&o, Page::Scope, Overlay::None) },
    );
    let mut seg = own();
    let filling =
        menu::SegShown { count: 8, max: 16, held: false, finished: 3, k: 0, ts_clocks: 0 };
    seg.menu.menu.set_inputs(seg.menu.menu.inputs().with_segments(filling));
    check_formats_only_text_bands("segments", &view(&seg, Page::Scope, Overlay::None));
    let mut trend = own();
    trend.menu.user.set_measures(0b1);
    trend.menu.user.set_trend(true);
    check_formats_only_text_bands("trend", &view(&trend, Page::Scope, Overlay::None));
}

/// The cursor readout box and the REF info lines never share a pixel, and `TEXT_GAP` free rows are
/// between them: no / voltage / time cursors, with the voltage lines at the top, middle, bottom,
/// two shown / "missing" REF lines. Each is drawn at the place `main_screen::left_texts` gives.
#[test]
fn readout_box_and_ref_lines_stand_apart() {
    let mut two = refs::RefShown::new();
    two.set_shown(0, scope_core::refwave::Info { source: 0, range: 9, tb: Tb::Us500, probe: 1 });
    two.set_shown(2, scope_core::refwave::Info { source: 1, range: 3, tb: Tb::Us1, probe: 0 });
    let mut missing = refs::RefShown::new();
    missing.not_shown(1, refs::Missing::Empty);
    let blank = render(|_| {});
    for ctype in [0, 1, 3] {
        for lines in [[69, 169], [30, 40], [100, 110], [200, 210], [30, 210]] {
            let mut o = own();
            o.menu.set(menu::Setting::CursorType, ctype);
            o.cursors.rows = lines;
            for refs in [&two, &missing] {
                let bottom = screen::meas_bottom(&o.menu.menu);
                let places = main_screen::left_texts(
                    (&o.menu.user, &o.shown),
                    &o.cursors,
                    None,
                    refs,
                    bottom,
                );
                let img = render(|f| main_screen::ref_info(f, refs, places.ref_top));
                let mut inked = (0..HEIGHT)
                    .filter(|&y| (0..WIDTH).any(|x| img.get(x, y) != blank.get(x, y)))
                    .map(|y| y as i32);
                let (first, last) = (inked.next().unwrap(), inked.next_back().unwrap());
                assert_eq!(places.readout.is_none(), ctype == 0);
                if let Some((y0, y1)) = places.readout.map(|place| place.rows) {
                    assert!(
                        last + main_screen::TEXT_GAP < y0 || y1 + main_screen::TEXT_GAP < first,
                        "cursor type {ctype} lines {lines:?}: box {y0}..={y1}, REF {first}..={last}"
                    );
                }
            }
        }
    }
}

/// The box of the FFT cursors hides no trace column left of the label where it stands below the
/// label, and never takes a line of measurements a user has chosen.
#[test]
fn the_box_of_the_fft_cursors_stands_below_the_label_or_costs_no_measurement() {
    use fft_label::Block;
    let mut o = own();
    o.menu.user.set(menu::Setting::CursorType, 4);
    let mut right = [false; 2];
    for open in [false, true] {
        if open {
            o.menu.key(menu::Key::Measure, 0);
        }
        let bottom = screen::meas_bottom(&o.menu.menu);
        for block in [Block::fft(1), Block::fft(2), Block::fft(6)] {
            for (show, mask) in [0, 1, 2, 3].map(|s| (s, 0x3F)).into_iter().chain([(1, 1)]) {
                let at = std::format!("{block:?} menu open {open} Show {show} types {mask:#x}");
                o.menu.user.set_measures(mask);
                o.menu.user.set_show(show);
                let refs = &refs::RefShown::default();
                let places = |block, bottom| {
                    main_screen::left_texts(
                        (&o.menu.user, &o.shown),
                        &o.cursors,
                        block,
                        refs,
                        bottom,
                    )
                };
                let p = places(Some(block), bottom);
                let place = p.readout.unwrap();
                let measures = measure_view::rows_lines(bottom, p.measure_lines).0;
                assert!(place.rows.1 < measures, "{at}: the box over the measurements");
                assert!(place.rows.1 < bottom, "{at}: the box over the menu");
                assert_eq!(place.right, place.rows.0 > block.last_row(), "{at}");
                right[usize::from(place.right)] = true;
                assert!(show != 0 || place.right, "{at}: nothing is in the way");
            }
        }
    }
    assert_eq!(right, [true; 2], "both places are used");
}

/// The System (DMM, GEN) and Save (GEN) overlays draw the menu bar over rows 209..239 of the mode
/// screen; closing restores the mode screen's own bar; opening, an item step and closing mark every
/// band.
#[test]
fn overlay_menu_draws_over_the_dmm_and_gen_soft_key_rows_and_marks_the_page() {
    let bar_diff = |a: &Image, b: &Image| {
        (softkeys::MENU_Y0..240)
            .map(|y| {
                (0..320usize).filter(|&x| a.get(x, y as usize) != b.get(x, y as usize)).count()
            })
            .sum::<usize>()
    };
    for (page, gen_screen, key) in [
        (Page::Dmm, false, menu::Key::System),
        (Page::Gen, true, menu::Key::System),
        (Page::Gen, true, menu::Key::Save),
    ] {
        let mut o = own();
        let closed = render(|f| screen::draw(f, &view(&o, page, Overlay::None), false));
        let before = drawn(&view(&o, page, Overlay::None));
        assert_eq!(o.menu.overlay_key(key, 0, gen_screen), menu::Event::Redraw);
        let open = render(|f| screen::draw(f, &view(&o, page, Overlay::None), false));
        let d = bar_diff(&closed, &open);
        assert!(d >= 150, "{page:?} {key:?}: {d} bar px differ (bound 150)");
        assert_eq!(
            screen::dirty(&before, &drawn(&view(&o, page, Overlay::None))),
            ALL_BANDS,
            "open marks every band"
        );
        let mid = drawn(&view(&o, page, Overlay::None));
        o.menu.overlay_key(
            if key == menu::Key::Save { menu::Key::F3 } else { menu::Key::F1 },
            10,
            gen_screen,
        );
        assert_eq!(
            screen::dirty(&mid, &drawn(&view(&o, page, Overlay::None))),
            ALL_BANDS,
            "an item press redraws"
        );
        o.menu.close();
        assert!(!o.menu.is_open());
        // the File no. step above is a setting, not part of the frame check
        o.menu.user = menu::UserSettings::new();
        let after = render(|f| screen::draw(f, &view(&o, page, Overlay::None), false));
        assert!(closed.as_bytes() == after.as_bytes(), "{page:?} {key:?}: closed frame restored");
    }
}

/// Math A+B: the CH2 box keeps CH2 (tag "2", CH2's scale, coupling icon) and the Math label shows
/// "Math A+B <unit>" top right in the lane-2 colour (carbon::ORANGE = palette register 10 =
/// palette_10, the compositor's lane-2 colour). The FFT view on: no Math label (its label owns
/// those rows).
#[test]
fn math_keeps_the_ch2_box_and_draws_the_math_label() {
    let mut m = crate::menu_harness::Menu::default();
    let s = Setup::default();
    let p = main_screen::PowerInput { battery_bars: None, external: true, low_battery_off: false };
    m.user.set_math(1);
    let three = screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [0, 0]);
    let unit = screen::math_label(&m.user, &s, false);
    // the default setup: range 10 = 1 V/div, probe 10X on both channels, A+B: 10 V per division in
    // uV
    assert_eq!(unit, Some(scope_core::chan_math::Unit::Uv(10_000_000)));
    assert_eq!(unit, m.user.math_unit(&s));
    assert_eq!(screen::math_label(&m.user, &s, true), None, "FFT view on: no Math label");
    fn tag(inp: &main_screen::LiveInput) -> std::string::String {
        let mut t = main_screen::LiveText::new();
        main_screen::live(inp, &mut t, main_screen::TextBlocks::ALL).ch[1].tag.into()
    }
    assert_eq!(tag(&three), "2");
    let img = render(|f| {
        crate::fft_label::draw_math(f, "A+B", unit, LevelUnit::Probe(Probe::X1), Direct);
    });
    let mut ink = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let c = img.get(x, y);
            if c == crate::fft_label::MATH_INK {
                ink += 1;
                assert!(
                    (crate::fft_label::ROW_TOP as usize..=crate::fft_label::ROW_TOP as usize + 11)
                        .contains(&y),
                    "row {y}"
                );
                assert!(x > 160 && x < crate::draw::KEY_AREA.x1 as usize, "col {x}");
            }
        }
    }
    assert!(ink > 40, "the label is drawn ({ink} px)");
    assert_eq!(crate::fft_label::MATH_INK, carbon::ORANGE);
    assert_eq!(
        fpgamap::glass::code_rgb565(crate::fft_label::MATH_INK.value()),
        Some(fpgamap::glass::DEFAULT_PALETTE[10])
    );
    let none = render(|f| {
        crate::fft_label::draw_math(f, "A+B", None, LevelUnit::Probe(Probe::X1), Direct);
    });
    assert!((0..HEIGHT).all(|y| (0..WIDTH).all(|x| none.get(x, y) == Code::KEY)));
}

// ---- the GEN page's band clip changes no band image ----

/// The corpus: every GEN shape (Sine, Square, Ramp, Pulse with edges and the row window scrolled, a
/// built-in Arb, a file ARB with its table loaded and without) and the open Save / System menus
/// over the GEN page.
#[expect(
    clippy::vec_init_then_push,
    reason = "the test appends the cases one by one, each with its own helper call; a vec! literal would lose that"
)]
fn gen_corpus() -> std::vec::Vec<(&'static str, Own)> {
    use crate::fixture::{FILE_3, PULSE_ROWS, generator_on};
    use scope_core::gen::Shape;
    use scope_core::gen_settings::{Field, Kind};
    let with = |kind: Kind, f_uhz: i64, rows: &[(Field, i64)]| {
        let mut o = own();
        o.fx.gen = generator_on(kind, f_uhz, rows);
        o
    };
    let mut out = std::vec::Vec::new();
    out.push(("sine", with(Kind::Sine, 1_000_000_000, &[])));
    out.push(("square", with(Kind::Square, 1_000_000_000, &[])));
    out.push(("ramp", with(Kind::Ramp, 1_000_000_000, &[(Field::Symmetry, 250)])));
    out.push(("pulse", with(Kind::Pulse, 10_000_000_000, PULSE_ROWS)));
    let mut p = with(Kind::Pulse, 10_000_000_000, PULSE_ROWS);
    for _ in 0..6 {
        let Own { fx, .. } = &mut p;
        fx.gen_ui.key(&mut fx.gen, menu::Key::F4);
    }
    out.push(("pulse_scrolled", p));
    out.push(("arb_builtin", with(Kind::Arb, 1_000_000_000, &[(Field::Type, 2)])));
    let mut loaded = with(Kind::Arb, 1_000_000_000, FILE_3);
    for i in 0..scope_core::gen::TABLE_LEN {
        loaded
            .arb_table
            .sample(i, scope_core::gen::sample(Shape::Ramp { symmetry: 700 }, 1_000_000_000, i));
    }
    loaded.arb_table.done(3);
    out.push(("arb_loaded", loaded));
    out.push(("arb_not_loaded", with(Kind::Arb, 1_000_000_000, FILE_3)));
    for (name, key) in [("menu_save", menu::Key::Save), ("menu_system", menu::Key::System)] {
        let mut o = with(Kind::Pulse, 10_000_000_000, PULSE_ROWS);
        assert_eq!(o.menu.overlay_key(key, 0, true), menu::Event::Redraw);
        out.push((name, o));
    }
    out
}

/// A band outside the preview box (rows 22..=101) takes 0 preview samples
/// (scope_core::gen::Sampler::at / table columns, counted); a band inside (the fixture's cache is
/// empty) fills one period (`scope_core::gen::PREVIEW_COLS`), a loaded file ARB reads the box's 300
/// table columns, a file ARB without its table none (the note).
#[test]
fn gen_bands_outside_the_preview_take_no_samples() {
    use crate::gen_screen::PREVIEW;
    use core::cell::Cell;

    /// Counts the samples a draw takes.
    #[derive(Clone, Copy)]
    struct CountSamples<'a>(&'a Cell<u32>);
    impl crate::band_work::BandWork for CountSamples<'_> {
        fn sample<T>(self, take: impl FnOnce() -> T) -> T {
            self.0.set(self.0.get() + 1);
            take()
        }
    }
    for (name, o) in gen_corpus() {
        let v = view(&o, Page::Gen, Overlay::None);
        let mut f = Box::new(Frame::new());
        let mut inside = 0;
        for b in 0..BANDS {
            f.begin(b);
            let taken = Cell::new(0);
            screen::draw_through(&mut f, &v, false, CountSamples(&taken));
            let n = taken.get();
            let (y0, y1) = ((b * BAND_ROWS) as i32, ((b + 1) * BAND_ROWS - 1) as i32);
            if y1 < PREVIEW.y0 || y0 > PREVIEW.y1 {
                assert_eq!(n, 0, "{name} band {b}: rows {y0}..={y1} outside the preview");
            } else {
                inside += 1;
                let w = (PREVIEW.x1 - PREVIEW.x0 + 1) as u32;
                let fill = scope_core::gen::PREVIEW_COLS as u32;
                assert_eq!(
                    n,
                    if name == "arb_not_loaded" {
                        0
                    } else if name == "arb_loaded" {
                        w
                    } else {
                        fill
                    },
                    "{name} band {b}"
                );
            }
        }
        assert_eq!(
            inside,
            (PREVIEW.y1 / BAND_ROWS as i32 - PREVIEW.y0 / BAND_ROWS as i32 + 1) as usize,
            "{name}"
        );
    }
}

// ---- the GEN preview cache ----

/// With the preview cache filled for the shown setting (as the fw's pass_draw does before the
/// sweep), the bands of the GEN page draw the curve the cache holds (a sentinel written into it
/// shows in every column: the band draw does not sample again) and the page renders as the gold; an
/// unchanged setting refills nothing (a sentinel in the cache survives `update`), a change of the
/// table (shape, or a Pulse's frequency) refills it with at most 150
/// (`scope_core::gen::PREVIEW_COLS`: every column of the sentinel is replaced), a change that keeps
/// the table (a Sine's frequency) with none; a file ARB takes none (its table preview is drawn).
#[test]
fn gen_preview_cache_takes_no_sample_per_band() {
    use crate::fixture::{PULSE_ROWS, generator_on};
    use crate::gen_screen::page;
    use scope_core::gen::{PREVIEW_COLS, Shape};
    use scope_core::gen_settings::{Field, Kind};
    /// Above every row offset (`page::PREVIEW_H` = 60).
    const SENT: u8 = u8::MAX;
    const _: () = assert!((page::PREVIEW_H as u8) < SENT);
    let fnv = |img: &Image| {
        img.as_bytes().iter().fold(0xcbf2_9ce4_8422_2325u64, |a, &x| {
            (a ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3)
        })
    };
    // the columns of the cache that differ from the sentinel = the columns a fill wrote
    let written = |o: &Own| o.fx.gen_preview.vals.iter().filter(|&&v| v != SENT).count();
    // the bands draw the held curve: a constant offset `off` in the cache is a line `off` rows
    // above the curve's bottom row (every pixel column of the preview), which the render of another
    // offset does not have there
    let held_line = |o: &mut Own, off: u8| {
        o.fx.gen_preview.vals = [off; PREVIEW_COLS];
        render(|f| screen::draw(f, &view(o, Page::Gen, Overlay::None), false))
    };
    for (name, mut o) in gen_corpus() {
        let file = matches!(o.fx.gen.shape(), Shape::File(_));
        o.fx.gen_preview = crate::gen_screen::PreviewCache::EMPTY;
        o.fx.gen_preview.vals = [SENT; PREVIEW_COLS];
        o.fx.gen_preview.update(&o.fx.gen);
        let n = written(&o);
        assert_eq!(n, if file { 0 } else { PREVIEW_COLS }, "{name}: fill");
        assert!(n <= 150, "{name}: fill {n}");
        if !file {
            // the cached curve renders as the sampled one (gold)
            let got = fnv(&render(|f| screen::draw(f, &view(&o, Page::Gen, Overlay::None), false)));
            let keep = o.fx.gen_preview;
            o.fx.gen_preview = crate::gen_screen::PreviewCache::EMPTY;
            let gold =
                fnv(&render(|f| screen::draw(f, &view(&o, Page::Gen, Overlay::None), false)));
            o.fx.gen_preview = keep;
            assert_eq!(got, gold, "{name}: cached render");
            // the bands draw what the cache holds (no band samples again)
            let (a, b) = (held_line(&mut o, 20), held_line(&mut o, 40));
            for x in crate::gen_screen::PREVIEW.x0..=crate::gen_screen::PREVIEW.x1 {
                for off in [20, 40] {
                    let y = (page::CURVE_BOTTOM - off) as usize;
                    assert_ne!(
                        a.get(x as usize, y),
                        b.get(x as usize, y),
                        "{name}: column {x}, offset {off}"
                    );
                }
            }
            o.fx.gen_preview = keep;
        }
        // unchanged setting: no refill
        o.fx.gen_preview.vals = [SENT; PREVIEW_COLS];
        o.fx.gen_preview.update(&o.fx.gen);
        assert_eq!(written(&o), 0, "{name}: unchanged setting refilled");
    }
    // setting changes: (from, to, refills)
    let pulse = |f_uhz| generator_on(Kind::Pulse, f_uhz, PULSE_ROWS);
    let sine = |f_uhz| generator_on(Kind::Sine, f_uhz, &[]);
    let ramp = generator_on(Kind::Ramp, 1_000_000_000, &[(Field::Symmetry, 250)]);
    for (from, to, refill) in [
        (sine(1_000_000_000), sine(5_000_000_000), false),
        (sine(1_000_000_000), ramp, true),
        (pulse(10_000_000_000), pulse(20_000_000_000), true),
        (ramp, pulse(10_000_000_000), true),
    ] {
        let mut o = own();
        let Own { fx, .. } = &mut o;
        fx.gen_preview.update(&from);
        fx.gen = to;
        let before = fx.gen_preview;
        fx.gen_preview.update(&fx.gen);
        // the refilled curve is the new setting's: the render equals the uncached one
        let mut fresh = own();
        fresh.fx.gen = to;
        let draw =
            |o: &Own| fnv(&render(|f| screen::draw(f, &view(o, Page::Gen, Overlay::None), false)));
        assert_eq!(draw(&o), draw(&fresh), "{from:?} -> {to:?}: render");
        // a sentinel in the cache of `from`: replaced in every column when the table changes, else
        // it survives
        o.fx.gen_preview = before;
        o.fx.gen_preview.vals = [SENT; PREVIEW_COLS];
        let Own { fx, .. } = &mut o;
        fx.gen_preview.update(&fx.gen);
        let n = written(&o);
        assert_eq!(n, if refill { PREVIEW_COLS } else { 0 }, "{from:?} -> {to:?}");
        assert!(n <= 150);
    }
}

/// Changed-band count of each status-only update on the scope screen, printed as one line per case
/// (`<case> <n>/<BANDS>` after the label the test prints), `n` = `screen::dirty(old,
/// new).count_ones()`. Each UI merge quotes the lines; a rise over the ceiling table below fails
/// the test (lowering a ceiling is the improvement to commit).
///
/// Run (main quotes the lines at each UI merge):
///   cd mcu && ~/.cargo/bin/cargo test --target x86_64-unknown-linux-gnu -p ui \
///     -- --nocapture band_count
///
/// Here "status-only" = a change of a state the user reads off one widget (trigger state, Run/Stop
/// marker, power symbol, menu-bar minute, note line, measure / counter value), not a change of a
/// setting or of the waveform area.
#[test]
fn band_count_status_only_scope() {
    // (case, ceiling): today's measured count is the ceiling
    const CEILING: [(&str, u32); 10] = [
        ("trigger_trigd_to_auto", 3),
        ("trigger_auto_to_trigd", 3),
        ("run_stop_held_marker", 3),
        ("run_to_stop", 3),
        ("battery_bars", 3),
        ("usb_power", 3),
        ("menu_bar_minute_tick_menu_open", 7),
        ("note_set", 3),
        ("note_cleared", 3),
        ("counter_value", 3),
    ];
    let mut o = own();
    let mut counts: [u32; CEILING.len()] = [0; CEILING.len()];
    fn plain(o: &Own) -> Screen<'_> {
        view(o, Page::Scope, Overlay::None)
    }

    // trigger state: the Trig'd lamp follows `triggered` (Auto / Ready = not triggered)
    let a = drawn(&Screen { triggered: true, ..plain(&o) });
    let b = drawn(&Screen { triggered: false, ..plain(&o) });
    counts[0] = screen::dirty(&a, &b).count_ones();
    counts[1] = screen::dirty(&b, &a).count_ones();
    // Run / Stop: the held marker (a running screen held by the pass) and the Stop state itself
    let v = plain(&o);
    counts[2] =
        screen::dirty(&screen::Drawn::of(&v, false), &screen::Drawn::of(&v, true)).count_ones();
    counts[3] = screen::dirty(&drawn(&v), &drawn(&Screen { running: !v.running, ..v.clone() }))
        .count_ones();
    // battery bars / USB power
    let bars = |b: u8| Screen {
        power: main_screen::PowerInput { battery_bars: Some(b), ..v.power },
        ..v.clone()
    };
    counts[4] = screen::dirty(&drawn(&v), &drawn(&bars(0))).count_ones();
    counts[5] = screen::dirty(
        &drawn(&v),
        &drawn(&Screen {
            power: main_screen::PowerInput { external: true, ..v.power },
            ..v.clone()
        }),
    )
    .count_ones();
    // the menu bar's "Turned on" minute with a menu open
    o.menu.key(menu::Key::System, 0);
    o.menu.key(menu::Key::F1, 10); // System > Display
    o.menu.key(menu::Key::F4, 11); // page 2: the page with the Turned-on item
    assert!(o.menu.shows_turned_on());
    let before = drawn(&plain(&o));
    o.menu.menu.set_inputs(o.menu.menu.inputs().with_on_ms(120_000));
    counts[6] = screen::dirty(&before, &drawn(&plain(&o))).count_ones();
    // note line set / cleared
    let mut o = own();
    let before = drawn(&plain(&o));
    o.note.show(0, crate::note::Message::NoSignal);
    let with_note = drawn(&plain(&o));
    counts[7] = screen::dirty(&before, &with_note).count_ones();
    counts[8] = screen::dirty(&with_note, &before).count_ones();
    // measure counter value
    o.note = note::Note::default();
    o.menu.set(menu::Setting::Counter, 1);
    let v = plain(&o);
    counts[9] =
        screen::dirty(&drawn(&v), &drawn(&Screen { counter_freq: Some(2_000_000), ..v.clone() }))
            .count_ones();

    for ((case, ceiling), n) in CEILING.iter().zip(counts) {
        std::println!("BAND-COUNT {case} {n}/{BANDS}");
        assert!(n <= *ceiling, "{case}: {n} bands changed, ceiling {ceiling}");
        // the floor: a dirty() that marks no band for a visible change is a lost redraw
        assert!(n >= 1, "{case}: no band marked, the change would not be drawn");
    }
}

/// The one page rule (fw screen_view! + shown_note): a test screen in range beats every mode; none
/// or out of range = the mode's live page.
#[test]
fn page_test_screen_beats_mode() {
    use scope_core::instrument::Mode;
    let n = crate::screens::ALL.len();
    for mode in [Mode::Osc, Mode::Dmm, Mode::Gen] {
        let live = match mode {
            Mode::Osc => Page::Scope,
            Mode::Dmm => Page::Dmm,
            Mode::Gen => Page::Gen,
        };
        assert_eq!(screen::page(Some(0), mode), Page::Test(0));
        assert_eq!(screen::page(Some(n - 1), mode), Page::Test(n - 1));
        assert_eq!(screen::page(Some(n), mode), live, "out of range: the mode's page");
        assert_eq!(screen::page(Some(usize::MAX), mode), live);
        assert_eq!(screen::page(None, mode), live);
    }
}

/// The one overlay rule (fw screen_view! + the SETUP2? / SETUP3? code): About beats the image panel
/// (the panel is not asked then), the image panel beats none; codes 0 / 1 / 2.
#[test]
fn overlay_about_beats_image() {
    use crate::fpga_image::ImageNote;
    let note = ImageNote {
        missing: true,
        ready: 0,
        id: 0,
        map_rev: 0,
        expect: fpgamap::image::EXPECTED,
        kind: None,
    };
    let about = || about::About {
        model: "m",
        tag: "t",
        serial: "s",
        firmware: "f",
        image_id: 1,
        v3: None,
        on_ms: 7,
        display: scope_core::display_id::DisplayKind::Type1,
    };
    let k = screen::overlay_choice(true, || panic!("image asked while About is open"));
    assert_eq!((k, k.code()), (Overlay::About(()), 1));
    assert_eq!(k.map(|()| about()), Overlay::About(about()));
    let k = screen::overlay_choice(false, || Some(note));
    assert_eq!((k, k.code()), (Overlay::Image(note), 2));
    assert_eq!(
        k.map(|()| -> about::About<'_> { panic!("About built for the image panel") }),
        Overlay::Image(note)
    );
    let k = screen::overlay_choice(false, || None);
    assert_eq!((k, k.code()), (Overlay::None, 0));
    assert_eq!(
        k.map(|()| -> about::About<'_> { panic!("About built for no panel") }),
        Overlay::None
    );
}

/// `Drawn` holds change keys, not the values of the analysis views: its size is what
/// `Drawn::update` holds twice on its fw stack frame (fw stack-frame check: update <= 960 B). Host
/// sizes (816 with `Menu::list_sel`: the host Menu had no padding left, the fw Menu stays within
/// its 72 B guard; 832 with the ten serial-trigger Settings, +10 B of UserSettings padded to 16 on
/// the host; 840 with the key of the cursor readings on the spectrum, +8 B); the fw's are smaller
/// (8 B `&str`).
#[test]
fn drawn_holds_keys_not_view_values() {
    assert!(
        core::mem::size_of::<screen::Drawn>() <= 840,
        "Drawn {} B",
        core::mem::size_of::<screen::Drawn>()
    );
}

/// A file table of the same GEN settings: the GEN page redraws when a load starts (`ArbLoad` clears
/// the preview) and when it ends, also when one pass saw neither and the slot is the same.
#[test]
fn dirty_gen_table_load_marks_the_gen_page() {
    let mut o = own();
    o.fx.arb_table.done(2);
    let loaded = drawn(&view(&o, Page::Gen, Overlay::None));
    assert_eq!(screen::dirty(&loaded, &drawn(&view(&o, Page::Gen, Overlay::None))), 0);
    o.fx.arb_table.clear();
    let loading = drawn(&view(&o, Page::Gen, Overlay::None));
    assert_eq!(screen::dirty(&loaded, &loading), crate::ALL_BANDS, "load start");
    o.fx.arb_table.done(2);
    let again = drawn(&view(&o, Page::Gen, Overlay::None));
    assert_eq!(screen::dirty(&loading, &again), crate::ALL_BANDS, "load end");
    assert_eq!(screen::dirty(&loaded, &again), crate::ALL_BANDS, "a reload within one pass");
}

#[test]
fn dirty_dmm_stats_change_marks_the_dmm_page() {
    let mut o = own();
    let a = drawn(&view(&o, Page::Dmm, Overlay::None));
    assert_eq!(screen::dirty(&a, &drawn(&view(&o, Page::Dmm, Overlay::None))), 0);
    o.dmm_ui.stats_toggle(); // Return: Min / Max / Avg on
    let b = drawn(&view(&o, Page::Dmm, Overlay::None));
    assert_eq!(screen::dirty(&a, &b), crate::ALL_BANDS);
}

/// A new level of a cursor line on a running spectrum, or the same text read from the other
/// channel: a stale readout, or a full redraw at every FFT run.
#[test]
fn dirty_spectrum_cursor_change_marks_the_readout_box() {
    let mut o = own();
    o.menu.set(menu::Setting::CursorType, 4);
    let cfg = scope_core::fft::Fft { on: true, ..Default::default() };
    let mut texts = SpectrumTexts::default();
    let mut at = |tenth_db, ink| {
        let level = cursor::Level::Db(tenth_db);
        let line = cursor::Reading { milli_hz: 1_000_000, level, channel: None, ink, scale: None };
        let cursors = Some([line; 2]);
        let fft = FftShown { cfg: Some(cfg), cursors, ..FftShown::default() };
        texts.update(&o.shown, [Probe::X1; 2], &fft);
        let v = Screen { fft: &texts, ..view(&o, Page::Scope, Overlay::None) };
        screen::Drawn::of(&v, false)
    };
    let a = at(-60, carbon::CH1);
    assert_eq!(screen::dirty(&a, &at(-60, carbon::CH1)), 0);
    // no measurement on: the box stands below the label
    let top = fft_label::Block::fft(1).last_row() + 1 + main_screen::TEXT_GAP;
    let b = at(-61, carbon::CH1);
    assert_eq!(screen::dirty(&a, &b), rows((top, top + 35)));
    assert_eq!(screen::dirty(&b, &at(-61, carbon::CH2)), rows((top, top + 35)));
}

/// Another peak value or peak table marks the rows of the body and of the numbers at the peaks,
/// another start bin those of the axes and the label, not the screen; a label of another height
/// moves the cursor readout box and marks every band.
#[test]
fn dirty_fft_label_change_marks_its_rows() {
    use scope_core::{fft::Fft, fft_peaks, fft_view::Trace};
    let o = own();
    let cfg = Fft { on: true, peaks: true, ..Default::default() };
    let table = |line: usize| {
        let mut cols = [0i16; scope_core::fft_mcu::COLUMNS];
        cols[line] = 3000;
        let mut t = Trace::new();
        t.update(
            &cols,
            scope_core::fft::Mode::Normal,
            0,
            scope_core::fft::Peak { bin: 0, code: scope_core::fft_mcu::FLOOR_CODE, fine: 0 },
        );
        Some(fft_peaks::ShownPeaks::of(&[t, Trace::new()], &cfg, &o.shown, [0; 2]))
    };
    let mut texts = SpectrumTexts::default();
    let mut at = |table| {
        let fft = FftShown { cfg: Some(cfg), table, ..FftShown::default() };
        texts.update(&o.shown, [Probe::X1; 2], &fft);
        let v = Screen { fft: &texts, ..view(&o, Page::Scope, Overlay::None) };
        screen::Drawn::of(&v, false)
    };
    let a = at(table(100));
    assert_eq!(screen::dirty(&a, &at(table(100))), 0);
    let table_rows = rows((fft_label::BODY_TOP, fft_label::Block::fft(1).last_row()));
    // the number of the peak: under the axis numbers
    let high = rows((fft_label::ROW_TOP, fft_label::ROW_TOP + crate::draw::CELL_H - 1));
    assert_eq!(screen::dirty(&a, &at(table(20))), table_rows | high);
    assert_eq!(screen::dirty(&a, &at(None)), table_rows | high, "the peak line in its place");

    let one = |start_bin, code| Screen {
        fft: fft_texts(
            &o.shown,
            &FftShown {
                cfg: Some(Fft { on: true, zoom: 3, start_bin, ..Fft::default() }),
                peak: run_peak(100, code),
                ..FftShown::default()
            },
        ),
        ..view(&o, Page::Scope, Overlay::None)
    };
    for (what, new, want) in [
        ("peak", one(0, 1000), table_rows),
        ("start bin", one(500, 3000), rows((fft_label::AXIS_TOP, fft_label::AXIS_LAST))),
    ] {
        let (dirty, differ) = assert_dirty_covers(what, &one(0, 3000), false, &new, false);
        assert_eq!(dirty, want, "{what}");
        assert_ne!(differ, 0, "{what}: the change shows");
    }
}

/// The levels of the peak table change with every run: a cursor readout drawn again with each of
/// them slows the spectrum down. A readout that changes, comes, goes or moves with the label is
/// drawn.
#[test]
fn the_cursor_readout_is_drawn_only_when_it_changes() {
    use scope_core::{fft, fft_mcu, fft_peaks, fft_view::Trace};
    let mut o = own();
    o.menu.set(menu::Setting::CursorType, 4);
    let cfg = fft::Fft { on: true, peaks: true, ..Default::default() };
    let at = |column: usize, code, level: Option<i32>| {
        let mut cols = [0i16; fft_mcu::COLUMNS];
        cols[column] = code;
        let mut t = Trace::new();
        let peak = fft::Peak { bin: 0, code: fft_mcu::FLOOR_CODE, fine: 0 };
        t.update(&cols, fft::Mode::Normal, 0, peak);
        let table = Some(fft_peaks::ShownPeaks::of(&[t, Trace::new()], &cfg, &o.shown, [0; 2]));
        let line = |tenth_db| cursor::Reading {
            milli_hz: 1_000_000,
            level: cursor::Level::Db(tenth_db),
            channel: None,
            ink: carbon::CH1,
            scale: None,
        };
        let cursors = level.map(|l| [line(l); 2]);
        let fft = FftShown { cfg: Some(cfg), table, cursors, ..FftShown::default() };
        Screen { fft: fft_texts(&o.shown, &fft), ..view(&o, Page::Scope, Overlay::None) }
    };
    let old = at(40, 3000, Some(-60));
    let block = old.fft.label().block().unwrap();
    let readout = rows(block.readout_rows());
    for (what, new, want) in [
        (
            "a level of the table",
            at(40, 2995, Some(-60)),
            rows((block.body_row(), block.last_row())),
        ),
        ("a level of a line", at(40, 3000, Some(-61)), readout),
        ("no lines", at(40, 3000, None), readout),
        ("a peak under the label", at(280, 3000, Some(-60)), ALL_BANDS),
    ] {
        let (dirty, differ) = assert_dirty_covers(what, &old, false, &new, false);
        assert_eq!(dirty, want, "{what}");
        assert_ne!(differ, 0, "{what}: the change shows");
    }
    let (dirty, _) = assert_dirty_covers("lines", &at(40, 3000, None), false, &old, false);
    assert_eq!(dirty, readout, "lines");
}

/// The number of a peak that moves to another height leaves its old one on the screen; of two peaks
/// a few columns apart one number covers the other.
#[test]
fn the_number_of_a_peak_moves_with_its_tip() {
    use scope_core::{fft::Fft, fft_peaks, fft_view::Trace};
    let o = own();
    let cfg = Fft { on: true, peaks: true, marker: false, ..Default::default() };
    let mut cols = [0i16; scope_core::fft_mcu::COLUMNS];
    (cols[60], cols[65]) = (1500, 1450);
    let mut t = Trace::new();
    let code = scope_core::fft_mcu::FLOOR_CODE;
    let peak = scope_core::fft::Peak { bin: 0, code, fine: 0 };
    t.update(&cols, scope_core::fft::Mode::Normal, 0, peak);
    let traces = [t, Trace::new()];
    let peaks = |lower| fft_peaks::ShownPeaks::of(&traces, &cfg, &o.shown, [lower; 2]);
    let at = |lower| {
        let table = Some(peaks(lower));
        let fft = FftShown { cfg: Some(cfg), table, ..FftShown::default() };
        Screen { fft: fft_texts(&o.shown, &fft), ..view(&o, Page::Scope, Overlay::None) }
    };
    let (dirty, differ) = assert_dirty_covers("tip", &at(0), false, &at(500), false);
    assert_ne!(differ, 0, "the number moved");
    // from the top row of the first number to the tip of the second peak
    let number_rows = |lower| {
        let table = peaks(lower).table;
        let mut tips = table.tips().map(|(_, y)| cursor::ROW_MIN + i32::from(y.expect("a peak")));
        let (first, second) = (tips.next().unwrap(), tips.next().unwrap());
        (first - crate::draw::CELL_H, second)
    };
    let (high, low) = (number_rows(0), number_rows(500));
    assert_eq!(dirty & !(rows(high) | rows(low)), 0, "only the rows of the numbers");
    let img = render(|f| screen::draw(f, &at(0), false));
    let ink = |x0: usize, x1: usize| {
        (high.0 as usize..high.1 as usize)
            .flat_map(|y| (x0..x1).map(move |x| (x, y)))
            .filter(|&(x, y)| img.get(x, y) == crate::carbon::CH1)
            .count()
    };
    let number = |s: &str| {
        let mut n = 0;
        for ch in s.chars() {
            crate::face::FACE_S.glyph_ink(ch, |_, _| n += 1);
        }
        n
    };
    // the first number starts 3 columns right of its tip
    let first = cursor::COL_MIN as usize + 60 + 3;
    assert_eq!(ink(55, first), 0, "nothing on the spike");
    assert_eq!(ink(first, 90), number("12"), "both numbers in full");
}

/// A level at the left edge gives way to a peak beside it: a part of it that stays on the screen is
/// read as another level.
#[test]
fn a_level_of_the_left_edge_leaves_nothing_at_its_place() {
    use scope_core::{fft::Fft, fft_mcu, fft_peaks, fft_view::Trace};
    let o = own();
    let cfg = Fft { on: true, peaks: true, zoom: 3, start_bin: 1024, ..Default::default() };
    let shown = |column: usize, level: i16| {
        let mut cols = [0i16; fft_mcu::COLUMNS];
        cols[column] = level;
        let mut t = Trace::new();
        let peak = scope_core::fft::Peak { bin: 0, code: fft_mcu::FLOOR_CODE, fine: 0 };
        t.update(&cols, scope_core::fft::Mode::Normal, 0, peak);
        let table = Some(fft_peaks::ShownPeaks::of(&[t, Trace::new()], &cfg, &o.shown, [0; 2]));
        fft_texts(&o.shown, &FftShown { cfg: Some(cfg), table, ..FftShown::default() })
    };
    let texts = [true, false].map(|stands| {
        let mut levels = (500..1700).step_by(20).map(|level| shown(10, level));
        let level = levels.find(|t| t.label().left[0] == stands);
        level.unwrap_or_else(|| panic!("no level gives {stands}"))
    });
    for (old, new) in texts.iter().flat_map(|a| texts.iter().map(move |b| (a, b))) {
        let at = |fft: &'static _| Screen { fft, ..view(&o, Page::Scope, Overlay::None) };
        assert_dirty_covers("left edge", &at(old), false, &at(new), false);
    }
    // nor does the number of a peak follow the last digit of a level: "-10" and "1" read as -101;
    // that of a tip right of the level moves away, and the level stays
    let (mut beside, mut moved) = (0, 0);
    for (column, level) in (10..30).flat_map(|c| (500..1700).step_by(20).map(move |l| (c, l))) {
        let texts = shown(column, level);
        let label = texts.label();
        let Some((x0, top)) = label.ranks[0] else { continue };
        let tip = cursor::COL_MIN + column as i32;
        for i in 0..fft_label::LEFT_NUMBERS {
            let cell = label.left_cell(i);
            if top <= cell.y1 && top + crate::draw::CELL_H > cell.y0 {
                assert_eq!(label.left[i], tip > cell.x1, "column {column}: {x0}, {cell:?}");
                if label.left[i] {
                    beside += 1;
                    moved += i32::from(x0 > tip + 3);
                    assert_eq!(x0, (tip + 3).max(cell.x1 + 7), "column {column}: {cell:?}");
                }
            }
        }
    }
    assert!(beside > moved && moved > 0, "{beside}, {moved}");
}

/// A number below the box, pushed aside by others, on the spike beside its own or not in the order
/// of the tips is read as that of another line; two on one place are read as neither.
#[test]
fn a_number_stands_at_its_tip_or_not_at_all() {
    use scope_core::{fft::Fft, fft_mcu, fft_peaks, fft_view::Trace};
    let mut o = own();
    o.shown.ch[1].on = true;
    let ch1 = scope_core::fft::Source::Ch1;
    let both = scope_core::fft::Source::Both { next_ch2: false };
    // (source, columns and codes of the peaks of each channel, how many have a number)
    let cases = [
        // cut off at the top; the box leaves the second free, but not the third too
        (ch1, [(200, 2000), (220, 1700), (260, 1000)], 2),
        // a few columns apart, on CH2 one further: two have no room beside their tips
        (both, [(60, 1000), (65, 990), (70, 980)], 4),
        // the number of the lowest would cut the spike right of it: left of its tip
        (ch1, [(65, 1000), (60, 800), (120, 900)], 3),
        // two columns apart: level, the right ones higher, the middle one higher, and lower: no
        // place between two spikes
        (ch1, [(62, 1000), (64, 990), (60, 980)], 3),
        (ch1, [(64, 1000), (62, 700), (60, 500)], 3),
        (ch1, [(62, 1000), (60, 700), (64, 690)], 3),
        (ch1, [(60, 1000), (64, 990), (62, 500)], 2),
        // on CH2 one further, in the same text rows: its second is between the two of CH1
        (both, [(62, 1000), (60, 990), (120, 900)], 5),
    ];
    for (source, peaks, numbers) in cases {
        let cfg = Fft { on: true, peaks: true, source, ..Default::default() };
        let traces = [0, 1].map(|further| {
            let mut cols = [0i16; fft_mcu::COLUMNS];
            for (column, code) in peaks {
                cols[column + further] = code;
            }
            let mut t = Trace::new();
            let peak = scope_core::fft::Peak { bin: 0, code: fft_mcu::FLOOR_CODE, fine: 0 };
            t.update(&cols, scope_core::fft::Mode::Normal, 0, peak);
            t
        });
        let table = fft_peaks::ShownPeaks::of(&traces, &cfg, &o.shown, [0; 2]);
        let fft = FftShown { cfg: Some(cfg), table: Some(table), ..FftShown::default() };
        let mut texts = SpectrumTexts::default();
        texts.update(&o.shown, [Probe::X1; 2], &fft);
        let label = texts.label();
        let [panel, _] = label.places(label.block().unwrap(), 0);
        let mut shown = 0;
        let place = |(column, tip): (_, Option<_>)| {
            (cursor::COL_MIN + column as i32, cursor::ROW_MIN + i32::from(tip.unwrap()))
        };
        for (rank, (x, y)) in label.ranks.iter().zip(table.table.tips().map(place)) {
            let Some((x0, top)) = *rank else { continue };
            shown += 1;
            let cell = crate::draw::CELL_H;
            assert!((top - y).abs() <= cell + 1, "{x}, {y}: {x0}, {top}");
            let digit_w = crate::face::FACE_S.width_bound("1");
            assert!(
                (3..=cell).contains(&(x0 - x)) || x0 + digit_w == x - 1,
                "{x}, {y}: {x0}, {top}: beside the tip"
            );
            assert!(!panel.contains(x, y), "{x}, {y}: a hidden tip");
            // a spike falls in the column after its tip
            let on_spike = x0 - 1..x0 + digit_w;
            for (other, (of, y)) in label.ranks.iter().zip(table.table.tips().map(place)) {
                assert!(
                    !on_spike.contains(&of) || y >= top + cell,
                    "{of}, {y}: {x0}, {top}: a cut spike"
                );
                if let Some((at, _)) = other.filter(|o| of > x && (o.1 - top).abs() < cell) {
                    assert!(x0 + digit_w <= at, "{x}, {of}: {x0}, {at}: not in order");
                }
            }
        }
        assert_eq!(shown, numbers, "{peaks:?}: {panel:?} {:?}", label.ranks);
    }
}

/// A square wave on both channels: two equal numbers side by side at each line are read as "11",
/// "22".
#[test]
fn two_spectra_share_the_number_of_a_common_peak() {
    use scope_core::{fft::Fft, fft_mcu, fft_peaks, fft_view::Trace};
    let mut o = own();
    o.shown.ch[1].on = true;
    let source = scope_core::fft::Source::Both { next_ch2: false };
    let cfg = Fft { on: true, peaks: true, marker: false, source, ..Default::default() };
    let trace = |peaks: &[(usize, i16)]| {
        let mut cols = [0i16; fft_mcu::COLUMNS];
        peaks.iter().for_each(|&(column, code)| cols[column] = code);
        let mut t = Trace::new();
        let peak = scope_core::fft::Peak { bin: 0, code: fft_mcu::FLOOR_CODE, fine: 0 };
        t.update(&cols, scope_core::fft::Mode::Normal, 0, peak);
        t
    };
    for apart in [0, 1] {
        // the first peak is higher on CH1, the second on CH2, the third on CH2 alone
        let ch1 = trace(&[(40, 1500), (80, 1200)]);
        let ch2 = trace(&[(40 + apart, 1400), (80 + apart, 1300), (120, 1100)]);
        let table = fft_peaks::ShownPeaks::of(&[ch1, ch2], &cfg, &o.shown, [0; 2]);
        let tips: std::vec::Vec<_> =
            table.table.tips().map(|(_, y)| cursor::ROW_MIN + i32::from(y.unwrap())).collect();
        assert_eq!(tips.len(), 5);
        let lanes = [Some(scope_core::fft::Peak { bin: 100, code: -64, fine: 0 }); 2];
        let fft = FftShown { cfg: Some(cfg), table: Some(table), lanes, ..FftShown::default() };
        let v = Screen { fft: fft_texts(&o.shown, &fft), ..view(&o, Page::Scope, Overlay::None) };
        let ranks = v.fft.label().ranks;
        let img = render(|f| screen::draw(f, &v, false));
        // the inks of the cell of line i's number
        let inks = |i: usize| {
            let (x0, top) = ranks[i].unwrap();
            [Code::WHITE, carbon::CH1, carbon::CH2].map(|ink| {
                (top..top + crate::draw::CELL_H)
                    .flat_map(|y| (x0..x0 + 6).map(move |x| (x as usize, y as usize)))
                    .any(|(x, y)| img.get(x, y) == ink)
            })
        };
        for (first, second, column) in [(0, 2, 40), (1, 3, 80)] {
            assert_eq!(ranks[first].unwrap().0, cursor::COL_MIN + column + 3, "right of the tip");
            if apart == 0 {
                assert_eq!(ranks[first], ranks[second], "one number");
                let higher = tips[first].min(tips[second]);
                assert_eq!(ranks[first].unwrap().1, higher - crate::draw::CELL_H);
                assert_eq!(inks(first), [true, false, false], "of no channel");
            } else {
                assert_ne!(ranks[first], ranks[second], "a number each");
                assert_eq!(inks(first), [false, true, false]);
                assert_eq!(inks(second), [false, false, true]);
            }
        }
        assert_eq!(inks(4), [false, false, true], "CH2's third peak is its own");
    }
}

/// The box stands over the peaks the user reads, or jumps from pass to pass as their levels waver.
#[test]
fn the_box_leaves_the_listed_tips_free_and_stands_still() {
    use scope_core::{fft::Fft, fft_mcu, fft_peaks, fft_view::Trace};
    let o = own();
    let cfg = Fft { on: true, peaks: true, ..Default::default() };
    let level = cursor::Level::Db(-60);
    let reading = cursor::Reading {
        milli_hz: 1_000_000,
        level,
        channel: None,
        ink: carbon::CH1,
        scale: None,
    };
    for cursors in [None, Some([reading; 2])] {
        let mut texts = SpectrumTexts::default();
        let mut blocks = std::vec::Vec::new();
        for waver in [0, 20, -20, 10] {
            // two peaks left of the box, two under its first place
            let mut cols = [0i16; fft_mcu::COLUMNS];
            (cols[40], cols[80]) = (2000, 1000);
            (cols[200], cols[280]) = (1500 + waver, 1400 - waver);
            let mut t = Trace::new();
            let peak = scope_core::fft::Peak { bin: 0, code: fft_mcu::FLOOR_CODE, fine: 0 };
            t.update(&cols, scope_core::fft::Mode::Normal, 0, peak);
            let table = fft_peaks::ShownPeaks::of(&[t, Trace::new()], &cfg, &o.shown, [0; 2]);
            let fft =
                FftShown { cfg: Some(cfg), table: Some(table), cursors, ..FftShown::default() };
            texts.update(&o.shown, [Probe::X1; 2], &fft);
            let block = texts.label().block().unwrap();
            let readout = if cursors.is_some() { 90 } else { 0 };
            let places = texts.label().places(block, readout);
            for (column, tip) in table.table.tips() {
                let x = cursor::COL_MIN + column as i32;
                let y = cursor::ROW_MIN + i32::from(tip.unwrap());
                assert!(places.iter().all(|p| !p.contains(x, y)), "tip {x}, {y}: {places:?}");
                let first = fft_label::ROW_TOP;
                let behind = (first..first + block.last_row() - block.first_row()).contains(&y);
                assert!(behind || ![200, 280].contains(&column), "row {y}: not at the first place");
            }
            blocks.push(block);
        }
        assert!(blocks.iter().all(|&b| b == blocks[0]), "{blocks:?}");
    }
}

/// The fw's reason (`FftShown::notice`) is an input of the label: a change redraws, the label
/// then carries the reason whatever the last peak, and `FFT?` is the same with it set or clear (dB,
/// dBV, Peaks on).
#[test]
fn a_notice_redraws_and_names_the_reason() {
    use crate::fft_label::Notice;
    use scope_core::fft::{Fft, Unit};
    let o = own();
    let cfg = Fft { on: true, ..Default::default() };
    let mut texts = SpectrumTexts::default();
    let mut at = |notice| {
        let fft =
            FftShown { cfg: Some(cfg), peak: run_peak(100, 3000), notice, ..FftShown::default() };
        texts.update(&o.shown, [Probe::X1; 2], &fft);
        screen::Drawn::of(&Screen { fft: &texts, ..view(&o, Page::Scope, Overlay::None) }, false)
    };
    let [clear, set, again] = [None, Some(Notice::NoFft), None].map(&mut at);
    assert_ne!(screen::dirty(&clear, &set), 0, "the flag alone redraws");
    assert_ne!(screen::dirty(&set, &again), 0, "and back");
    // the label: the text instead of a peak; the stale peak (a peak held) does not bring it back
    let shown = Setup::default();
    for unit in [Unit::Db, Unit::DbV] {
        for table in [false, true] {
            let cfg = Fft { unit, peaks: table, ..cfg };
            let peaks = table.then_some(scope_core::fft_peaks::ShownPeaks::EMPTY);
            let fft = |notice| FftShown {
                cfg: Some(cfg),
                peak: run_peak(100, 3000),
                table: peaks,
                notice,
                ..FftShown::default()
            };
            let [l0, l1] = [None, Some(Notice::NoFft)].map(|n| label_of(&shown, &fft(n)).unwrap());
            let (mut a, mut b, mut t) = (
                std::string::String::new(),
                std::string::String::new(),
                std::string::String::new(),
            );
            l0.query(&mut a, None).unwrap();
            l1.query(&mut b, None).unwrap();
            assert_eq!(a, b, "{unit:?} peaks {table}");
            l1.body_line(0, &mut t).unwrap();
            assert_eq!(t, "No FFT: press RUN/STOP");
            assert_eq!(fft_label::Block::fft(l1.body_len()), fft_label::Block::fft(1));
        }
    }
}

/// The label after a change of the setup alone: with the old text it names the scale of another
/// time base, or the level of another V/div.
#[test]
fn fft_texts_follow_the_shown_setup() {
    use scope_core::fft::{Fft, Unit};
    let cfg = Some(Fft { on: true, unit: Unit::DbV, ..Default::default() });
    let fft = FftShown { cfg, peak: run_peak(100, 3000), ..FftShown::default() };
    let base = Setup::default();
    let (mut range, mut tb) = (base, base);
    range.ch[0].range = if base.ch[0].range == 3 { 4 } else { 3 };
    tb.tb = if base.tb == Tb::Us50 { Tb::Us100 } else { Tb::Us50 };
    for (what, shown) in [("V/div", range), ("time base", tb)] {
        let mut kept = SpectrumTexts::default();
        kept.update(&base, [Probe::X1; 2], &fft);
        kept.update(&shown, [Probe::X1; 2], &fft);
        let [kept, new, old] = [&kept, fft_texts(&shown, &fft), fft_texts(&base, &fft)]
            .map(|t| render(|f| fft_label::draw(f, t.label())));
        let same = |a: &crate::Image, b: &crate::Image| {
            (0..crate::HEIGHT).all(|y| (0..crate::WIDTH).all(|x| a.get(x, y) == b.get(x, y)))
        };
        assert!(same(&kept, &new) && !same(&kept, &old), "{what}");
    }
}

#[test]
fn counter_shows_only_the_running_trigger_source() {
    let mut s = Setup { trig_source: ChannelId::Ch2, ..Setup::default() };
    let measured = |ch| screen::CounterShown { at_ms: 0, ch, milli_hz: Some(1_000_000) };
    assert_eq!(screen::counter_freq(&measured(ChannelId::Ch2), Some(&s)), Some(1_000_000));
    assert_eq!(
        screen::counter_freq(&measured(ChannelId::Ch1), Some(&s)),
        None,
        "the other channel's value"
    );
    assert_eq!(screen::counter_freq(&measured(ChannelId::Ch2), None), None, "nothing runs");
    s.trig_source = ChannelId::Ch1;
    assert_eq!(screen::counter_freq(&measured(ChannelId::Ch1), Some(&s)), Some(1_000_000));
}

/// The live input's ETS state: Off unless Acquisition = ETS; ETS chosen = filling until the
/// take-run reports (Screen::ets), then the take-run's state; a state change redraws (dirty, all
/// bands).
#[test]
fn live_input_ets_state() {
    use main_screen::PowerInput;
    use scope_core::hold::EtsState;
    let p = PowerInput { battery_bars: Some(3), external: false, low_battery_off: false };
    let mut m = crate::menu_harness::Menu::default();
    let s = Setup::default();
    assert_eq!(screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [0, 0]).ets, EtsState::Off);
    m.user.set(menu::Setting::Acquisition, scope_core::hold::ACQ_ETS);
    assert!(m.user.ets());
    assert_eq!(screen::live_input(&m, &m.user, (&s, 0, s.tb), RUN, p, [0, 0]).ets, EtsState::Fill);
    let o = own();
    let v = Screen { ets: EtsState::Fill, ..view(&o, Page::Scope, Overlay::None) };
    assert_eq!(
        screen::dirty(&drawn(&v), &drawn(&Screen { ets: EtsState::Lock, ..v.clone() })),
        ALL_BANDS
    );
}

/// the same counts in another unit redraw the DMM page (the change key holds each value's unit).
/// The display is held on 1.000 Ohm, so the reading on show is the same in both sessions: only the
/// statistics differ.
#[test]
fn dirty_dmm_stats_unit_change_alone_marks_the_dmm_page() {
    let after = |unit_bit: u8| {
        let frame = |b7: u8| [0xB2, 0x03, 0xE8, 0x10, 0x01, 0x20, b7];
        let mut o = own();
        o.dmm_ui.set_link(dmm::Link::Running);
        o.dmm_ui.stats_toggle();
        let _ = o.dmm_ui.frame(&frame(0x10)); // 1.000 Ohm (b7 bit 4), exp 3
        o.dmm_ui.set_hold(true);
        o.dmm_ui.stats_reset();
        let _ = o.dmm_ui.frame(&frame(unit_bit));
        drawn(&view(&o, Page::Dmm, Overlay::None))
    };
    let (ohm, kohm) = (after(0x10), after(0x11)); // b7 bit 0: kOhm, the same count and decimals
    assert_eq!(screen::dirty(&ohm, &after(0x10)), 0, "same values, same bands");
    assert_eq!(screen::dirty(&ohm, &kohm), crate::ALL_BANDS);
}

/// The measurements over a letter or a number of the cursors or of the FFT label: the FFT view with
/// the voltage lines at their default rows or the cursors on the spectrum and Show = All or Stats
/// (six types), menu open and closed. A level number at the left edge gives way. Types without a
/// place are counted at the right ("+N").
#[test]
fn measurements_in_the_fft_view_cover_no_text() {
    use scope_core::{fft::Fft, fft_peaks};
    for (cursor_type, peaks, both, open) in [1, 4]
        .into_iter()
        .flat_map(|c| [false, true].map(|p| (c, p)))
        .flat_map(|(c, p)| [false, true].map(|b| (c, p, b)))
        .flat_map(|(c, p, b)| [false, true].map(|o| (c, p, b, o)))
    {
        let mut o = own();
        o.shown.ch[1].on = true;
        if open {
            o.menu.key(menu::Key::Measure, 0);
        }
        o.menu.user.set(menu::Setting::CursorType, cursor_type);
        let next_ch2 = false;
        let source = if both {
            scope_core::fft::Source::Both { next_ch2 }
        } else {
            scope_core::fft::Source::Ch1
        };
        let cfg = Fft { on: true, peaks, source, ..Default::default() };
        let peak = run_peak(1000, 100);
        let fft = FftShown {
            cfg: Some(cfg),
            peak,
            lanes: [peak.map(|p| p.peak); 2],
            table: peaks.then_some(fft_peaks::ShownPeaks::EMPTY),
            ..FftShown::default()
        };
        // the picture, and the places of its texts
        let shot = |o: &Own| {
            let v =
                Screen { fft: fft_texts(&o.shown, &fft), ..view(o, Page::Scope, Overlay::None) };
            let block = fft_label::Block::shown(v.fft.label().block(), false);
            let bottom = screen::meas_bottom(v.menu);
            let places =
                main_screen::left_texts((v.user, v.shown), v.cursors, block, &v.refs, bottom);
            // the level numbers that give way to a text
            let given_way = (0..fft_label::LEFT_NUMBERS)
                .map(|i| v.fft.label().left_cell(i))
                .filter(|&cell| !places.leave(cell, bottom))
                .collect::<std::vec::Vec<_>>();
            (render(|f| screen::draw(f, &v, false)), places, given_way)
        };
        o.menu.user.set_measures(0x3F);
        o.menu.user.set_show(0);
        let (without, bare, _) = shot(&o);
        let shots = [2, 3].map(|show| {
            o.menu.user.set_show(show);
            (show, shot(&o))
        });
        let bottom = screen::meas_bottom(&o.menu.menu);
        let c = &o.cursors;
        let on_line = |x: usize, y: usize| {
            if cursor_type == 1 {
                c.rows.contains(&(y as i32))
            } else {
                c.cols.contains(&(x as i32))
            }
        };
        // the box of the FFT cursors moves to the left where it would cost a line of measurements
        let kind = cursor::Kind::from_menu(&o.menu.user);
        let scale = screen::cursor_scale(&o.menu.user, &o.shown, o.shown.tb);
        let area =
            |p: &main_screen::LeftTexts| cursor::readout_area(c, kind, &scale, p.readout).unwrap();
        for (show, (with, places, given_way)) in shots {
            let lines = places.measure_lines;
            let at = std::format!(
                "cursors {cursor_type} peaks {peaks} both {both} menu open {open} Show {show}"
            );
            // the tags of Stats: over the names, in the first line
            let tags = measure_view::rows_lines(bottom, lines).0 as usize;
            assert!(area(&places).y1 < tags as i32, "{at}: measurements over the box");
            let moved = places.readout != bare.readout;
            let (mut shown, mut mark) = (false, false);
            for (x, y) in (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (x, y))) {
                if with.get(x, y) != without.get(x, y) {
                    shown = true;
                    mark |= if show == 2 {
                        x < 107 && (tags..tags + 12).contains(&y) && with.get(x, y) == carbon::CH1
                    } else {
                        x > 290 && (bottom - 11..=bottom).contains(&(y as i32))
                    };
                    assert!(
                        without.get(x, y) == Code::KEY
                            || on_line(x, y)
                            || given_way.iter().any(|cell| cell.contains(x as i32, y as i32))
                            || (moved && area(&bare).contains(x as i32, y as i32)),
                        "{at}: text at {x},{y} covered"
                    );
                }
            }
            assert!(shown);
            assert_eq!(mark, show == 2 && lines < measure_view::STATS_LINES, "{at}: +N");
        }
    }
}

// ---- the X-Y figure: CH1 to the right (screen column 161 + CH1 position), CH2 up ----

/// The X-Y screen with CH1 at `pos` px and 2 V/div, CH2 at -10 px and 500 mV/div, trigger CH1 at
/// `level` px, and Cursor `kind` (`Setting::CursorType`).
fn xy_own(pos: i32, level: i32, kind: u8) -> Own {
    let mut o = own();
    o.shown.xy = true;
    (o.shown.ch[0].pos, o.shown.ch[0].range) = (pos, 10);
    (o.shown.ch[1].pos, o.shown.ch[1].range) = (-10, 8);
    o.shown.trig_source = scope_core::channel::ChannelId::Ch1;
    o.shown.trig_level_px = level;
    o.menu.set(menu::Setting::CursorType, kind);
    o
}

fn xy_picture(o: &Own) -> std::boxed::Box<crate::Image> {
    let v = view(o, Page::Scope, Overlay::None);
    crate::tests::image(|b| screen::draw(b, &v, false))
}

/// The columns of row `y` in the colour `code`.
fn columns_of(img: &crate::Image, y: i32, code: Code) -> std::vec::Vec<i32> {
    (0..crate::WIDTH as i32).filter(|&x| img.get(x as usize, y as usize) == code).collect()
}

/// A marker at the row of CH1 (time view) would tell a wrong zero of the figure.
#[test]
fn xy_markers_of_ch1_point_at_their_columns() {
    let pointers = crate::main_chrome::XY_MARKER_ROWS.1;
    let trigger = crate::palette::carbon::ORANGE;
    let img = xy_picture(&xy_own(30, -50, 0));
    assert_eq!(columns_of(&img, pointers, carbon::CH1), [190, 191, 192]);
    assert_eq!(columns_of(&img, pointers, trigger), [140, 141, 142]);
    // no marker of CH1 at the left edge, none of the trigger at the right edge
    for y in cursor::ROW_MIN..=cursor::ROW_MAX {
        assert_ne!(img.get(0, y as usize), carbon::CH1, "row {y}");
        assert_ne!(img.get(319, y as usize), trigger, "row {y}");
    }
    assert_eq!(img.get(0, 119 + 10), carbon::CH2, "CH2 stays at its row");
    // the level on the zero: the tabs side by side, both to be seen
    let img = xy_picture(&xy_own(30, 0, 0));
    assert_eq!(columns_of(&img, cursor::ROW_MIN, carbon::CH1).len(), 9);
    assert_eq!(columns_of(&img, cursor::ROW_MIN, trigger).len(), 9);
}

/// Two rows of CH2 read with the V/div of CH1 would be a wrong voltage.
#[test]
fn xy_cursors_of_ch1_are_columns_and_read_ch1() {
    let mut o = xy_own(30, -50, 1);
    // the level of row 94 is 25 px above the centre: column 161 + 25; row 189: 70 below
    o.cursors.rows = [94, 189];
    let img = xy_picture(&o);
    for y in [152, 153] {
        assert_eq!(columns_of(&img, y, carbon::CH1), [91, 186], "row {y}");
    }
    let kind = cursor::Kind::on_picture(&o.menu.user, &o.shown);
    let probe = i64::from(o.menu.user.probe(scope_core::channel::ChannelId::Ch1).factor());
    let volts = |range: u8| {
        let mut s = o.shown;
        s.ch[0].range = range;
        let v = o.cursors.values(kind, &screen::cursor_scale(&o.menu.user, &s, s.tb)).unwrap();
        // -5 px and -100 px from CH1 = 0 at column 191
        let div = i64::from(scope_core::fe::VDIV_UV[range as usize]) * probe;
        assert_eq!(v, [-5 * div / 25, -100 * div / 25], "range {range}");
        v
    };
    assert_ne!(volts(10), volts(8));
}

/// Seconds over an axis in volts would be a wrong reading.
#[test]
fn xy_has_no_time_cursors() {
    let (time, none) = (xy_own(30, -50, 3), xy_own(30, -50, 0));
    assert!(xy_picture(&time).as_bytes() == xy_picture(&none).as_bytes());
}

/// The AC trigger level follows the mean of CH1: a marker left behind would show an old level.
#[test]
fn xy_trigger_mean_redraws_the_marker_at_the_top_edge() {
    let mut o = xy_own(0, 0, 0);
    o.menu.set(menu::Setting::TriggerCoupling, 1);
    let v = view(&o, Page::Scope, Overlay::None);
    let a = Screen { trig_means: [-40; 2], ..v.clone() };
    let b = Screen { trig_means: [60; 2], ..v.clone() };
    let (dirty, differ) = assert_dirty_covers("mean in X-Y", &a, false, &b, false);
    assert_ne!(differ, 0);
    assert_ne!(dirty, ALL_BANDS);
}
