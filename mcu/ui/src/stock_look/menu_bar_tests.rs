//! Menu-bar tests that pin stock-look pixels (soft-key box geometry, frame CRCs): stock build only
//! (ui-port-b rule: file-gated to `ui-stock`; cut unchanged from menu_tests.rs). The fresh bar's twins live in
//! fresh_look/menu_bar_tests.rs.

extern crate std;
use crate::menu::*;
use crate::menu_harness::{bar_view, Menu};
use crate::menu_tests::{bar, open_upgrade_page};
use crate::softkeys::{box_cols, MENU_Y0};
use crate::{stock, Code};

#[test]
fn bar_geometry_and_highlight() {
    let mut m = Menu::new();
    let f = crate::tests::image(|b| draw(b, &bar_view(&m)));
    assert!((0..320).all(|x| f.get(x as usize, 239) == Code::KEY), "closed menu draws nothing");
    m.key(Key::Ch1, 0);
    let f = crate::tests::image(|b| draw(b, &bar_view(&m)));
    for slot in 0..4 {
        let (x0, x1) = box_cols(slot);
        assert_eq!(f.get(x0 as usize, 238), stock::BACKGROUND, "box {} left edge", slot);
        assert_eq!(f.get(x1 as usize, 238), stock::BACKGROUND, "box {} right edge", slot);
        assert_eq!(f.get(x0 as usize, 210), Code::BLACK, "box {} rounded corner", slot);
        assert_eq!(f.get(x0 as usize + 1, 210), stock::BACKGROUND);
        assert_eq!(f.get(x1 as usize + 1, 230), Code::BLACK, "gap after box {}", slot);
        let hl = (x0..=x1).filter(|&x| f.get(x as usize, 224) == stock::LIGHT_GREY).count();
        assert!(hl > 6 || slot == 3, "box {}: value highlight", slot); // CH1 F4 = Next
    }
    assert!((0..320).all(|x| f.get(x as usize, MENU_Y0 as usize) == Code::BLACK), "bar top row");
    assert_eq!(f.get(160, MENU_Y0 as usize - 1), Code::KEY, "nothing above the bar");
}

/// Upgrade-review "Again?" > note > state; Idle = the plain centred title; the other states differ in box 2 only.
#[test]
fn upgrade_box_shows_state() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let idle = bar(&m);
    assert_eq!(crate::tests::frame_crc(idle.as_bytes()), 0x29A4_9B0D, "Idle = the plain page (same as the golden idle)");
    m.set_upgrade(UpgradeState::Armed);
    let armed = bar(&m);
    m.set_upgrade(UpgradeState::Error);
    let error = bar(&m);
    m.key(Key::F3, 100); // prompt over the Error state
    let again = bar(&m);
    m.key(Key::Return, 200); // cancel the prompt
    m.set_note(Act::Upgrade, "Low bat");
    let noted = bar(&m);
    m.set_upgrade(UpgradeState::Idle);
    assert_eq!(bar(&m).as_bytes(), noted.as_bytes(), "a note wins over the state");
    let (x0, x1) = box_cols(2);
    let in_box2 = |x: usize, y: usize| (x0 as usize..=x1 as usize).contains(&x) && y >= MENU_Y0 as usize;
    let images = [("idle", &idle), ("armed", &armed), ("error", &error), ("again", &again), ("note", &noted)];
    for (i, (na, a)) in images.iter().enumerate() {
        for (nb, b) in &images[i + 1..] {
            let mut differ = false;
            for y in 0..crate::HEIGHT {
                for x in 0..crate::WIDTH {
                    if a.get(x, y) != b.get(x, y) {
                        // the Upgrade prompt also brings the confirm panel in the trace area
                        let panel = (*na == "again" || *nb == "again")
                            && crate::menu::PANEL_AREA.contains(x as i32, y as i32);
                        assert!(in_box2(x, y) || panel, "{na} vs {nb}: pixel {x},{y} outside box 2");
                        differ = true;
                    }
                }
            }
            assert!(differ, "{na} and {nb} look the same");
        }
    }
}

/// CRC-32 of the whole frame for six menu states (natural nibble order); recorded after a host
/// PNG look at each state. A drawing change must update a value on purpose, after a new look.
#[test]
fn menu_bar_crc_golden() {
    let crc = |m: &Menu| crate::tests::frame_crc(bar(m).as_bytes());
    let mut got = std::vec::Vec::new();
    let mut m = Menu::new();
    m.key(Key::System, 0);
    got.push(("system top (Sub items)", crc(&m)));
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    got.push(("system > system idle", crc(&m)));
    m.key(Key::F3, 100);
    got.push(("system > system Again?", crc(&m)));
    m.key(Key::Return, 200);
    m.set_upgrade(UpgradeState::Armed);
    got.push(("system > system Armed", crc(&m)));
    let mut m = Menu::new();
    m.key(Key::Measure, 0);
    m.key(Key::F2, 10);
    m.key(Key::F1, 15); // Type CH1 V: A / B / AB are shown (visible-if); with Type None the bar shows Type only
    m.key(Key::F3, 20);
    got.push(("measure > cursor, radio B", crc(&m)));
    let mut m = Menu::new();
    m.key(Key::Save, 0);
    m.key(Key::F3, 10);
    m.set_note(Act::SaveFile, "Saved");
    got.push(("save > file, note Saved", crc(&m)));
    assert_eq!(
        got,
        [
            ("system top (Sub items)", 0xDB56_BFA6),
            ("system > system idle", 0x29A4_9B0D),
            ("system > system Again?", 0xC1EB_5083),
            ("system > system Armed", 0xA1E7_B3EA),
            ("measure > cursor, radio B", 0x64BD_E715),
            ("save > file, note Saved", 0x3E61_28EE),
        ]
    );
    assert_eq!(crate::screens::ALL.len(), 7, "the menu states are not test screens");
}
