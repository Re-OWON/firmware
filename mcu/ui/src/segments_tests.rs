//! HOR page 3 "Segments" / "Segment" items and the "Seg k/N" / "k/N +t" readout (menu + readouts).

extern crate std;
use crate::menu::*;
use crate::menu_harness::{Menu, bar_view};
use crate::{Code, carbon, readouts};
use fpgamap::acquire::SegmentView;

/// (count, held, finished, k, ts) with the capacity 16
fn sg(count: u8, held: bool, finished: u8, k: u8, ts_clocks: u64) -> SegShown {
    SegShown { count, max: 16, held, finished, k, ts_clocks }
}

fn page3() -> Menu {
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    m.key(Key::F4, 0);
    m.key(Key::F4, 0);
    assert_eq!(m.current().unwrap().1, 2, "HOR page 3/3");
    m
}

#[test]
fn segments_item_cycles_the_choice_and_shows_it_clamped_to_the_capacity() {
    let mut m = page3();
    let saved = m.values();
    assert_eq!(m.user.seg_choice(), 0, "Off at power-on");
    // capacity 16
    m.menu.set_inputs(m.menu.inputs().with_segments(SegShown {
        count: 1,
        max: 16,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    for want in [1u8, 2, 3, 4, 0] {
        assert_eq!(m.key(Key::F1, 0), Event::Do(Act::Segments));
        assert_eq!(m.user.seg_choice(), want);
    }
    // capacity 4 (8K DUAL): a choice of 16 shows as 4 (clamp) and the next press goes on from the
    // shown option
    m.user.set_seg_choice(4);
    m.menu.set_inputs(m.menu.inputs().with_segments(SegShown {
        count: 4,
        max: 4,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    assert_eq!(m.key(Key::F1, 0), Event::Do(Act::Segments));
    assert_eq!(m.user.seg_choice(), 0, "from the shown 4 (the largest) to Off");
    m.key(Key::F1, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.user.seg_choice(), 2, "Off, 2, 4");
    m.key(Key::F1, 0);
    assert_eq!(m.user.seg_choice(), 0);
    // deep / roll / 64K: capacity 1, a press stays Off
    m.menu.set_inputs(m.menu.inputs().with_segments(SegShown {
        count: 1,
        max: 1,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    m.key(Key::F1, 0);
    assert_eq!(m.user.seg_choice(), 0);
    assert_eq!(m.values(), saved, "runtime only: not in the saved record");
}

#[test]
fn segment_item_presses_only_while_held() {
    let mut m = page3();
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(4, false, 2, 0, 0)));
    assert_eq!(m.key(Key::F2, 0), Event::Redraw, "filling: no selection");
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(1, true, 1, 0, 0)));
    assert_eq!(m.key(Key::F2, 0), Event::Redraw, "held with one segment: nothing to select");
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(4, true, 4, 1, 0)));
    assert_eq!(m.key(Key::F2, 0), Event::Do(Act::SegmentNext), "held: the fw selects the next");
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(8, true, 1, 0, 0)));
    assert_eq!(m.key(Key::F2, 0), Event::Redraw, "one finished segment: nothing to select");
}

#[test]
fn segment_inputs_report_change_and_round_trips() {
    let mut m = Menu::new();
    assert_eq!(
        m.menu.segments(),
        SegShown { count: 1, max: 1, held: false, finished: 0, k: 0, ts_clocks: 0 }
    );
    assert!(m.menu.set_inputs_changed(m.menu.inputs().with_segments(sg(
        16,
        true,
        16,
        15,
        0xAB_CDEF_0123
    ))));
    assert!(!m.menu.set_inputs_changed(m.menu.inputs().with_segments(sg(
        16,
        true,
        16,
        15,
        0xAB_CDEF_0123
    ))));
    assert_eq!(
        m.menu.segments(),
        SegShown { count: 16, max: 16, held: true, finished: 16, k: 15, ts_clocks: 0xAB_CDEF_0123 }
    );
}

/// The menu bar of page 3 + the main screen + the readout, as screen::draw composes them.
fn render(m: &Menu) -> std::boxed::Box<crate::Image> {
    crate::tests::image(|b| {
        crate::main_screen::draw(b, &crate::main_screen::REFERENCE_VIEW);
        readouts::draw_seg(b, m.menu.segments(), crate::band_work::Direct);
        crate::menu::draw(b, &bar_view(m));
    })
}

fn ink_in(img: &crate::Image, rows: (i32, i32), code: Code) -> usize {
    let mut n = 0;
    for y in rows.0..=rows.1 {
        for x in 150..crate::WIDTH {
            n += usize::from(img.get(x, y as usize) == code);
        }
    }
    n
}

/// Both states render (filling: "Seg 3/8", held: "2/8 +1.000ms" and the Segment item "2/8");
/// HDS_RENDER_DIR set = the PPMs for a look at the PNGs are written.
#[test]
fn filling_and_held_render() {
    let mut m = page3();
    m.user.set_seg_choice(3);
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(8, false, 2, 0, 0)));
    let filling = render(&m);
    assert!(ink_in(&filling, readouts::SEG_ROWS, carbon::GREEN) > 20, "Seg 3/8 drawn");
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(8, true, 8, 1, 125_000)));
    let held = render(&m);
    assert!(ink_in(&held, readouts::SEG_ROWS, carbon::GREEN) > 40, "k/N +t drawn");
    assert!(filling.as_bytes() != held.as_bytes());
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(1, false, 0, 0, 0)));
    let off = render(&m);
    assert_eq!(ink_in(&off, readouts::SEG_ROWS, carbon::GREEN), 0, "no segments, no readout");
    if let Ok(dir) = std::env::var("HDS_RENDER_DIR") {
        crate::tests::write_ppm(&filling, &std::format!("{dir}/seg_filling.ppm"));
        crate::tests::write_ppm(&held, &std::format!("{dir}/seg_held.ppm"));
    }
}

/// Menu and readout changes redraw the whole screen (drawn_change).
#[test]
fn segment_state_change_redraws() {
    let mut m = Menu::new();
    let old = m.menu.clone();
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(4, false, 1, 0, 0)));
    assert_eq!(m.menu.drawn_change(&old), MenuChange::All);
    let again = m.menu.clone();
    assert_eq!(m.menu.drawn_change(&again), MenuChange::Same);
}

/// The choice shares `panel_bits` with the Show panel: neither disturbs another.
#[test]
fn seg_choice_shares_its_byte_without_side_effects() {
    let mut u = crate::menu::UserSettings::new();
    u.set_show(3);
    u.set_seg_choice(4);
    assert_eq!((u.show(), u.seg_choice()), (3, 4));
    u.set_show(2);
    assert_eq!((u.show(), u.seg_choice()), (2, 4));
    u.set_seg_choice(2);
    u.set_seg_choice(9);
    assert_eq!(u.seg_choice(), 4, "clamped (from 2, so a refused 9 is seen)");
}

/// The packed segment state (7 bytes) keeps every field at its limits: 16 finished, k 15, a 40-bit
/// time, held.
#[test]
fn segment_state_round_trips_at_the_field_limits() {
    let mut m = crate::menu::Menu::new();
    let all = sg(16, true, 16, 15, 0xFF_FFFF_FFFF);
    assert!(m.set_inputs_changed(m.inputs().with_segments(all)));
    assert_eq!(m.segments(), all);
    assert!(!m.set_inputs_changed(m.inputs().with_segments(all)), "the same state is no change");
    let filling =
        SegShown { count: 8, max: 16, held: false, finished: 7, k: 0, ts_clocks: 0x12_3456_789A };
    assert!(m.set_inputs_changed(m.inputs().with_segments(filling)));
    assert_eq!(m.segments(), filling);
    // clamps: k and finished to the count, the count to the capacity, the time to 40 bits
    m.set_inputs(m.inputs().with_segments(SegShown {
        count: 16,
        max: 4,
        held: true,
        finished: 9,
        k: 7,
        ts_clocks: 1 << 40 | 5,
    }));
    assert_eq!(
        m.segments(),
        SegShown { count: 4, max: 4, held: true, finished: 4, k: 3, ts_clocks: 5 }
    );
    m.set_inputs(m.inputs().with_segments(sg(1, false, 0, 0, 0)));
    assert_eq!(m.segments(), sg(1, false, 0, 0, 0));
}

/// The segment count / capacity math of fw seg_sync (`menu::seg_plan`): not segmented (no work
/// unless page 3 shows or a count is shown), segmented (count, started only while running), HOR
/// page 3 (the capacity at the largest choice).
#[test]
fn seg_plan_counts_and_capacity() {
    use crate::menu::{SegPlan, seg_plan};
    use scope_core::setup::Setup;
    let off = Setup { seg_lp: scope_core::setup::SegLp::OFF, ..Setup::default() };
    let on = Setup { seg_lp: scope_core::setup::SegLp::of_segments(2), ..Setup::default() };
    // not segmented, page 3 not shown, nothing shown before: no work
    let m = Menu::new();
    assert_eq!(seg_plan(&m.menu, &off, None), None);
    assert_eq!(seg_plan(&m.menu, &off, Some(off)), None);
    // not segmented after a shown count: back to 1, the last capacity stays
    let mut m = Menu::new();
    m.menu.set_inputs(m.menu.inputs().with_segments(sg(4, false, 0, 0, 0)));
    assert_eq!(
        seg_plan(&m.menu, &off, Some(off)),
        Some(SegPlan { count: 1, started: false, max: 16 })
    );
    // segmented: the user setup (not started), the running one (started); capacity = last max, at
    // least the count
    let m = Menu::new();
    assert_eq!(seg_plan(&m.menu, &on, None), Some(SegPlan { count: 4, started: false, max: 4 }));
    assert_eq!(
        seg_plan(&m.menu, &off, Some(on)),
        Some(SegPlan { count: 4, started: true, max: 4 })
    );
    // HOR page 3: the user setup at the largest choice (8 at the default setup), also with nothing
    // segmented
    let m = page3();
    assert_eq!(seg_plan(&m.menu, &off, None), Some(SegPlan { count: 1, started: false, max: 8 }));
    assert_eq!(seg_plan(&m.menu, &on, Some(on)), Some(SegPlan { count: 4, started: true, max: 8 }));
    // page 3, running 4-segment record, deeper user Setup (capacity 1): the capacity stays at least
    // the shown count (the doc of SegPlan::max)
    let deep = Setup { depth: scope_core::acq::Depth::K32, ..on };
    let plan = seg_plan(&m.menu, &deep, Some(on)).unwrap();
    assert_eq!((plan.count, plan.max >= plan.count), (4, true), "{plan:?}");
    // the shown state: held only for a started record, the FPGA rows as read
    let p = SegPlan { count: 4, started: true, max: 16 };
    assert_eq!(
        p.shown(true, SegmentView { count: 4, index: 2, time_clocks: 99 }),
        SegShown { count: 4, max: 16, held: true, finished: 4, k: 2, ts_clocks: 99 }
    );
    assert!(!SegPlan { started: false, ..p }.shown(true, SegmentView::default()).held);
}
