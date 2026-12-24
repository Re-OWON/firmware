//! `SETUP2?` / `SETUP3?` records with a value of its own in every field, read back into the state
//! `--scope` draws. The console crate's test `setup_records_with_distinct_values` writes the same
//! bytes.
use crate::raw_record::text_of_record;
use crate::{ScopeState, setup_of_reply};
use ui::menu::{Setting, UpgradeState};

const SETUP: &str = "SETUP tb 10 running false sweep Auto trig 2 lv 0 ch1 on r10 p0 ch2 on r10 p0 ";
const SETUP2: &str = "%SETUP2 7ff 2 1 3 4 155 10f0900 100501 1110701 120600 3 9 1 0 1 4 1 1 0 1 2 0 1 25 1004 4d2 -39 1 a -3 2bc -63 1 2a05f200 1\r\n";
const SETUP3: &str = "%SETUP3 5 12345 7 product 9 Saved \"x\" 8 Run\\ning 7f 4 1 2 0 ff 3 fde8 1 1 8 10 1 5 2 1e240 2 1234 7 9 64 3 0 51 55 3 1235 6 1 2 b 4\r\n";

fn state_of(records: &[&str]) -> ScopeState {
    let text: Vec<String> = records.iter().map(|r| text_of_record(r).unwrap()).collect();
    setup_of_reply(&format!("{SETUP}{}", text.join(" "))).unwrap()
}

#[test]
fn every_word_of_setup2_reaches_its_field() {
    use fpgamap::fft::{Source, Window};
    let s = state_of(&[SETUP2]);
    let f = s.fft.unwrap();
    assert_eq!((f.source, f.window as u16), (Source::Ch1.with_option(2), Window::Hann as u16));
    assert_eq!((f.size as u16, f.zoom, f.start_bin), (3, 4, 0x155));
    let refs = s.refs.info.map(|i| i.map(|i| [i.source, i.range, i.tb, i.probe]));
    assert_eq!(refs, [[0, 9, 15, 1], [1, 5, 16, 0], [1, 7, 17, 1], [0, 6, 18, 0]].map(Some));
    assert_eq!(s.refs.missing, Some((3, ui::refs::Missing::BadFile)));
    assert!(s.mask);
    assert_eq!([s.user.invert(0), s.user.invert(1)].map(u8::from), [0, 1]);
    assert_eq!((s.user.hold(), s.user.get(Setting::Refresh)), (4, 1));
    assert_eq!(s.held, ["menu", "seg", "image", "note"]);
    assert_eq!(s.mask_counts, Some((37, 4100)));
    assert_eq!(s.fft_peak, Some(((1234, -57), true)));
    assert_eq!(s.fft_lanes, [Some((10, -3)), Some((700, -99))]);
    assert_eq!(s.counter, (1, Some(0x1_2a05_f200)));
}

#[test]
fn every_word_of_setup3_reaches_its_field() {
    let u = state_of(&[SETUP2, SETUP3]).ui3.unwrap();
    assert_eq!((u.path, u.on_ms), ([4, 1, 2, 0, 255, 3], 0x1_0000_fde8));
    assert_eq!(u.upgrade, UpgradeState::Armed);
    let g = u.seg;
    assert_eq!((g.count, g.max, g.held, g.finished, g.k), (8, 16, true, 5, 2));
    assert_eq!(g.ts_clocks, 0x2_0001_e240);
    let about = ("12345".into(), "product".into(), 0x1234, Some((7, 9)), 0x3_0000_0064);
    assert_eq!(u.about, Some(about));
    let i = u.image.unwrap();
    assert_eq!((i.missing, i.ready, i.id, i.map_rev), (false, 0x51, 0x55, 3));
    assert_eq!((i.expect, i.kind), ((0x1235, 6), Some(4)));
    assert_eq!(u.note, Some((true, "Saved \"x\"".into())));
    assert_eq!(u.armed, Some(2));
    assert_eq!(u.item_note, Some((ui::menu::Act::from_code(11).unwrap(), "Run\\ning".into())));
}
