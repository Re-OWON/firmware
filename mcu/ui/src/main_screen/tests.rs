//! Host tests of the main screen's texts, markers and power symbol (ui/src/main_screen.rs and the
//! modules below ui/src/main_screen/).
use super::power::{BAR_ADD_MV, BAR_MV};
use super::*;
use crate::quantity::timebase_text;

/// The '!' in the battery icon below the 3.5 V level (`BAR_MV[0]`), and its priority below the
/// power-off note.
mod low_battery_warn_tests {
    extern crate std;
    use super::*;
    use crate::tests::image;
    use crate::{HEIGHT, WIDTH, carbon};
    use std::vec::Vec;

    /// Battery body interior: inside the white outline and the bars' margin (cols 297..=312, rows
    /// 6..=13).
    const BODY: Area = Area { x0: 297, x1: 312, y0: 6, y1: 13 };

    fn live_through(text: &mut LiveText, power: PowerInput) -> MainView<'_> {
        let ch = LiveChannel {
            on: true,
            coupling: Coupling::Dc,
            vdiv_uv: 1_000_000,
            amp: false,
            pos_px: 0,
        };
        let inp = LiveInput {
            acq_mode: scope_core::setup::AcqMode::Sample,
            acq_lp: false,
            ets: scope_core::hold::EtsState::Off,
            running: true,
            status: Status::Auto,
            roll: false,
            tb_label: "1.0ms",
            ch: [ch, ch],
            rate_milli_sps: 250_000_000,
            trig_source: ChannelId::Ch1,
            rising: true,
            trig_level_px: 0,
            trig_ac: false,
            trig_mean_px: 0,
            focus: scope_core::focus::Focus::Channel(scope_core::channel::ChannelId::Ch1),
            h_pos_ps: 0,
            tb_ps: 1_000_000_000,
            record: crate::main_screen::RecordWindow {
                samples: 4000,
                first: 499,
                shown: 3000,
                trig: 2000,
            },
            power,
        };
        live(&inp, text, TextBlocks::ALL)
    }

    /// The shown power state of a cell voltage (first reading: the plain thresholds).
    fn on_battery(mv: Option<u32>) -> PowerInput {
        let bars = mv.map(|mv| battery_bars_next(None, mv));
        PowerInput { battery_bars: bars, external: false, low_battery_off: false }
    }

    /// Pixels of the battery body interior that are red.
    fn red_in_body(v: &MainView) -> Vec<(i32, i32)> {
        let img = image(|b| draw(b, v));
        let mut red = Vec::new();
        for y in BODY.y0..=BODY.y1 {
            for x in BODY.x0..=BODY.x1 {
                if img.get(x as usize, y as usize) == carbon::RED {
                    red.push((x, y));
                }
            }
        }
        red
    }

    /// Every pixel that differs between two renders of the main screen.
    fn differing_pixels(a: &MainView, b: &MainView) -> Vec<(usize, usize)> {
        let (ia, ib) = (image(|f| draw(f, a)), image(|f| draw(f, b)));
        let mut diff = Vec::new();
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                if ia.get(x, y) != ib.get(x, y) {
                    diff.push((x, y));
                }
            }
        }
        diff
    }

    #[test]
    fn warning_shows_below_the_level_on_battery_only() {
        let mut text = LiveText::new();
        for (power, warn) in [
            (on_battery(Some(BAR_MV[0] - 1)), true),
            (on_battery(Some(3499)), true),
            (on_battery(Some(3500)), false),
            (on_battery(Some(3800)), false),
            (PowerInput { external: true, ..on_battery(Some(3499)) }, false),
            (on_battery(None), false),
        ] {
            let v = live_through(&mut text, power);
            assert_eq!(v.power.low_battery_warn, warn, "{power:?}");
            // the rendered body carries the red '!' exactly when the warning shows (the single red
            // bar of the 3.50 V reading sits left of the mark's columns)
            let red_mark: Vec<(i32, i32)> =
                red_in_body(&v).into_iter().filter(|&(x, _)| x >= 304).collect();
            assert_eq!(
                !red_mark.is_empty(),
                warn,
                "{power:?}: red pixels right of the first bar {red_mark:?}"
            );
        }
    }

    /// Without a reading the symbol is not the one of an empty battery, also on external power,
    /// where no warning mark tells them apart.
    #[test]
    fn no_battery_reading_is_not_shown_as_an_empty_battery() {
        for external in [false, true] {
            let symbol = |battery_mv| {
                let mut text = LiveText::new();
                let power = PowerInput { external, ..on_battery(battery_mv) };
                let v = live_through(&mut text, power);
                crate::tests::image(|f| draw(f, &v))
            };
            let (none, empty) = (symbol(None), symbol(Some(3400)));
            let body = (296, 9); // left side of the battery body
            assert_ne!(none.get(body.0, body.1), empty.get(body.0, body.1), "external {external}");
        }
    }

    #[test]
    fn warning_mark_is_a_red_exclamation_inside_the_body() {
        let mut text = LiveText::new();
        let v = live_through(&mut text, on_battery(Some(3499)));
        assert_eq!(v.power.battery_bars, Some(0));
        let quiet = MainView { power: PowerShown { low_battery_warn: false, ..v.power }, ..v };
        // a 2 px wide stroke (rows 7..=10), a gap row 11 and a dot (row 12)
        let mark: Vec<(usize, usize)> =
            [7, 8, 9, 10, 12].iter().flat_map(|&y| [(304, y), (305, y)]).collect();
        assert_eq!(differing_pixels(&v, &quiet), mark);
        assert_eq!(
            red_in_body(&v),
            mark.iter().map(|&(x, y)| (x as i32, y as i32)).collect::<Vec<_>>()
        );
        let img = image(|f| draw(f, &v));
        assert_ne!(img.get(304, 11), carbon::RED);
    }

    #[test]
    fn low_battery_off_keeps_priority_and_stays_filled_red() {
        let mut text = LiveText::new();
        let off_power = PowerInput { low_battery_off: true, ..on_battery(Some(3300)) };
        let off = live_through(&mut text, off_power);
        assert!(
            off.power.low_battery_off && off.power.low_battery_warn,
            "both apply at 3300 mV on battery"
        );
        let whole_body: Vec<(i32, i32)> =
            (BODY.y0..=BODY.y1).flat_map(|y| (BODY.x0..=BODY.x1).map(move |x| (x, y))).collect();
        assert_eq!(red_in_body(&off), whole_body, "the power-off note fills the whole body red");
        // with the warning off, the render is the same: the note wins, the '!' adds nothing
        let note_only =
            MainView { power: PowerShown { low_battery_warn: false, ..off.power }, ..off };
        assert_eq!(differing_pixels(&off, &note_only), Vec::<(usize, usize)>::new());
        // the warning alone (no note) is a different, smaller picture
        let warn_only =
            MainView { power: PowerShown { low_battery_off: false, ..off.power }, ..off };
        assert_ne!(red_in_body(&warn_only), whole_body);
    }

    #[test]
    fn warning_mark_never_overlaps_a_bar() {
        // the '!' only shows where no bar is drawn (0 bars), and the fw top-bar redraw key (bars,
        // external, note) changes exactly when the warning does; below the first threshold no bar
        // is shown, whatever the previous pass showed
        let mut seen = [false; 5];
        for mv in 0..=5000 {
            for prev in [None, Some(0), Some(1), Some(2), Some(3), Some(4)] {
                let bars = battery_bars_next(prev, mv);
                if mv < BAR_MV[0] {
                    assert_eq!(bars, 0, "{mv} mV, shown {prev:?}");
                }
                assert_eq!(
                    PowerShown::of(PowerInput { battery_bars: Some(bars), ..on_battery(None) })
                        .low_battery_warn,
                    bars == 0
                );
                seen[usize::from(bars)] = true;
            }
        }
        // Pixels: every bar count the sweep reaches is drawn; the '!' (the red 2 px stroke and dot)
        // is in the picture of 0 bars only, never in one with a bar.
        assert_eq!(seen, [true; 5], "the sweep reaches every bar count");
        let mark: Vec<(i32, i32)> =
            [7, 8, 9, 10, 12].iter().flat_map(|&y| [(304, y), (305, y)]).collect();
        for bars in 0..=4u8 {
            let mut text = LiveText::new();
            let power = PowerInput { battery_bars: Some(bars), ..on_battery(None) };
            let v = live_through(&mut text, power);
            assert_eq!(v.power.low_battery_warn, bars == 0);
            let red = red_in_body(&v);
            let on_mark: Vec<_> = red.iter().filter(|p| mark.contains(p)).copied().collect();
            if bars == 0 {
                assert_eq!(red, mark, "0 bars: the mark and nothing else is red");
            } else {
                // a bar may be red (the first one), but none of its pixels is a mark pixel and the
                // mark is not drawn
                assert!(on_mark.is_empty(), "{bars} bars: red on the mark's pixels {on_mark:?}");
                let forced =
                    MainView { power: PowerShown { low_battery_warn: true, ..v.power }, ..v };
                let covered = differing_pixels(&v, &forced);
                assert!(
                    !covered.is_empty(),
                    "{bars} bars: a forced mark would paint over the bars"
                );
            }
        }
        // the hysteresis: from 0 bars a bar comes at BAR_MV[0] + BAR_ADD_MV, so the mark stays up
        // to there
        assert_eq!(battery_bars_next(Some(0), BAR_MV[0] + BAR_ADD_MV - 1), 0);
        assert_eq!(battery_bars_next(Some(0), BAR_MV[0] + BAR_ADD_MV), 1);
        assert_eq!(
            battery_bars_next(Some(1), BAR_MV[0]),
            1,
            "a shown bar stays down to its threshold"
        );
    }
}

/// `trig_time_col` and the live texts equal the 128-bit versions (the `eng` strings: numfmt_tests
/// goldens).
mod eng_tests {
    use super::*;
    extern crate std;

    /// The old marker column computation, i128 (as `live` had it inline).
    fn old_trig_time_col(h_pos_ps: i64, tb_ps: u64) -> i32 {
        let tb = i128::from(tb_ps.max(1));
        let h = i128::from(h_pos_ps) * i128::from(crate::cursor::PX_PER_DIV);
        let h_px = if h >= 0 { (h + tb / 2) / tb } else { -((-h + tb / 2) / tb) };
        (crate::cursor::TRIG_COL + h_px.clamp(-1000, 1000) as i32)
            .clamp(crate::cursor::COL_MIN + 4, crate::cursor::COL_MAX - 4)
    }

    #[test]
    fn trig_time_col_equals_the_i128_version() {
        let tbs = [
            0u64,
            1,
            2,
            3,
            7,
            1000,
            2_000_000,
            500_000_000,
            1_000_000_000_000_000,
            u64::MAX / 25,
            u64::MAX / 2,
            u64::MAX,
        ];
        let mut hs = crate::cursor::tests::edge_values();
        hs.extend([123_456_789, -123_456_789, 12_500_000, -12_500_000, 1_000_000_000_000]);
        for &tb in &tbs {
            for &h in &hs {
                assert_eq!(trig_time_col(h, tb), old_trig_time_col(h, tb), "h {h} tb {tb}");
            }
            // half-pixel rounding ties either side: h = k * tb / 50 +- 1
            for k in -60i64..=60 {
                let h = (i128::from(k) * i128::from(tb.max(1)) / 50) as i64;
                for dh in [-1, 0, 1] {
                    assert_eq!(
                        trig_time_col(h.saturating_add(dh), tb),
                        old_trig_time_col(h.saturating_add(dh), tb),
                        "h {h}+{dh} tb {tb}"
                    );
                }
            }
        }
    }
}

/// The reference shot's formatted texts follow the look.
mod reference_view_tests {
    use super::*;

    #[test]
    fn reference_texts_follow_the_look() {
        let mut text = LiveText::new();
        let v = reference_view(&mut text);
        let texts = (v.trig_delay, v.sample_rate);
        let quantities =
            [v.trig_level, v.ch[0].scale, v.ch[1].scale, v.timebase].map(|q| (q.number, q.unit));
        let mut tb = crate::text::Text24::new();
        timebase_text(&mut tb, "500us").unwrap();
        // No gap, micro = U+03BC (the reference timebase "1.0ms" holds no micro)
        assert_eq!(texts, ("0.000s", "250kSa/s"));
        assert_eq!(quantities, [("0.00", "V"), ("1.00", "V"), ("1.00", "V"), ("1.0", "ms")]);
        assert_eq!(tb.as_str(), "500μs");
    }
}

mod record_len_tests {
    extern crate std;
    fn t(len: u32) -> std::string::String {
        let mut s = std::string::String::new();
        super::record_len(&mut s, len).unwrap();
        s
    }

    #[test]
    fn binary_depths_match_the_length_menu() {
        // Depth label: the screen once showed "65k" next to 250MSa/s at 64K
        assert_eq!(t(4096), "4K");
        // the 8192 of the console depth is not the menu's "8K" (8000)
        assert_eq!(t(8192), "8192");
        assert_eq!(t(32768), "32K");
        assert_eq!(t(65536), "64K");
        assert_eq!(t(8000), "8K");
        assert_eq!(t(600), "600");
    }
}
