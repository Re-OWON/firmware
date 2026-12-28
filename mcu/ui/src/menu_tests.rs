//! Host tests of the soft-key menu (ui/src/menu/).
extern crate std;
use crate::menu::*;
use crate::power_floor::Low;
use crate::softkeys::{BOX_CHARS, MENU_Y0, box_cols};
// the menu with its two owners (choices, FFT options) in one value: the test calls stay as they
// were
use crate::menu_harness::{Menu, bar_view};
use crate::{Code, carbon};
use scope_core::channel::ChannelId;
use scope_core::fft::MenuItem;

pub(crate) fn titles(item: &Item) -> std::vec::Vec<&'static str> {
    match *item {
        Item::Choice { title, options, .. }
        | Item::Field { title, options, .. }
        | Item::Checklist { title, options, .. } => {
            let mut v = std::vec![title];
            v.extend_from_slice(options);
            v
        }
        Item::Radio { title, .. } | Item::Sub { title, .. } => std::vec![title],
        Item::Info { title, .. } => std::vec![title, "000h:00m"],
        Item::Action { title, label, .. } => std::vec![title, label, "Again?"],
        Item::Empty | Item::Next => std::vec![],
    }
}

/// (review): no option of any menu item in the fresh look is number + space + unit (every
/// `MenuDef` option, the draw-time swapped-in items with Log csv's Interval, and LOG_INTERVAL
/// itself).
#[test]
fn fresh_menu_options_have_no_number_space_unit() {
    // a number word ("20", "0.5") then a space and a word that starts with a letter (the unit); a
    // name with a digit ("CH1 V", "SCL1 SDA2": channel + quantity, signal pairs) is not a number
    // and keeps its space in both looks
    fn spaced_unit(text: &str) -> bool {
        let is_number = |w: &str| {
            w.bytes().any(|b| b.is_ascii_digit())
                && w.bytes().all(|b| b.is_ascii_digit() || b == b'.' || b == b'-')
        };
        let words: std::vec::Vec<&str> = text.split(' ').collect();
        words.windows(2).any(|w| {
            is_number(w[0]) && w[1].bytes().next().is_some_and(|b| b.is_ascii_alphabetic())
        })
    }
    assert!(
        spaced_unit("20 ns")
            && spaced_unit("0.5 div")
            && !spaced_unit("CH1 V")
            && !spaced_unit("20ns")
    );
    fn options(item: &Item) -> &'static [&'static str] {
        match *item {
            Item::Choice { options, .. }
            | Item::Field { options, .. }
            | Item::Checklist { options, .. } => options,
            _ => &[],
        }
    }
    let mut walked = 0;
    let mut check = |item: &Item, place: &str| {
        for option in options(item) {
            assert!(
                !spaced_unit(option),
                "{place}: option {option:?} has a space between number and unit"
            );
            walked += 1;
        }
    };
    each_menu(&mut |def| {
        for item in def.pages.iter().flatten() {
            check(item, def.name);
        }
    });
    check(&LOG_INTERVAL, "LOG_INTERVAL");
    assert!(walked > 100, "walked only {walked} options");
    assert_eq!(options(&LOG_INTERVAL), ["1s", "10s", "60s"]);
}

pub(crate) fn each_menu(f: &mut dyn FnMut(&'static MenuDef)) {
    fn walk(def: &'static MenuDef, depth: usize, f: &mut dyn FnMut(&'static MenuDef)) {
        f(def);
        for item in def.pages.iter().flatten() {
            if let Item::Sub { menu, .. } = item {
                // top menu + one submenu level, except Measure > Decode > Setup (DEPTH 3)
                assert!(
                    depth < 2
                        || scope_core::decode::menu::Protocol::ALL
                            .iter()
                            .any(|&p| core::ptr::eq(def, decode_menu(p))),
                    "depth > 2 in {}",
                    menu.name
                );
                walk(menu, depth + 1, f);
            }
        }
    }
    for (_, def) in TOP {
        walk(def, 1, f);
    }
    // the Decode menus of the other protocols (reached by the Decode item) and the Decode Off menu
    // (`decode_def`)
    for def in scope_core::decode::menu::Protocol::ALL[1..]
        .iter()
        .map(|&p| decode_menu(p))
        .chain([&DECODE_OFF])
    {
        walk(def, 2, f);
    }
    // The items `shown_page_for` swaps in at draw time, each in the slot it takes there
    for def in &SWAPPED_IN {
        walk(def, 2, f);
    }
}

/// No menu item opens a submenu whose items are all empty (the Decode Setup of I2C, DMX,
/// 1-Wire and NEC had an
/// arrow and four empty boxes).
#[test]
fn no_submenu_is_all_empty() {
    each_menu(&mut |def| {
        for item in def.pages.iter().flatten() {
            if let Item::Sub { menu, title } = item {
                assert!(
                    menu.pages.iter().flatten().any(|i| !matches!(i, Item::Empty)),
                    "{} > {title} opens {} with nothing in it",
                    def.name,
                    menu.name
                );
            }
        }
    });
}

/// The draw-time items of `shown_page_for` as test-only one-page menus, slot as shown: "On fail" in
/// F1 (Hold = Mask, HOR page 2), Interval in F3 and Start / Stop in F4 (Type Log csv, Save > File).
static SWAPPED_IN: [MenuDef; 2] = [
    MenuDef {
        id: MenuId::Hor,
        name: "Swapped in (Mask, Log start)",
        pages: &[[HOR_ON_FAIL, Item::Empty, LOG_INTERVAL, LOG_START]],
    },
    MenuDef {
        id: MenuId::SaveFile,
        name: "Swapped in (Log stop)",
        pages: &[[Item::Empty, Item::Empty, Item::Empty, LOG_STOP]],
    },
];

/// The menu code tells menus apart by `MenuDef::id`: two menus of the tree with one id (a copied
/// line) would be one menu to it. The `SWAPPED_IN` pages are no menus of the tree, they carry the
/// id of the menu they appear in.
#[test]
fn every_menu_has_its_own_id() {
    let mut seen: std::vec::Vec<&'static MenuDef> = std::vec::Vec::new();
    let mut check = |def: &'static MenuDef| {
        if SWAPPED_IN.iter().any(|s| core::ptr::eq(s, def)) {
            return;
        }
        match seen.iter().find(|d| d.id == def.id) {
            Some(d) => assert!(core::ptr::eq(*d, def), "{:?}: {} and {}", def.id, d.name, def.name),
            None => seen.push(def),
        }
    };
    each_menu(&mut check);
    check(&SAVE_GEN); // the generator screen's Save key, not in TOP
}

#[test]
fn tree_shape() {
    each_menu(&mut |def| {
        assert!(!def.pages.is_empty() && def.pages.len() <= 5, "{} pages", def.name);
        for page in def.pages {
            for (slot, item) in page.iter().enumerate() {
                if *item == Item::Next {
                    assert!(
                        slot == 3 && def.pages.len() >= 2,
                        "{}: Next only on F4 of multi-page menus",
                        def.name
                    );
                }
                for t in titles(item) {
                    assert!(
                        t.chars().count() <= BOX_CHARS,
                        "{}: '{}' > {} chars",
                        def.name,
                        t,
                        BOX_CHARS
                    );
                    // the bar draws the menu face `face::FACE_S`, which carries the micro "μ" of
                    // the time options
                    let drawn = |c| crate::face::FACE_S.glyph_ink(c, |_, _| ()).is_some();
                    assert!(
                        t.chars().all(drawn),
                        "{}: '{}' has a char the menu face lacks",
                        def.name,
                        t
                    );
                }
            }
            if def.pages.len() >= 2 {
                assert_eq!(
                    page[3],
                    Item::Next,
                    "{}: F4 of a multi-page menu = page switch",
                    def.name
                );
            }
        }
    });
}

#[test]
fn every_setting_reachable_once_and_defaults_in_range() {
    // (setting, times shown, option count) of every setting a page shows
    let mut shown: std::vec::Vec<(Setting, u32, usize)> = std::vec::Vec::new();
    fn add(shown: &mut std::vec::Vec<(Setting, u32, usize)>, setting: Setting, len: usize) {
        match shown.iter_mut().find(|e| e.0 == setting) {
            Some(e) => (e.1, e.2) = (e.1 + 1, len),
            None => shown.push((setting, 1, len)),
        }
    }
    // the (setting, value) pairs of the Radio boxes: one box per pair, the values 0..n
    let mut radios: std::vec::Vec<(Setting, u8)> = std::vec::Vec::new();
    each_menu(&mut |def| {
        for page in def.pages {
            for item in page {
                match *item {
                    Item::Choice { setting, options, .. } => {
                        add(&mut shown, setting, options.len());
                    }
                    // Show = Off / On / Stats / All; the saved part is MeasureOn (0 / 1)
                    Item::Field { item: Field::Show, .. } => add(&mut shown, Setting::MeasureOn, 2),
                    Item::Radio { setting, value, .. } => radios.push((setting, value)),
                    _ => {}
                }
            }
        }
    });
    for (i, &(setting, value)) in radios.iter().enumerate() {
        assert!(!radios[..i].contains(&(setting, value)), "{setting:?} = {value} has two boxes");
        if shown.iter().all(|e| e.0 != setting) {
            let n = radios.iter().filter(|r| r.0 == setting).count();
            assert!(radios.iter().all(|r| r.0 != setting || (r.1 as usize) < n), "{setting:?}");
            add(&mut shown, setting, n);
        }
    }
    // R/W is shown by `serial_page` (I2C, in ID's slot), not by a static page item
    add(&mut shown, Setting::TriggerRw, 3);
    let m = Menu::new();
    for &(setting, seen, len) in &shown {
        assert_eq!(seen, 1, "{setting:?} shown {seen} times");
        assert!(RETIRED.iter().all(|(s, _)| *s != setting), "retired {setting:?} is shown");
        assert!(!RECORD_ONLY.contains(&setting), "record value {setting:?} is shown");
        let default = m.values_for_test(setting as usize) as usize;
        assert!(default < len, "default of {setting:?} out of range");
    }
    assert_eq!(
        shown.len() + RETIRED.len() + RECORD_ONLY.len(),
        SETTINGS,
        "every setting is shown once, retired or record-only"
    );
}

/// Every setting a menu item shows has a reader (fw/src, UserSettings::choices, or ui:
/// cursor, refs, scpi_tree). The list below is the reviewed set of shown settings (from a grep of
/// fw/src and ui/src); a new menu item must be added here deliberately.
#[test]
fn no_menu_item_whose_setting_has_no_fw_reader() {
    use Setting::*;
    let reviewed = [
        Ch1Switch,
        Ch1Coupling,
        Ch1Probe,
        Ch1Bandwidth,
        Ch2Switch,
        Ch2Coupling,
        Ch2Probe,
        Ch2Bandwidth, // UserSettings::choices, ref_io
        Acquisition,
        RecordLength,
        XyMode,  // UserSettings::choices
        Counter, // fw main.rs
        MeasureOn,
        MeasureSource,
        CursorType,
        CursorActive, // ui cursor, fw main.rs
        TriggerSource,
        TriggerCoupling,
        TriggerMode,
        TriggerSlope, // UserSettings::choices, fw main.rs
        TriggerType,
        TriggerCondition,
        TriggerTime,
        TriggerBand,
        TriggerHoldoff,
        TriggerQualifier,
        TriggerDigit2,
        TriggerDigit1,
        TriggerDigit0, // UserSettings::choices (trig_qual)
        TriggerIdExt,
        TriggerDigit3,
        TriggerDigit4,
        TriggerDigit5,
        TriggerDigit6,
        TriggerDigit7, // TRIG > Serial, serial_word
        TriggerDataOn,
        TriggerByteHi,
        TriggerByteLo,
        TriggerRw,  // TRIG > Serial: Data 2, R/W (shown_page_for)
        AcqLowPass, // choices().lp -> Setup::lp
        SaveSlot,
        RefSource,
        RefSlot,
        RefDisplay, // fw main.rs, ref_io, ui refs
        FileKind,
        FileNumber,
        FileSource,
        LogInterval, // fw main.rs, fw pass/keys.rs (log start)
        Brightness,
        BacklightTime,
        MenuTime,
        ShutdownTime,
        AutoDim, // fw main.rs, menu; AutoDim: fw pass/timers.rs
    ];
    let mut shown = std::vec::Vec::new();
    each_menu(&mut |def| {
        for page in def.pages {
            for item in page {
                if let Item::Choice { setting, .. } | Item::Radio { setting, .. } = *item {
                    if !shown.contains(&setting) {
                        shown.push(setting);
                    }
                }
                if matches!(*item, Item::Field { item: Field::Show, .. })
                    && !shown.contains(&Setting::MeasureOn)
                {
                    shown.push(Setting::MeasureOn);
                }
            }
        }
    });
    shown.push(Setting::TriggerRw); // shown by `serial_page` (I2C, ID's slot), not a static item
    for s in &shown {
        assert!(reviewed.contains(s), "{s:?} is shown but not in the reviewed reader list");
    }
    for s in reviewed {
        assert!(shown.contains(&s), "{s:?} is in the reviewed list but no menu item shows it");
    }
    for (s, _) in RETIRED {
        assert!(!shown.contains(&s), "{s:?} is retired but shown");
    }
}

/// The `RETIRED` settings keep their slot: a stored value is clamped to the old option count, not
/// dropped.
#[test]
fn retired_settings_keep_their_slots_and_clamp() {
    let mut m = Menu::new();
    m.set_values(&[255; SETTINGS]);
    // the old option counts as literals: Refresh = High / Low; MeasureType = the 16 types of the
    // popup
    let old_top = [(Setting::Refresh, 1u8), (Setting::MeasureType, 15)];
    assert_eq!(RETIRED.len(), old_top.len());
    for (s, top) in old_top {
        assert!(RETIRED.contains(&(s, top)), "{s:?}");
        assert_eq!(m.values()[s as usize], top);
    }
}

#[test]
fn submenu_confirm_and_upgrade_entry() {
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F2, 0);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM_SYSTEM));
    assert_eq!(m.key(Key::F3, 0), Event::Redraw, "Upgrade: first press arms");
    assert_eq!(m.confirm_slot(), Some(2));
    assert_eq!(
        m.key(Key::F3, CONFIRM_MIN_MS - 1),
        Event::Ignored,
        "too soon = bounce / double tap"
    );
    assert_eq!(m.confirm_slot(), Some(2), "the prompt stays");
    assert_eq!(
        m.key(Key::F3, CONFIRM_MIN_MS),
        Event::Do(Act::Upgrade),
        "second press = the FW-upgrade entry (ARM)"
    );
    assert_eq!(m.key(Key::F3, 500), Event::Redraw, "re-arms after it ran");
    assert_eq!(m.key(Key::F2, 600), Event::Do(Act::About), "another key disarms and acts");
    assert_eq!(m.confirm_slot(), None);
    assert_eq!(m.key(Key::Return, 0), Event::Redraw);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM), "Return = one level up");
    m.key(Key::F3, 0);
    assert_eq!(
        m.key(Key::Up, 0),
        Event::Ignored,
        "non-menu key cancels a pending confirm and then acts (B2-D6)"
    );
    assert_eq!(m.key(Key::F3, 0), Event::Redraw, "so F3 arms again");
    assert_eq!(m.key(Key::F3, CONFIRM_MIN_MS), Event::Do(Act::DefaultSetting));
}

#[test]
fn radio_and_menu_time() {
    let mut m = Menu::new();
    m.key(Key::Measure, 1000);
    m.key(Key::F2, 1000); // Measure F2 = Cursor (manual)
    m.key(Key::F1, 1000); // Type CH1 V: A / B / AB show (visible-if)
    assert_eq!(m.key(Key::F4, 1000), Event::Set(Setting::CursorActive, 2));
    assert_eq!(m.key(Key::F4, 1000), Event::Set(Setting::CursorActive, 2), "radio: no toggle");
    assert!(!m.tick(10_999), "default 10 s");
    assert!(m.tick(11_000));
    assert!(!m.is_open());
    assert!(!m.tick(99_000), "closed stays closed");
    m.key(Key::Trigger, u32::MAX - 100);
    assert!(!m.tick(1000), "wrapping clock");
    assert!(m.tick(9_899), "10 s after the key across the wrap");
}

#[test]
fn key_names_round_trip() {
    for k in Key::ALL.iter() {
        let n = k.name();
        assert_eq!(Key::from_name(n.as_bytes()), Some(*k));
        assert_eq!(Key::from_name(n.to_ascii_lowercase().as_bytes()), Some(*k));
    }
    assert_eq!(Key::from_name(b"F5"), None);
}

#[test]
fn review_8_3_n5_n6_n8_n10() {
    let mut m = Menu::new();
    assert_eq!(m.get(Setting::Ch1Probe), 1, "default probe 10X (HDS300 manual)");
    assert_eq!(m.get(Setting::Ch2Probe), 1);
    // Return on the confirm prompt only cancels it.
    m.key(Key::System, 0);
    m.key(Key::F3, 0);
    assert_eq!(m.confirm_slot(), Some(2), "Default setting asks for confirmation");
    assert_eq!(m.key(Key::Return, 10), Event::Redraw);
    assert_eq!(m.confirm_slot(), None);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM), "the System menu stays open");
    // Self-cal (System p2 F2) needs a confirming press.
    m.key(Key::F4, 20);
    assert_eq!(m.key(Key::F2, 30), Event::Redraw, "Self-cal: first press arms");
    assert_eq!(m.key(Key::F2, 30 + CONFIRM_MIN_MS), Event::Do(Act::SelfCal));
    // An out-of-range set() neither panics in a Choice nor stretches the menu time.
    m.set(Setting::MenuTime, 255);
    assert!(!m.tick(1_000 + 59_000), "clamped to the last option (60 s), not 255 % 5");
    assert!(m.tick(1_000 + 60_000 + CONFIRM_MIN_MS));
    m.set(Setting::Ch1Coupling, 255);
    m.key(Key::Ch1, 0);
    assert_eq!(
        m.key(Key::F2, 0),
        Event::Set(Setting::Ch1Coupling, 0),
        "clamped to the last option, then wraps"
    );
}

/// Loaded values past a setting's options are clamped; valid values are kept.
#[test]
fn set_values_clamps_to_the_menu_ranges() {
    let mut m = Menu::new();
    m.set_values(&[255; SETTINGS]);
    let v = m.values();
    // Acquisition: Sample / Peak / HiRes / ETS
    assert_eq!(
        (
            v[Setting::Acquisition as usize],
            v[Setting::RecordLength as usize],
            v[Setting::MenuTime as usize]
        ),
        (3, 2, 4)
    );
    // every setting is within its menu range (value_max; a setting no item shows keeps 255; the
    // Record length may sit lower: 64K needs one channel)
    for (i, (&got, &top)) in v.iter().zip(value_max().iter()).enumerate() {
        assert!(got <= top, "setting {i}: {got} past {top}");
    }
    let ok = Menu::new().values();
    m.set_values(&ok);
    assert_eq!(m.values(), ok);
}

#[test]
fn chan_key_reopens_the_last_channel_first() {
    // the panel's single CH1/CH2 key (key map checked on the device): the first press opens CH1,
    // the next one switches. CH1/2 rule: after working on CH2 one press reopens CH2, a second
    // press switches
    let mut m = Menu::new();
    assert_eq!(m.key(Key::Chan, 0), Event::Redraw);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(CH1.name));
    m.key(Key::Chan, 10); // CH2
    assert_eq!(m.current().map(|(d, _)| d.name), Some(CH2.name));
    m.key(Key::Return, 20);
    assert!(!m.is_open());
    m.key(Key::Chan, 30);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(CH2.name), "first press shows CH2");
    assert_eq!(m.selected_channel(), ChannelId::Ch2);
    m.key(Key::Chan, 40);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(CH1.name), "second press changes");
    m.key(Key::Return, 50);
    assert!(!m.is_open());
    m.key(Key::Chan, 60);
    assert_eq!(
        m.current().map(|(d, _)| d.name),
        Some(CH1.name),
        "back on CH1: first press shows CH1"
    );
}

#[test]
fn measure_f1_auto_f2_cursor() {
    let mut m = Menu::new();
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(MEASURE_AUTO.name));
    m.key(Key::Return, 0);
    m.key(Key::F2, 0);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(CURSOR.name));
}

/// The FFT view the app's take-run view config holds (the harness keeps the whole view, never a
/// rebuild from the options).
fn view(m: &Menu) -> scope_core::fft::Fft {
    m.fft
}

/// Press `keys` in order (time 0) and return the last event.
fn press(m: &mut Menu, keys: &[Key]) -> Event {
    let mut last = Event::Ignored;
    for &k in keys {
        last = m.key(k, 0);
    }
    last
}

/// Measure > Auto > Show cycles Off / On / Stats / All; the fetch mask follows (All = the 12
/// kinds).
#[test]
fn measure_show_cycles_off_on_stats_all() {
    use Key::*;
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1]);
    m.set_measures(0b101);
    assert_eq!((m.user.show(), m.measures_shown()), (0, 0), "Off");
    assert_eq!(press(&mut m, &[F1]), Event::Set(Setting::MeasureOn, 1));
    assert_eq!((m.user.show(), m.measures_shown()), (1, 0b101), "On");
    assert_eq!(press(&mut m, &[F1]), Event::Set(Setting::MeasureOn, 1));
    assert_eq!((m.user.show(), m.measures_shown()), (2, 0b101), "Stats: the chosen types");
    assert_eq!(press(&mut m, &[F1]), Event::Set(Setting::MeasureOn, 1));
    assert_eq!((m.user.show(), m.measures_shown()), (3, 0xFFF), "All: the 12 kinds");
    assert_eq!(m.measures(), 0b101, "the chosen types stay");
    assert_eq!(press(&mut m, &[F1]), Event::Set(Setting::MeasureOn, 0));
    assert_eq!(
        (m.user.show(), m.measures_shown(), m.get(Setting::MeasureOn)),
        (0, 0, 0),
        "back to Off"
    );
}

/// Measure > Auto > Type opens a list popup; its F key checks the highlighted type and moves
/// on; at most six; the first check sets Measure On; Up / Down move; Return closes only the popup.
#[test]
fn measure_type_list_checks_up_to_six() {
    use Key::*;
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1]);
    assert_eq!(press(&mut m, &[F3]), Event::Redraw);
    assert!(m.list_open(), "the first press opens the list and checks nothing");
    assert_eq!((m.measures(), m.get(Setting::MeasureOn), m.get(Setting::MeasureType)), (0, 0, 0));
    assert_eq!(
        press(&mut m, &[F3]),
        Event::Set(Setting::MeasureOn, 1),
        "first check sets Measure On"
    );
    assert_eq!(
        (m.measures(), m.measures_shown(), m.get(Setting::MeasureType)),
        (1, 1, 1),
        "Freq checked, next = Period"
    );
    press(&mut m, &[F3, F3, F3, F3, F3]);
    assert_eq!(m.measures(), 0b11_1111, "Freq..PK-PK");
    assert_eq!(press(&mut m, &[F3]), Event::Redraw);
    assert_eq!(
        (m.measures(), m.note(Act::MeasureTypes)),
        (0b11_1111, Some("Max 6")),
        "7th refused"
    );
    press(&mut m, &[Up, Up]); // Mean (6) -> peak-peak -> Max
    assert_eq!(m.get(Setting::MeasureType), 4);
    press(&mut m, &[F3]);
    assert_eq!(m.measures(), 0b10_1111, "Max unchecked (the same key toggles)");
    assert_eq!(press(&mut m, &[Return]), Event::Redraw);
    assert!(!m.list_open() && m.is_open(), "Return closes the popup, the menu stays");
}

/// The Type list ends in "Clear all": a press on it unchecks every type, leaves Measure On
/// and wraps the highlight to the first type; Up from the first type reaches it.
#[test]
fn measure_type_list_clear_all() {
    use Key::*;
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1, F3, F3, F3, F3]); // open, check Freq, Period, Amp
    assert_eq!(m.measures(), 0b111);
    assert_eq!(m.get(Setting::MeasureType), 3);
    press(&mut m, &[Up, Up, Up, Up]); // Amp, Period, Freq, then Clear all
    assert_eq!(m.get(Setting::MeasureType), 18, "Up from Freq wraps to Clear all (the 19th entry)");
    assert_eq!(press(&mut m, &[F3]), Event::Redraw);
    assert_eq!((m.measures(), m.get(Setting::MeasureOn), m.get(Setting::MeasureType)), (0, 1, 0));
    assert!(m.list_open(), "the popup stays open");
    // Down from the last type reaches Clear all too
    press(&mut m, &[Down; 18]); // 18 x from Freq
    assert_eq!(m.get(Setting::MeasureType), 18);
}

/// Any key but the list's own closes the popup and acts; the menu time closes it with the menu.
#[test]
fn measure_type_list_other_key_closes_and_acts() {
    use Key::*;
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1, F3]);
    assert_eq!(m.key(F2, 0), Event::Set(Setting::MeasureSource, 1), "F2 = Source acts");
    assert!(!m.list_open());
    press(&mut m, &[F3, F3]);
    assert_eq!(m.key(Left, 0), Event::Ignored, "an arrow the menu does not use goes to the caller");
    assert!(!m.list_open());
    press(&mut m, &[F3]);
    assert!(m.tick(1_000_000) && !m.list_open());
}

/// Gain, Phase and Delay (entries 12-14) tick like any other type; the 7th check is still refused.
#[test]
fn type_list_checks_gain_phase_delay() {
    use Key::*;
    for (entry, name) in [(12usize, "Gain"), (13, "Phase"), (14, "Delay")] {
        let mut m = Menu::new();
        press(&mut m, &[Measure, F1, F3]);
        for _ in 0..entry {
            press(&mut m, &[Down]);
        }
        assert_eq!(MEASURE_TYPES[entry], name);
        assert_eq!(m.get(Setting::MeasureType) as usize, entry);
        assert_eq!(
            press(&mut m, &[F3]),
            Event::Set(Setting::MeasureOn, 1),
            "{name}: first check sets Measure On"
        );
        assert_eq!(
            (m.measures(), m.measures_shown()),
            (1 << entry, 1 << entry),
            "{name} bit {entry}"
        );
        // the highlight moved on to the next type: a second press checks it too
        press(&mut m, &[F3]);
        let want = (1 << entry) | (1 << (entry + 1));
        assert_eq!(m.measures(), want, "{name}: the second press at the moved highlight");
    }
    // 6 ticked, then Gain refused (7th)
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1, F3, F3, F3, F3, F3, F3, F3]);
    assert_eq!(m.measures(), 0b11_1111);
    for _ in 6..12 {
        press(&mut m, &[Down]);
    }
    assert_eq!(m.get(Setting::MeasureType), 12);
    press(&mut m, &[F3]);
    assert_eq!(
        (m.measures(), m.note(Act::MeasureTypes)),
        (0b11_1111, Some("Max 6")),
        "Gain as 7th refused"
    );
    // unchecking one frees a slot for Gain
    press(&mut m, &[Up, Up, Up, Up, Up, Up, Up, F3]); // Freq..: back to entry 5 unchecks peak-peak
    assert_eq!(m.measures(), 0b01_1111);
    // the freed slot takes Gain
    while m.get(Setting::MeasureType) < 12 {
        press(&mut m, &[Down]);
    }
    press(&mut m, &[F3]);
    assert_eq!(m.measures(), 0b01_1111 | 1 << 12, "Gain checked into the freed slot");
}

/// Six types Freq, Period, Max, peak-peak, Mean, RMS in 11 key presses.
#[test]
fn t9_six_types_take_eleven_presses() {
    use Key::*;
    let keys = [Measure, F1, F3, F3, F3, Down, Down, F3, F3, F3, F3];
    let mut m = Menu::new();
    press(&mut m, &keys);
    use scope_core::measure::Kind;
    let bit = |kind: Kind| 1u32 << kind.index();
    let want = bit(Kind::Freq)
        | bit(Kind::Period)
        | bit(Kind::Max)
        | bit(Kind::PkPk)
        | bit(Kind::Mean)
        | bit(Kind::Rms);
    assert_eq!(m.measures(), want);
    assert_eq!(m.measures_shown(), want, "the readout shows them: Measure is On");
}

/// The Measure bar: F1 Auto, F2 Cursor, F3 FFT.
#[test]
fn measure_f3_opens_the_fft_menu() {
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F3]);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(MEASURE_FFT.name));
}

/// Measure > FFT, one test row per item: key sequence -> `Fft` field -> `view_take` (the console
/// FFT command writes the same fields). Page 1 F1 On, F2 Source, F3 Window; page 2 (key F4) F1
/// Mode, F2 Zoom, F3 Unit; the length is always 16K, so there is no page 3.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn fft_menu_items_write_the_view_fields() {
    use Key::*;
    use scope_core::fft::{Fft, Mode, Window, view_take};
    let both = [true, true];
    // (keys after Measure, F3; the field check)
    let rows: [(&[Key], fn(&Fft) -> bool, MenuItem); 12] = [
        (&[F1], |f| f.on, MenuItem::OnOff),
        (&[F1, F2], |f| f.on && f.source == scope_core::fft::Source::Ch2, MenuItem::Source),
        (&[F1, F3], |f| f.window == Window::Rect, MenuItem::Window),
        (&[F1, F3, F3], |f| f.window == Window::FlatTop, MenuItem::Window),
        (&[F1, F4, F1], |f| f.mode == Mode::Average, MenuItem::Mode),
        (&[F1, F4, F1, F1], |f| f.mode == Mode::MaxHold, MenuItem::Mode),
        (&[F1, F4, F2], |f| f.zoom == 1, MenuItem::Zoom),
        (&[F1, F4, F2, F2, F2], |f| f.zoom == 3, MenuItem::Zoom),
        (&[F1, F4, F3], |f| f.unit.is_linear(), MenuItem::Unit),
        (&[F1, F4, F2, F2, F2, F2], |f| f.zoom == 0, MenuItem::Zoom),
        // page 3: Peaks (the peak table in the label)
        (&[F1, F4, F4, F1], |f| f.peaks && !f.unit.is_linear(), MenuItem::Peaks),
        // three pages: the third F4 is back on page 1 (F2 = Source), the FFT is always the 16K take
        (
            &[F1, F4, F4, F4, F2],
            |f| f.source == scope_core::fft::Source::Ch2 && f.size == scope_core::fft::Size::K16,
            MenuItem::Source,
        ),
    ];
    for (keys, check, item) in rows {
        let mut m = Menu::new();
        press(&mut m, &[Measure, F3]);
        assert_eq!(press(&mut m, keys), Event::Fft(item), "{keys:?}");
        assert!(check(&view(&m)), "{keys:?}: {:?}", view(&m));
        let take = view_take(Some(view(&m)), both, None).expect("FFT on: a take");
        let ch2 = matches!(
            view(&m).source,
            scope_core::fft::Source::Ch2 | scope_core::fft::Source::Both { next_ch2: true }
        );
        assert_eq!(
            take.take.size,
            scope_core::take::FftSize::K16,
            "{keys:?}: the menu take is 16K"
        );
        assert_eq!(take.take.source.ch2(), ch2, "{keys:?}: the take follows the source");
        assert_eq!(take.window, view(&m).window, "{keys:?}: the take follows the window");
    }
    // Off again: no take
    let mut m = Menu::new();
    press(&mut m, &[Measure, F3, F1, F1]);
    assert!(!view(&m).on && view_take(Some(view(&m)), both, None).is_none());
}

/// The FFT items start from the console's view (store_view) and change only their own field.
#[test]
fn fft_menu_shows_the_set_view() {
    let mut m = Menu::new();
    m.store_view(&scope_core::fft::Fft {
        on: true,
        source: scope_core::fft::Source::Ch2,
        zoom: 2,
        ..scope_core::fft::Fft::DEFAULT
    });
    press(&mut m, &[Key::Measure, Key::F3]);
    // F2 Source: CH2 -> CH1+CH2 (Math is off, skipped), zoom stays; the turn starts at CH2
    // (Source::with_option from CH2)
    press(&mut m, &[Key::F2]);
    assert_eq!(view(&m).source, scope_core::fft::Source::Both { next_ch2: true });
    assert!(view(&m).zoom == 2 && view(&m).on);
}

/// An item press changes only its own field of the view the app holds; the fields the menu does not
/// show (size, start bin, reference, marker) and the CH1+CH2 turn stay (the harness holds the whole
/// view, never a rebuild from the option indices).
#[test]
fn fft_menu_press_keeps_the_fields_the_menu_does_not_show() {
    use scope_core::fft::{Fft, Mode, Source};
    let held = Fft {
        on: true,
        source: Source::Both { next_ch2: true },
        size: scope_core::fft::Size::K2,
        start_bin: 77,
        ref_code: 123,
        marker: true,
        ..Fft::DEFAULT
    };
    let mut m = Menu::new();
    m.store_view(&held);
    assert_eq!(m.fft, held, "the stored view is the held one");
    press(&mut m, &[Key::Measure, Key::F3, Key::F4, Key::F1]); // page 2, Mode: Normal -> Average
    // Average also sets its weight (MenuItem::with_option: avg_k 3)
    assert_eq!(view(&m), Fft { mode: Mode::Average, avg_k: 3, ..held });
}

/// (menu part): Measure > FFT opened while FFT is On -> focus FFT; with FFT Off it stays; switching
/// On from the menu enters FFT focus, Off goes back to the focus before.
#[test]
fn fft_menu_sets_the_fft_focus() {
    use Key::*;
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    press(&mut m, &[Trigger, Return]);
    assert_eq!(m.focus(), Focus::Trigger);
    press(&mut m, &[Measure, F3]);
    assert_eq!(m.focus(), Focus::Trigger, "FFT Off: opening the menu changes nothing");
    press(&mut m, &[F1]);
    assert_eq!(m.focus(), Focus::Fft, "FFT switched On");
    press(&mut m, &[F1]);
    assert_eq!(m.focus(), Focus::Trigger, "FFT switched Off: the focus before");
    // FFT On from the console, then the menu opened
    let mut m = Menu::new();
    m.store_view(&scope_core::fft::Fft { on: true, ..scope_core::fft::Fft::DEFAULT });
    press(&mut m, &[Hor, Return]);
    assert_eq!(m.focus(), Focus::Horizontal);
    press(&mut m, &[Measure, F3]);
    assert_eq!(m.focus(), Focus::Fft, "menu opened with FFT On");
}

#[test]
fn set_measures_keeps_known_types_up_to_six() {
    let mut m = Menu::new();
    let all = (1u32 << MEASURE_TYPES.len()) - 1;
    m.set_measures(0b10_0101);
    assert_eq!(m.measures(), 0b10_0101, "a saved mask comes back as is");
    m.set_measures(!all);
    assert_eq!(m.measures(), 0, "bits past the known types dropped");
    m.set_measures(0xFFFF);
    assert_eq!(m.measures(), 0b11_1111, "at most 6, lowest first (as Add/Delete allows)");
}

#[test]
fn note_shows_in_the_save_file_box_until_the_next_key() {
    // Save -> File -> Save (key F4) shows the screenshot result in its own box.
    let mut m = Menu::new();
    m.key(Key::Save, 0);
    m.key(Key::F3, 0);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SAVE_FILE));
    assert_eq!(m.key(Key::F4, 0), Event::Do(Act::SaveFile));
    let plain = crate::tests::image(|b| draw(b, &bar_view(&m)));
    m.set_note(Act::SaveFile, "Saved");
    assert_eq!(m.note(Act::SaveFile), Some("Saved"));
    assert_eq!(m.note(Act::SaveSetting), None);
    let noted = crate::tests::image(|b| draw(b, &bar_view(&m)));
    let (x0, x1) = box_cols(3);
    let rows = MENU_Y0 as usize..crate::HEIGHT;
    assert!(
        crate::tests::differs_in(&plain, &noted, x0 as usize..x1 as usize + 1, rows),
        "the note is drawn in the F4 box"
    );
    m.key(Key::F2, 10);
    assert_eq!(m.note(Act::SaveFile), None, "any key clears it");
}

#[test]
fn selected_channel_is_the_last_channel_menu_opened() {
    let mut m = Menu::new();
    assert_eq!(m.selected_channel(), ChannelId::Ch1, "power-on: CH1");
    m.key(Key::Chan, 0); // opens CH1
    assert_eq!(m.selected_channel(), ChannelId::Ch1);
    m.key(Key::Chan, 10); // CH1 -> CH2
    assert_eq!(m.selected_channel(), ChannelId::Ch2);
    m.key(Key::Return, 20); // closes
    assert!(!m.is_open());
    assert_eq!(m.selected_channel(), ChannelId::Ch2, "stays after the menu closes");
    m.key(Key::Trigger, 30);
    assert_eq!(m.selected_channel(), ChannelId::Ch2, "another menu does not change it");
    m.key(Key::Ch1, 40);
    assert_eq!(m.selected_channel(), ChannelId::Ch1);
}

#[test]
fn hor_xy_mode_is_a_menu_choice() {
    let mut m = Menu::new();
    assert!(!m.user.choices().xy, "power-on: XY off");
    m.key(Key::Hor, 0);
    assert_eq!(m.key(Key::F3, 10), Event::Set(Setting::XyMode, 1));
    assert!(m.user.choices().xy);
    assert_eq!(m.key(Key::F3, 20), Event::Set(Setting::XyMode, 0));
    assert!(!m.user.choices().xy);
}

#[test]
fn display_menu_shows_the_turned_on_time() {
    let mut m = Menu::new();
    assert!(m.menu.set_inputs_changed(m.menu.inputs().with_on_ms(120_000)), "new minute");
    assert!(!m.shows_turned_on(), "menu closed");
    m.key(Key::System, 0);
    assert!(!m.shows_turned_on(), "System top page");
    m.key(Key::F1, 10); // Display
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM_DISPLAY));
    assert!(!m.shows_turned_on(), "Display page 1");
    assert_eq!(SYSTEM_DISPLAY.pages[1][1], Item::Info { title: "Turned on", info: Info::TurnedOn });
    m.key(Key::F4, 15); // page 2
    assert_eq!(m.key(Key::F2, 20), Event::Ignored, "read-only");
    let before = crate::tests::image(|b| draw(b, &bar_view(&m)));
    assert!(m.shows_turned_on());
    assert!(
        !m.menu.set_inputs_changed(m.menu.inputs().with_on_ms(120_000 + 59_999)),
        "same minute: no redraw"
    );
    assert!(
        m.menu.set_inputs_changed(m.menu.inputs().with_on_ms(3_600_000)),
        "minute changed on the open page: redraw"
    );
    assert_eq!(m.on_ms(), 3_600_000);
    let after = crate::tests::image(|b| draw(b, &bar_view(&m)));
    let (x0, x1) = box_cols(1);
    let rows = MENU_Y0 as usize..crate::HEIGHT;
    assert!(
        crate::tests::differs_in(&before, &after, x0 as usize..x1 as usize + 1, rows),
        "the F2 box shows the new time"
    );
}

/// Deep-depth HOR "Length" cycles 4K, 8K, 32K and back; value 2 = Depth::K32.
#[test]
fn hor_length_cycles_to_32k() {
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    assert_eq!(m.key(Key::F2, 10), Event::Set(Setting::RecordLength, 1));
    assert_eq!(m.key(Key::F2, 20), Event::Set(Setting::RecordLength, 2));
    assert_eq!(m.user.choices().depth, scope_core::acq::Depth::K32);
    assert_eq!(
        m.key(Key::F2, 30),
        Event::Set(Setting::RecordLength, 0),
        "three presses return to 4K"
    );
    assert_eq!(m.user.choices().depth, scope_core::acq::Depth::K4);
}

/// Deep-depth with exactly one channel on HOR "Length" cycles 4K, 8K, 32K, 64K; with two channels
/// (the default) the cycle skips 64K; value 3 = Depth::K64.
#[test]
fn hor_length_64k_only_with_one_channel() {
    let mut m = Menu::new();
    m.set(Setting::Ch2Switch, 1); // CH2 off
    m.key(Key::Hor, 0);
    for (t, want) in [(10, 1), (20, 2), (30, LENGTH_64K), (40, 0)] {
        assert_eq!(m.key(Key::F2, t), Event::Set(Setting::RecordLength, want));
    }
    m.key(Key::F2, 50);
    m.key(Key::F2, 60);
    assert_eq!(m.key(Key::F2, 70), Event::Set(Setting::RecordLength, LENGTH_64K));
    assert_eq!(m.user.choices().depth, scope_core::acq::Depth::K64);
    let mut two = Menu::new();
    two.key(Key::Hor, 0);
    let seen: std::vec::Vec<Event> = (1..=4).map(|t| two.key(Key::F2, 10 * t)).collect();
    assert!(!seen.contains(&Event::Set(Setting::RecordLength, LENGTH_64K)), "{seen:?}");
}

/// Acquisition HiRes = choices().mode HiRes (value 2, not Peak); the F1 cycle Sample -> Peak ->
/// HiRes -> Sample; the value is saved with the others (a record value 2 stays 2) and
#[test]
fn acquisition_hires_choice_and_cycle() {
    let mut m = Menu::new();
    m.set(Setting::Acquisition, 2);
    assert_eq!(m.user.choices().mode, scope_core::acq::AcqMode::HiRes, "Acquisition 2 = HiRes");
    m.set(Setting::Acquisition, 0);
    m.key(Key::Hor, 0);
    // The 4th option ETS (hold::ACQ_ETS) follows HiRes
    let seen: std::vec::Vec<Event> = (1..=4).map(|t| m.key(Key::F1, 10 * t)).collect();
    assert_eq!(
        seen,
        [
            Event::Set(Setting::Acquisition, 1),
            Event::Set(Setting::Acquisition, 2),
            Event::Set(Setting::Acquisition, 3),
            Event::Set(Setting::Acquisition, 0)
        ]
    );
    // saved / recalled with the other settings: a stored HiRes loads as 2
    let mut n = Menu::new();
    let mut v = n.values();
    v[Setting::Acquisition as usize] = 2;
    n.user.set_values(&v, &[255; SETTINGS]);
    assert_eq!(n.values()[Setting::Acquisition as usize], 2);
}

/// Acquisition Peak = choices().mode Peak (value 1); with Peak the Length cycle skips 64K even with
/// one channel, and a stored 64K becomes 32K when Peak is chosen (the stored value; Sample again
/// keeps 32K).
#[test]
fn acquisition_peak_choice_and_64k_cap() {
    let mut m = Menu::new();
    assert!(!m.user.choices().mode.is_peak() && m.user.acq_choices().runtime.fft.is_none());
    m.set(Setting::Acquisition, 1);
    assert!(m.user.choices().mode.is_peak(), "Acquisition 1 = Peak");
    assert!(m.user.acq_choices().runtime.fft.is_none(), "the menu has no FFT view");
    m.set(Setting::Ch2Switch, 1); // one channel: 64K would be offered with Sample
    m.key(Key::Hor, 0);
    let seen: std::vec::Vec<Event> = (1..=4).map(|t| m.key(Key::F2, 10 * t)).collect();
    assert!(
        !seen.contains(&Event::Set(Setting::RecordLength, LENGTH_64K)),
        "Peak: no 64K in the cycle {seen:?}"
    );
    let mut s = Menu::new();
    s.set(Setting::Ch2Switch, 1);
    s.set(Setting::RecordLength, LENGTH_64K);
    assert_eq!(s.user.choices().depth, scope_core::acq::Depth::K64);
    s.set(Setting::Acquisition, 1);
    assert_eq!(s.values()[Setting::RecordLength as usize], LENGTH_32K, "Peak at 64K stores 32K");
    s.set(Setting::Acquisition, 0);
    assert_eq!(s.values()[Setting::RecordLength as usize], LENGTH_32K, "Sample again keeps 32K");
    // the Acquisition key path (Event::Set of the choice) coerces too
    let mut k = Menu::new();
    k.set(Setting::Ch2Switch, 1);
    k.set(Setting::RecordLength, LENGTH_64K);
    k.key(Key::Hor, 0);
    assert_eq!(k.key(Key::F1, 10), Event::Set(Setting::Acquisition, 1), "Hor F1: Sample -> Peak");
    assert_eq!(k.values()[Setting::RecordLength as usize], LENGTH_32K, "the key coerces 64K");
    assert!(!length_64k_allowed(&k.values(), false));
}

/// System > System, the one page (Shutdown F1, About F2, Upgrade F3) at `t`..`t + 10`.
pub(crate) fn open_upgrade_page(m: &mut Menu, t: u32) {
    m.key(Key::System, t);
    m.key(Key::F2, t + 10);
    assert!(
        core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM_SYSTEM)
            && m.current().unwrap().1 == 0
    );
}

pub(crate) fn bar(m: &Menu) -> std::boxed::Box<crate::Image> {
    crate::tests::image(|b| draw(b, &bar_view(m)))
}

/// Upgrade-review the flag state redraws the bar only when it changed and the Upgrade item is on
/// screen.
#[test]
fn upgrade_input_reports_redraw_only_on_the_open_page() {
    let mut m = Menu::new();
    assert_eq!(m.upgrade(), UpgradeState::Idle, "power-on default");
    assert!(
        !m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Armed)),
        "menu closed: no redraw"
    );
    assert_eq!(m.upgrade(), UpgradeState::Armed, "the state is kept anyway");
    m.key(Key::System, 0);
    assert!(
        !m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Idle)),
        "System top page: Upgrade not shown"
    );
    m.key(Key::F2, 10);
    assert!(
        m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Armed)),
        "changed on the open page"
    );
    assert!(
        !m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Armed)),
        "same state: no redraw"
    );
    assert!(m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Error)));
    assert!(m.menu.set_inputs_changed(m.menu.inputs().with_upgrade(UpgradeState::Idle)));
}

/// Upgrade-review Idle arms through the confirm prompt; Armed disarms with one press.
#[test]
fn armed_upgrade_press_disarms_without_confirm() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    assert_eq!(m.key(Key::F3, 100), Event::Redraw, "Idle: first press prompts");
    assert_eq!(m.key(Key::F3, 100 + CONFIRM_MIN_MS - 1), Event::Ignored, "too soon");
    assert_eq!(
        m.key(Key::F3, 100 + CONFIRM_MIN_MS),
        Event::Do(Act::Upgrade),
        "confirmed >= 400 ms later"
    );
    m.menu.set_inputs(m.menu.inputs().with_upgrade(UpgradeState::Armed));
    assert_eq!(m.key(Key::F3, 1_000), Event::Do(Act::UpgradeDisarm), "Armed: one press");
    assert_eq!(m.confirm_slot(), None, "no confirm prompt");
    m.menu.set_inputs(m.menu.inputs().with_upgrade(UpgradeState::Error));
    assert_eq!(m.key(Key::F3, 3_000), Event::Redraw, "Error: the confirm flow as Idle");
    assert_eq!(m.key(Key::F3, 3_000 + CONFIRM_MIN_MS), Event::Do(Act::Upgrade));
}

/// Counting `Effects` for the menu-effects tests.
struct CountingFx {
    floor: Result<(), crate::power_floor::Low>,
    write_error: Option<FlagError>,
    /// The update flag as written (what the fw's poll would read back); a failed write leaves it.
    flag: bool,
    arm_calls: u32,
    disarm_calls: u32,
    about_calls: u32,
}

impl CountingFx {
    fn new(floor: Result<(), crate::power_floor::Low>) -> Self {
        CountingFx {
            floor,
            write_error: None,
            flag: false,
            arm_calls: 0,
            disarm_calls: 0,
            about_calls: 0,
        }
    }
}

impl Effects for CountingFx {
    fn about_open(&mut self) {
        self.about_calls += 1;
    }
    fn flash_floor(&mut self) -> Result<(), crate::power_floor::Low> {
        self.floor
    }
    fn set_update_flag(&mut self, armed: bool) -> Result<(), FlagError> {
        if armed {
            self.arm_calls += 1;
        } else {
            self.disarm_calls += 1;
        }
        if self.write_error.is_none() {
            self.flag = armed;
        }
        self.write_error.map_or(Ok(()), Err)
    }
}

/// `Menu::key` then `effects`, as the fw `menu_key` does: the event and the Upgrade result.
fn press_fx(m: &mut Menu, fx: &mut CountingFx, key: Key, t: u32) -> (Event, Option<UpgradeResult>) {
    let event = m.key(key, t);
    (event, effects(m, event, fx))
}

/// The two F3 presses of the Upgrade box at `t` and `t + CONFIRM_MIN_MS`: the prompt, then the arm.
fn arm(m: &mut Menu, fx: &mut CountingFx, t: u32) -> (Event, Option<UpgradeResult>) {
    assert_eq!(press_fx(m, fx, Key::F3, t), (Event::Redraw, None));
    press_fx(m, fx, Key::F3, t + CONFIRM_MIN_MS)
}

/// The press after the confirm, inside `CONFIRM_MIN_MS` (a bounce or a double tap), leaves
/// the Upgrade armed;
/// the one after the window switches it off.
#[test]
fn third_upgrade_press_within_the_confirm_window_leaves_it_armed() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let mut fx = CountingFx::new(Ok(()));
    let t = 100 + CONFIRM_MIN_MS;
    assert_eq!(arm(&mut m, &mut fx, 100), (Event::Do(Act::Upgrade), Some(UpgradeResult::Armed)));
    assert_eq!(press_fx(&mut m, &mut fx, Key::F3, t + CONFIRM_MIN_MS - 1), (Event::Ignored, None));
    assert_eq!((fx.arm_calls, fx.disarm_calls, fx.flag), (1, 0, true), "still armed, one write");
    assert_eq!(m.upgrade(), UpgradeState::Armed);
    // the window runs from the arming press, not from the ignored bounce (11 ms before): a press
    // after it disarms
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F3, t + CONFIRM_MIN_MS + 10),
        (Event::Do(Act::UpgradeDisarm), Some(UpgradeResult::Disarmed))
    );
}

/// Only the F key that armed the Upgrade makes a press a bounce; a press within
/// `CONFIRM_MIN_MS` of an unrelated key, but later than that after the arming press, disarms.
#[test]
fn upgrade_bounce_guard_counts_the_arming_key_only() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let mut fx = CountingFx::new(Ok(()));
    let t = 100 + CONFIRM_MIN_MS;
    assert_eq!(arm(&mut m, &mut fx, 100), (Event::Do(Act::Upgrade), Some(UpgradeResult::Armed)));
    // an unrelated key (Auto) 100 ms before the press
    let (_, _) = press_fx(&mut m, &mut fx, Key::Auto, t + CONFIRM_MIN_MS + 100);
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F3, t + CONFIRM_MIN_MS + 150),
        (Event::Do(Act::UpgradeDisarm), Some(UpgradeResult::Disarmed))
    );
}

/// Box-lag review the Upgrade box follows the flag on the press that wrote it (no fw poll, no hand
/// `set_inputs` between the presses). Reference pictures: a fresh menu with the state / note set by
/// hand.
#[test]
fn upgrade_box_follows_the_written_flag_and_the_effects_count() {
    let reference = |state: UpgradeState, note: Option<&'static str>| {
        let mut r = Menu::new();
        open_upgrade_page(&mut r, 0);
        r.menu.set_inputs(r.menu.inputs().with_upgrade(state));
        if let Some(n) = note {
            r.set_note(Act::Upgrade, n);
        }
        bar(&r)
    };
    let (armed, plain) =
        (reference(UpgradeState::Armed, None), reference(UpgradeState::Idle, None));
    assert_ne!(armed.as_bytes(), plain.as_bytes());
    // (a) two confirmed presses: Armed, the box says "Armed"
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let mut fx = CountingFx::new(Ok(()));
    assert_eq!(arm(&mut m, &mut fx, 100), (Event::Do(Act::Upgrade), Some(UpgradeResult::Armed)));
    assert!(fx.flag);
    assert_eq!(m.upgrade(), UpgradeState::Armed);
    assert_eq!(bar(&m).as_bytes(), armed.as_bytes(), "(a) box 'Armed' right after the arm press");
    // (c) leave the page (menu time) and open it again: still "Armed"
    assert!(m.tick(100 + CONFIRM_MIN_MS + 60_000), "menu closed");
    open_upgrade_page(&mut m, 100_000);
    assert_eq!(bar(&m).as_bytes(), armed.as_bytes(), "(c) re-entered page shows 'Armed'");
    // (b) the next single press disarms: one arm write in all, the box plain
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F3, 101_000),
        (Event::Do(Act::UpgradeDisarm), Some(UpgradeResult::Disarmed))
    );
    assert_eq!((fx.arm_calls, fx.disarm_calls, fx.flag), (1, 1, false));
    assert_eq!(m.upgrade(), UpgradeState::Idle);
    assert_eq!(bar(&m).as_bytes(), plain.as_bytes(), "(b) box plain right after the disarm press");
    // (d) a failed arm write: state Idle, the box shows "ERR"
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let mut fx = CountingFx::new(Ok(()));
    fx.write_error = Some(FlagError::Verify);
    assert_eq!(
        arm(&mut m, &mut fx, 100),
        (Event::Do(Act::Upgrade), Some(UpgradeResult::Failed(FlagError::Verify)))
    );
    assert_eq!((fx.arm_calls, fx.flag, m.upgrade()), (1, false, UpgradeState::Idle));
    assert_eq!(m.note(Act::Upgrade), Some("ERR"));
    assert_eq!(
        bar(&m).as_bytes(),
        reference(UpgradeState::Idle, Some("ERR")).as_bytes(),
        "(d) box 'ERR'"
    );
    assert_ne!(bar(&m).as_bytes(), plain.as_bytes());
}

/// One flag write per confirmed press, none for a prompt, a bounce or a refusal.
#[test]
fn upgrade_presses_write_the_flag_once_or_not_at_all() {
    // confirmed arm above the floor (the value is `app::low_battery`'s):
    // exactly one write; the first and a too-soon press: none
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    let mut fx = CountingFx::new(Ok(()));
    assert_eq!(press_fx(&mut m, &mut fx, Key::F3, 100).1, None);
    assert_eq!(press_fx(&mut m, &mut fx, Key::F3, 100 + CONFIRM_MIN_MS - 1).1, None);
    assert_eq!((fx.arm_calls, fx.disarm_calls), (0, 0), "prompt and bounce: no write");
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F3, 100 + CONFIRM_MIN_MS).1,
        Some(UpgradeResult::Armed)
    );
    assert_eq!((fx.arm_calls, fx.disarm_calls), (1, 0));
    assert_eq!(m.note(Act::Upgrade), None);
    assert_eq!(m.upgrade(), UpgradeState::Armed, "the written flag sets the state");
    // below the floor and unreadable: no write, a note in the box (a menu of its own: `m` is armed
    // now)
    for (battery, note) in [(Err(Low::Below(3499)), "Low bat"), (Err(Low::NoReading), "Bat ?")] {
        let mut idle = Menu::new();
        open_upgrade_page(&mut idle, 0);
        let mut fx = CountingFx::new(battery);
        assert_eq!(arm(&mut idle, &mut fx, 1_000).1, Some(UpgradeResult::LowBattery));
        assert_eq!((fx.arm_calls, fx.disarm_calls), (0, 0), "{battery:?}: refused");
        assert_eq!(idle.note(Act::Upgrade), Some(note));
        assert_eq!(idle.upgrade(), UpgradeState::Idle, "{battery:?}: refused, state kept");
    }
    // armed (by the flow above): one press disarms, whatever the battery
    let mut fx = CountingFx::new(Err(Low::Below(3000)));
    assert_eq!(press_fx(&mut m, &mut fx, Key::F3, 2_000).1, Some(UpgradeResult::Disarmed));
    assert_eq!((fx.arm_calls, fx.disarm_calls), (0, 1));
    assert_eq!(m.upgrade(), UpgradeState::Idle, "the written flag clears the state");
    // (the failed arm write: its result, "ERR" in the box, the state untouched: case (d) above)
    // armed (write ok), then the disarm write fails
    let mut fx = CountingFx::new(Ok(()));
    assert_eq!(arm(&mut m, &mut fx, 3_500).1, Some(UpgradeResult::Armed));
    assert_eq!((fx.arm_calls, m.upgrade()), (1, UpgradeState::Armed));
    fx.write_error = Some(FlagError::Verify);
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F3, 4_500).1,
        Some(UpgradeResult::Failed(FlagError::Verify))
    );
    assert_eq!((fx.disarm_calls, m.note(Act::Upgrade)), (1, Some("ERR")));
    assert_eq!(m.upgrade(), UpgradeState::Armed, "failed disarm: state untouched");
    // About: one about_open, no flag call
    let mut fx = CountingFx::new(Ok(()));
    assert_eq!(press_fx(&mut m, &mut fx, Key::F2, 5_000).1, None);
    assert_eq!((fx.about_calls, fx.arm_calls, fx.disarm_calls), (1, 0, 0));
    // any other event: nothing
    for key in [Key::F4, Key::Return, Key::Up, Key::Ch1, Key::F1] {
        press_fx(&mut m, &mut fx, key, 6_000);
    }
    assert_eq!(
        (fx.about_calls, fx.arm_calls, fx.disarm_calls),
        (1, 0, 0),
        "Ch1 F1 = a Set, not About"
    );
}

/// Upgrade review: the menu time also drops a pending confirm prompt.
#[test]
fn tick_clears_the_confirm_prompt() {
    let mut m = Menu::new();
    open_upgrade_page(&mut m, 0);
    assert_eq!(m.key(Key::F3, 1_000), Event::Redraw);
    assert_eq!(m.confirm_slot(), Some(2));
    assert!(m.tick(1_000 + 10_000), "default menu time 10 s");
    assert_eq!(m.confirm_slot(), None, "prompt gone with the bar");
    open_upgrade_page(&mut m, 20_000);
    assert_eq!(
        m.key(Key::F3, 20_000 + 10 * CONFIRM_MIN_MS),
        Event::Redraw,
        "one press prompts again, it does not act"
    );
    assert_eq!(m.confirm_slot(), Some(2));
}

/// Upgrade review: "Menu time" changed through its own key sets the close time.
#[test]
fn menu_time_choice_changes_the_close_time() {
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F1, 10); // Display
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM_DISPLAY));
    // 10 s (default) -> 20 s -> 30 s -> 60 s
    for want in [2, 3, 4] {
        assert_eq!(m.key(Key::F3, 1_000), Event::Set(Setting::MenuTime, want));
    }
    assert!(!m.tick(1_000 + 59_999));
    assert!(m.tick(1_000 + 60_000), "closes at 60 s");
    m.key(Key::System, 100_000);
    m.key(Key::F1, 100_000);
    assert_eq!(m.key(Key::F3, 100_000), Event::Set(Setting::MenuTime, 0), "wraps to 5 s");
    assert!(!m.tick(100_000 + 4_999));
    assert!(m.tick(100_000 + 5_000), "closes at 5 s");
}

/// System > System page 1 starts with Shutdown; the slot that was Language reads as the log
/// interval.
#[test]
fn visible_if_language_item_is_gone() {
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F2, 10);
    assert!(
        matches!(m.key(Key::F1, 1000), Event::Set(Setting::ShutdownTime, _)),
        "F1 = Shutdown, not Language"
    );
    m.set_values(&[255; SETTINGS]);
    assert_eq!(
        m.get(Setting::LogInterval),
        2,
        "the old Language slot is the log interval now (3 options, clamped)"
    );
}

/// Cursor A/B/AB hidden while Type is None:
/// with Type None the Cursor menu shows only Type; F2..F4 do nothing. Type CH1 Voltage shows A / B
/// / AB again.
#[test]
fn visible_if_cursor_ab_hidden_while_type_none() {
    let mut m = Menu::new();
    m.key(Key::Measure, 0);
    m.key(Key::F2, 10);
    assert_eq!(m.get(Setting::CursorType), 0, "power-on Type None");
    for (i, k) in [Key::F2, Key::F3, Key::F4].into_iter().enumerate() {
        assert_eq!(m.key(k, 1000 + i as u32), Event::Ignored, "{k:?} acts on a hidden A/B/AB");
    }
    assert_eq!(m.get(Setting::CursorActive), 0);
    assert_eq!(m.key(Key::F1, 2000), Event::Set(Setting::CursorType, 1));
    assert_eq!(
        m.key(Key::F3, 2001),
        Event::Set(Setting::CursorActive, 1),
        "Type CH1 V: B is back on F3"
    );
    assert_eq!(m.key(Key::F1, 2002), Event::Set(Setting::CursorType, 2));
    assert_eq!(m.key(Key::F1, 2003), Event::Set(Setting::CursorType, 3));
    assert_eq!(m.key(Key::F1, 2004), Event::Set(Setting::CursorType, 0));
    assert_eq!(m.key(Key::F3, 2005), Event::Ignored, "back to None: hidden again");
}

/// File Source applies to Wave only:
/// with File Type Image, Source is hidden and the page re-packs: F3 = Save, no empty F-key before
/// it.
#[test]
fn visible_if_file_source_hidden_for_image_and_page_repacks() {
    let mut m = Menu::new();
    m.key(Key::Save, 0);
    m.key(Key::F3, 10); // File
    assert_eq!(m.key(Key::F3, 1000), Event::Set(Setting::FileSource, 1), "Wave: F3 = Source");
    assert_eq!(m.key(Key::F4, 1001), Event::Do(Act::SaveFile), "Wave: F4 = Save");
    assert_eq!(m.key(Key::F1, 1002), Event::Set(Setting::FileKind, 1), "Type -> Image");
    assert_eq!(
        m.key(Key::F3, 2000),
        Event::Do(Act::SaveFile),
        "Image: Source hidden, F3 = Save (re-packed)"
    );
    assert_eq!(m.key(Key::F4, 2001), Event::Ignored, "Image: F4 empty");
    assert_eq!(m.key(Key::F1, 2002), Event::Set(Setting::FileKind, 2), "Type -> Log csv");
    assert_eq!(m.key(Key::F1, 2003), Event::Set(Setting::FileKind, 0), "Type -> Wave");
    assert_eq!(m.key(Key::F3, 3000), Event::Set(Setting::FileSource, 0), "Source is back");
}

/// The fw acts on `a` when a menu item asks for it. No `_` arm: a new act does not compile here
/// until it answers. SaveImage comes from the Shot key and UpgradeDisarm from the armed Upgrade
/// item: neither is an item of its own.
fn act_has_fw_handler(a: Act) -> bool {
    match a {
        Act::SaveImage | Act::UpgradeDisarm => false,
        Act::HorCenter
        | Act::MeasureTypes
        | Act::TriggerCenter
        | Act::Force
        | Act::SaveSetting
        | Act::CallSetting
        | Act::SaveReference
        | Act::SaveFile
        | Act::DefaultSetting
        | Act::FactorySetting
        | Act::SelfCal
        | Act::About
        | Act::Upgrade
        | Act::Lane1
        | Act::LogStart
        | Act::LogStop
        | Act::Hold
        | Act::Segments
        | Act::SegmentNext
        | Act::BodeGo
        | Act::BodeStop
        | Act::ListUp
        | Act::ListDown
        | Act::ListPageUp
        | Act::ListPageDown
        | Act::ListJump
        | Act::DecodeExport
        | Act::BodeExport
        | Act::FftExport
        | Act::Unsafe
        | Act::Restore => true,
    }
}

/// The menu of `values` with the decode protocol `proto` (Mode Serial shows all three nibbles).
/// The TRIG > Serial pages follow the protocol and the image (`serial_page`).
fn menu_of(values: &[u8; SETTINGS], proto: scope_core::decode::menu::Protocol) -> Menu {
    let mut m = Menu::new();
    m.user.set_decode(scope_core::decode::menu::with_protocol(m.user.decode(), proto));
    m.set_values(values);
    m
}

/// Every (path of F keys from the top key, slot, shown item) of the state `values` / `proto`: the
/// pages of the top menus and of their sub-menus, as the keys reach them.
fn shown_items(
    values: &[u8; SETTINGS],
    proto: scope_core::decode::menu::Protocol,
) -> std::vec::Vec<(std::vec::Vec<Key>, usize, Item)> {
    use std::vec::Vec;
    let f = [Key::F1, Key::F2, Key::F3, Key::F4];
    let mut items: Vec<(Vec<Key>, usize, Item)> = Vec::new();
    for (top, def) in TOP {
        for page in 0..def.pages.len() as u8 {
            let mut path = std::vec![top];
            path.extend((0..page).map(|_| Key::F4));
            let page_items = shown_page_for(def, page, &menu_of(values, proto).user);
            for (slot, item) in page_items.into_iter().enumerate() {
                items.push((path.clone(), slot, item));
                if let Item::Sub { menu, .. } = item {
                    for sp in 0..menu.pages.len() as u8 {
                        // F4 skips the pages with nothing to show (`page_reachable`): the press
                        // count is the reachable pages before `sp`
                        let u = menu_of(values, proto).user;
                        if !page_reachable(menu, sp, &u) {
                            continue;
                        }
                        let mut sub = path.clone();
                        sub.push(f[slot]);
                        sub.extend(
                            (0..sp).filter(|p| page_reachable(menu, *p, &u)).map(|_| Key::F4),
                        );
                        for (s2, i2) in shown_page_for(menu, sp, &u).into_iter().enumerate() {
                            items.push((sub.clone(), s2, i2));
                        }
                    }
                }
            }
        }
    }
    items
}

/// A press on a packed field other than Fft / Show: it answers and changes the user settings.
/// Segment / Segments act on the held record (their own tests): the answer only. Returns whether
/// the field counts as a changed setting.
fn check_packed_field(
    title: &str,
    item: Field,
    ev: Event,
    user: &UserSettings,
    before: &UserSettings,
) -> bool {
    match item {
        Field::Segment => false,
        Field::Segments => {
            assert_eq!(ev, Event::Do(Act::Segments));
            false
        }
        _ => {
            assert_ne!(ev, Event::Ignored, "'{title}' {item:?} answers nothing");
            assert_ne!(user, before, "'{title}' {item:?} changes nothing");
            true
        }
    }
}

/// Every shown item has a fw reader and changes a console-readable setting. Walks the shown pages
/// of the whole tree (every top menu, sub-menu and page) in each visible-if state (Cursor Type None
/// / set, File Type Wave / Image, Trigger Mode Edge / Slope), presses each Choice / Radio and
/// checks (a) the press reports `Event::Set`, (b) `Menu::values()` (the array the fw copies into
/// the SCPI model for the console, main.rs `remote_facts`: `i.menu = menu.values()`) holds the
/// reported value at the setting's index, a Choice also changes it, (c) the set of settings reached
/// is exactly all settings but the unused-slot ones (`RETIRED`), i.e. the reviewed reader list of
/// `no_menu_item_whose_setting_has_no_fw_reader`. Items that are no settings (Sub, Next, Info) need
/// nothing; every shown Action has a fw handler (main.rs menu_key / effects).
#[test]
fn every_shown_item_changes_a_console_readable_setting() {
    use std::vec::Vec;
    let f = [Key::F1, Key::F2, Key::F3, Key::F4];
    use scope_core::decode::menu::Protocol as Pr;
    let mut states: Vec<([u8; SETTINGS], Pr)> = Vec::new();
    for (cursor, file, trig) in
        [(0u8, 0u8, 0u8), (1, 0, 0), (0, 1, 0), (3, 1, 0), (0, 2, 0), (0, 0, 4), (0, 0, 6)]
    {
        let mut v = Menu::new().values();
        v[Setting::CursorType as usize] = cursor;
        v[Setting::FileKind as usize] = file;
        v[Setting::TriggerType as usize] = trig; // Slope shows Cond, Time, Band too
        states.push((v, Pr::Can));
    }
    // Serial: CAN Std (Digit 2..0), CAN Ext + Data On (Digit 7..3, Data hi / lo), I2C Data On (R/W)
    let mut v = Menu::new().values();
    v[Setting::TriggerType as usize] = 6;
    states.push((v, Pr::I2c));
    v[Setting::TriggerIdExt as usize] = 1;
    v[Setting::TriggerDataOn as usize] = 1;
    states.push((v, Pr::Can));
    states.push((v, Pr::I2c));
    let mut shown: Vec<Setting> = Vec::new();
    let mut checked = 0;
    for (values, proto) in states {
        let items = shown_items(&values, proto);
        for (path, slot, item) in items {
            let mut m = menu_of(&values, proto);
            let mut t = 0;
            for k in &path {
                t += 1000;
                m.key(*k, t);
            }
            t += 1000;
            let before = m.values();
            let user_before = m.user;
            let ev = m.key(f[slot], t);
            match item {
                Item::Choice { setting, options, title } => {
                    assert!(options.len() > 1, "'{title}' shows a one-option choice");
                    let Event::Set(s, v) = ev else { panic!("'{title}' press gave {ev:?}") };
                    assert_eq!(s, setting);
                    assert_ne!(
                        m.values()[setting as usize],
                        before[setting as usize],
                        "'{title}' changes nothing"
                    );
                    assert_eq!(m.values()[setting as usize], v);
                    shown.push(setting);
                    checked += 1;
                }
                Item::Radio { setting, value, .. } => {
                    assert_eq!(ev, Event::Set(setting, value));
                    assert_eq!(m.values()[setting as usize], value);
                    shown.push(setting);
                    checked += 1;
                }
                Item::Checklist { .. } => {
                    assert_eq!(ev, Event::Redraw);
                    assert!(m.list_open());
                    checked += 1;
                }
                Item::Field { title, item: Field::Fft(item), .. } => {
                    assert_ne!(
                        item.option_of(&view(&m)),
                        item.option_of(&scope_core::fft::Fft::DEFAULT),
                        "'{title}' changes nothing"
                    );
                    assert_eq!(ev, Event::Fft(item));
                    checked += 1;
                }
                Item::Field { item: Field::Show, .. } => {
                    assert_eq!(ev, Event::Set(Setting::MeasureOn, 1));
                    shown.push(Setting::MeasureOn);
                    checked += 1;
                }
                Item::Field { title, item, .. } => {
                    checked +=
                        u32::from(check_packed_field(title, item, ev, &m.user, &user_before));
                }
                Item::Action { act, .. } => {
                    assert!(act_has_fw_handler(act), "{act:?} has no fw handler");
                }
                _ => {}
            }
        }
    }
    assert!(checked > 40, "walked only {checked} setting items");
    shown.sort_by_key(|s| *s as usize);
    shown.dedup();
    for (s, _) in RETIRED {
        assert!(!shown.contains(&s), "{s:?} is retired but shown");
    }
    // Sub pages are walked through `shown_page_for`, so LogInterval (Type Log csv), R/W (I2C) count
    assert_eq!(
        shown.len(),
        SETTINGS - RETIRED.len() - RECORD_ONLY.len(),
        "shown settings = all but the retired ones and the record values"
    );
}

/// The decode options word in the values: the Decode items show it (`Field::Decode`), no Choice
/// item does. The bits of the measures mask past 16: the Type list shows them.
const RECORD_ONLY: [Setting; 3] = [Setting::DecodeLo, Setting::DecodeHi, Setting::MeasuresHigh];

// ---- confirm panel -------------------------------------------------------------------------

/// The panel rectangle: cols 40..279, rows 80..140.
const PANEL_X0: i32 = 40;
const PANEL_X1: i32 = 279;
const PANEL_Y0: i32 = 80;
const PANEL_Y1: i32 = 140;

/// The panel is up: PANEL fill inside, white frame on its four edges.
fn panel_shown(m: &Menu) -> bool {
    let f = bar(m);
    let at = |x: i32, y: i32| f.get(x as usize, y as usize);
    at(PANEL_X0, 100) == Code::WHITE
        && at(PANEL_X1, 100) == Code::WHITE
        && at(100, PANEL_Y0) == Code::WHITE
        && at(100, PANEL_Y1) == Code::WHITE
        && at(PANEL_X0 + 3, PANEL_Y0 + 3) == carbon::SURFACE
}

fn panel_bytes(m: &Menu) -> std::vec::Vec<u8> {
    let f = bar(m);
    let mut v = std::vec::Vec::new();
    for y in PANEL_Y0..=PANEL_Y1 {
        for x in PANEL_X0..=PANEL_X1 {
            v.push(f.get(x as usize, y as usize).value());
        }
    }
    v
}

/// System menu open, Default (F3 of page 1) or Self-cal (F2 of page 2) armed at t = 100.
fn armed_default() -> Menu {
    let mut m = Menu::new();
    m.key(Key::System, 0);
    assert_eq!(m.key(Key::F3, 100), Event::Redraw);
    m
}

fn armed_selfcal() -> Menu {
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F4, 10);
    assert_eq!(m.key(Key::F2, 100), Event::Redraw);
    m
}

/// The two armed panels: their name and the function that arms them.
type Arm = fn() -> Menu;
const PANELS: [(&str, Arm); 2] = [("Default", armed_default), ("Self-cal", armed_selfcal)];

#[test]
fn confirm_panel_asks_once_and_the_armed_key_confirms() {
    for ((name, armed), slot, act) in
        [(PANELS[0], Key::F3, Act::DefaultSetting), (PANELS[1], Key::F2, Act::SelfCal)]
    {
        let mut m = armed();
        assert!(panel_shown(&m), "{name}: the panel is up while asking");
        assert_eq!(m.key(slot, 100 + CONFIRM_MIN_MS - 1), Event::Ignored, "{name}: inside 400 ms");
        assert!(panel_shown(&m), "{name}: a press inside 400 ms keeps the panel");
        assert_eq!(
            m.key(slot, 100 + CONFIRM_MIN_MS),
            Event::Do(act),
            "{name}: the armed key confirms"
        );
        assert!(!panel_shown(&m), "{name}: asked once, the panel is gone");
    }
}

#[test]
fn confirm_panel_return_cancels_only() {
    for (name, armed) in PANELS {
        let mut m = armed();
        assert!(panel_shown(&m), "{name}");
        let level = m.current().map(|(d, p)| (d.name, p));
        assert_eq!(m.key(Key::Return, 1_000), Event::Redraw, "{name}");
        assert!(!panel_shown(&m), "{name}: Return closes the panel");
        assert_eq!(m.confirm_slot(), None, "{name}");
        assert_eq!(
            m.current().map(|(d, p)| (d.name, p)),
            level,
            "{name}: Return cancels only, the menu stays"
        );
    }
}

#[test]
fn confirm_panel_other_key_cancels_and_acts() {
    for (name, armed) in PANELS {
        // Auto, Run/Stop and the arrows are the fw's keys: Ignored hands them back to the caller,
        // which acts.
        for key in [Key::Auto, Key::RunStop, Key::Up] {
            let mut m = armed();
            assert!(panel_shown(&m), "{name}");
            assert_eq!(
                m.key(key, 1_000),
                Event::Ignored,
                "{name}: {key:?} cancels and then acts as itself"
            );
            assert!(!panel_shown(&m), "{name}: {key:?} closed the panel");
            assert_eq!(m.confirm_slot(), None);
            assert!(
                m.panel_cancelled(),
                "{name}: the fw is told to redraw (the key may change nothing visible)"
            );
            assert!(!m.panel_cancelled(), "{name}: once");
        }
        // another soft key cancels and then acts as that key
        let mut m = armed();
        // (page 2 of System: F1 = Factory arms its own prompt, F3 is empty)
        // System page 1: F1 opens Display; page 2 with the table differing: F3 = Restore asks its
        // own prompt
        m.user.set_table_restore(true);
        let other = if name == "Self-cal" { Key::F3 } else { Key::F1 };
        assert_eq!(m.key(other, 1_000), Event::Redraw, "{name}");
        if name == "Self-cal" {
            assert_eq!(m.confirm_slot(), Some(2), "{name}: Restore is armed");
        } else {
            assert!(overlay_is(&m, &SYSTEM_DISPLAY), "{name}: F1 opens Display");
            assert!(!panel_shown(&m), "{name}: another F key closes the panel");
        }
    }
    // a top key opens its menu (it cancels, then acts)
    let mut m = armed_default();
    assert_eq!(m.key(Key::Ch1, 1_000), Event::Redraw);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const CH1), "the CH1 menu opens");
    assert!(!panel_shown(&m));
}

#[test]
fn confirm_panel_texts_differ_per_action() {
    let (d, s) = (panel_bytes(&armed_default()), panel_bytes(&armed_selfcal()));
    assert_ne!(d, s);
}

/// Every other key cancels the confirm and then does its job (Auto / Run-Stop / arrows are the
/// fw's, handed back as Ignored); the old code swallowed them (Redraw).
#[test]
fn confirm_other_keys_are_handed_back_to_the_fw() {
    for key in [
        Key::Auto,
        Key::RunStop,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::UpDown,
        Key::LeftRight,
    ] {
        let mut m = armed_default();
        assert_eq!(m.key(key, 1_000), Event::Ignored, "{key:?} cancels, then acts as itself");
        assert_eq!(m.confirm_slot(), None, "{key:?}");
    }
}

/// After a Shot-key image save File no. advances by one, 8 wraps to 1.
#[test]
fn shot_save_advances_the_file_number_and_wraps_8_to_1() {
    let mut m = Menu::new();
    m.set(Setting::FileNumber, 2);
    m.advance_file_number();
    assert_eq!(m.get(Setting::FileNumber), 3, "IMAGE3 -> IMAGE4");
    m.set(Setting::FileNumber, 7);
    m.advance_file_number();
    assert_eq!(m.get(Setting::FileNumber), 0, "IMAGE8 -> IMAGE1");
}

// ---- the running Self-cal panel ------------------------------------------------------------

/// What the fw draws for a screen with this menu: the menu, then the run panel (draw_screen's two
/// calls).
fn screen_with_run_panel(m: &Menu) -> std::boxed::Box<crate::Image> {
    crate::tests::image(|b| {
        draw(b, &bar_view(m));
        if m.selfcal_running() {
            selfcal_panel(b);
        }
    })
}

/// "Self-cal running - any key cancels" stays up from the run's start until its end or cancel. The
/// old code drew nothing during the run (only the item box "Running").
#[test]
fn selfcal_running_shows_its_panel_until_end_or_cancel() {
    let panel_up = |m: &Menu| {
        let f = screen_with_run_panel(m);
        let at = |x: i32, y: i32| f.get(x as usize, y as usize);
        at(PANEL_X0, 100) == Code::WHITE
            && at(PANEL_X1, 100) == Code::WHITE
            && at(100, PANEL_Y0) == Code::WHITE
            && at(100, PANEL_Y1) == Code::WHITE
            && at(PANEL_X0 + 3, PANEL_Y0 + 3) == carbon::SURFACE
    };
    // the fw's run start: the item box note "Running" (main.rs SelfCal start)
    let mut m = armed_selfcal();
    assert_eq!(m.key(Key::F2, 100 + CONFIRM_MIN_MS), Event::Do(Act::SelfCal));
    assert!(!panel_up(&m), "before the fw starts the run: no panel");
    m.set_selfcal_running();
    assert!(panel_up(&m), "a running Self-cal shows its panel");
    let f = screen_with_run_panel(&m);
    let ink = (PANEL_Y0..=PANEL_Y1)
        .flat_map(|y| (PANEL_X0..=PANEL_X1).map(move |x| (x, y)))
        .filter(|&(x, y)| f.get(x as usize, y as usize) == Code::WHITE)
        .count();
    assert!(ink > 300, "the text is drawn (frame + the running line): {ink}");
    // end or cancel (selfcal_note): the box note goes -> the panel goes
    m.clear_note(Act::SelfCal);
    assert!(!panel_up(&m), "ended / cancelled: no panel");
    // another act's note does not raise it
    m.set_note(Act::SaveFile, "Running");
    assert!(!panel_up(&m), "only the Self-cal note");
}

/// System > System is one page, Shutdown F1 / About F2 / Upgrade F3 / Unsafe drive F4, no page key.
#[test]
fn d2_system_system_is_one_page_without_next() {
    assert_eq!(SYSTEM_SYSTEM.pages.len(), 1, "one page");
    let titles: std::vec::Vec<&str> = SYSTEM_SYSTEM.pages[0]
        .iter()
        .map(|i| match i {
            Item::Choice { title, .. } | Item::Action { title, .. } => *title,
            _ => "-",
        })
        .collect();
    assert_eq!(titles, ["Shutdown", "About", "Upgrade", "Unsafe"]);
    assert!(!SYSTEM_SYSTEM.pages[0].contains(&Item::Next), "no Next");
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F2, 10);
    assert_eq!(m.key(Key::F2, 30), Event::Do(Act::About), "System, F2, F2 = About");
}

/// The unsafe drive item restarts the unit, so it asks twice and writes nothing itself.
#[test]
fn the_unsafe_drive_item_needs_the_second_press() {
    let mut m = Menu::new();
    let mut fx = CountingFx::new(Ok(()));
    press_fx(&mut m, &mut fx, Key::System, 0);
    press_fx(&mut m, &mut fx, Key::F2, 10);
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F4, 20),
        (Event::Redraw, None),
        "the first press asks"
    );
    assert_eq!(
        press_fx(&mut m, &mut fx, Key::F4, 20 + CONFIRM_MIN_MS),
        (Event::Do(Act::Unsafe), None),
        "the second press carries it out"
    );
    // the menu step writes no flag and opens no page itself: the fw does the restart
    assert_eq!((fx.arm_calls, fx.disarm_calls, fx.about_calls, fx.flag), (0, 0, 0, false));
}

/// On the DMM / GEN screens any other key cancels the confirm prompt too (as on the scope screen)
/// and is handed back; before, the prompt stayed up and the same F key later confirmed it.
#[test]
fn overlay_other_key_cancels_the_confirm_prompt() {
    for other in [Key::Up, Key::Auto, Key::RunStop] {
        let mut m = Menu::new();
        m.overlay_key(Key::System, 0, false);
        m.overlay_key(Key::F2, 10, false);
        assert_eq!(m.overlay_key(Key::F4, 20, false), Event::Redraw, "the first press asks");
        assert!(m.confirm_slot().is_some());
        assert_eq!(m.overlay_key(other, 30, false), Event::Ignored, "{other:?} is handed back");
        assert_eq!(m.confirm_slot(), None, "{other:?} cancels the prompt");
    }
}

/// The Trigger Auto/Normal/Single item is titled "Type".
#[test]
fn d2_trigger_mode_item_is_titled_type() {
    let Item::Choice { title, setting, options } = TRIGGER.pages[0][2] else {
        panic!("Trigger page 1 slot 3 is not a Choice")
    };
    assert_eq!(
        (title, setting, options),
        ("Type", Setting::TriggerMode, &["Auto", "Normal", "Single"][..])
    );
}

/// The File page number item shows WAVE<n> / IMAGE<n> by Type; the stored index is the
/// number - 1 as before, so the F-key still cycles it.
#[test]
fn d2_file_number_item_shows_the_file_name_by_type() {
    let (x0, x1) = box_cols(1);
    let item_box = |kind: u8, number: u8| {
        let mut m = Menu::new();
        m.set(Setting::FileKind, kind);
        m.set(Setting::FileNumber, number);
        m.key(Key::Save, 0);
        m.key(Key::F3, 10);
        assert_eq!(
            m.key(Key::F2, 20),
            Event::Set(Setting::FileNumber, (number + 1) % 8),
            "F2 cycles File no."
        );
        let img = bar(&m);
        let mut px = std::vec::Vec::new();
        for y in MENU_Y0 as usize..crate::HEIGHT {
            for x in x0 as usize..=x1 as usize {
                px.push(img.get(x, y));
            }
        }
        px
    };
    assert_ne!(item_box(0, 2), item_box(1, 2), "WAVE3 and IMAGE3 differ in the File no. box");
    assert_ne!(item_box(0, 2), item_box(0, 3), "WAVE3 and WAVE4 differ");
}

// ---- the stored arrow focus ----

#[test]
fn focus_power_up_ch1_keys_set_it_and_menu_close_keeps_it() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch1), "power-up CH1");
    m.key(Key::Hor, 0);
    assert_eq!(m.focus(), Focus::Horizontal);
    m.key(Key::Hor, 10); // same key closes
    assert!(!m.is_open());
    assert_eq!(m.focus(), Focus::Horizontal, "same key: unchanged");
    m.key(Key::Trigger, 20);
    m.key(Key::Return, 30);
    assert_eq!(m.focus(), Focus::Trigger, "Return: unchanged");
    m.key(Key::Trigger, 40);
    assert!(m.tick(40 + 60_000), "menu time closes it");
    assert_eq!(m.focus(), Focus::Trigger, "menu time: unchanged");
    for k in [
        Key::Mode,
        Key::Auto,
        Key::RunStop,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Shot,
        Key::UpDown,
    ] {
        m.key(k, 100_000);
        assert_eq!(m.focus(), Focus::Trigger, "{k:?}: unchanged");
    }
    m.key(Key::Chan, 110_000);
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch1));
    m.key(Key::Chan, 110_010);
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch2));
    m.key(Key::Return, 110_020);
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch2));
    m.key(Key::Save, 110_030); // another menu: not a focus row
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch2));
}

#[test]
fn focus_cursor_rows_through_the_menu() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    m.key(Key::Measure, 10); // replaces the Trigger menu; the focus stays
    assert_eq!(m.focus(), Focus::Trigger);
    m.key(Key::F2, 20); // Cursor menu opened with Type None: unchanged
    assert_eq!(m.focus(), Focus::Trigger);
    assert_eq!(m.key(Key::F1, 30), Event::Set(Setting::CursorType, 1));
    assert_eq!(m.focus(), Focus::Cursor, "Type set != None");
    m.key(Key::Return, 40);
    m.key(Key::Return, 50);
    assert!(!m.is_open());
    assert_eq!(m.focus(), Focus::Cursor, "menu closed: the cursor lines keep the arrows");
    m.key(Key::Measure, 60);
    m.key(Key::F2, 70); // Cursor menu opened with Type != None
    assert_eq!(m.focus(), Focus::Cursor);
    m.key(Key::F1, 80); // CH1 V -> CH2 V
    m.key(Key::F1, 90); // -> Time
    assert_eq!(m.focus(), Focus::Cursor);
    assert_eq!(m.key(Key::F1, 100), Event::Set(Setting::CursorType, 0));
    assert_eq!(m.focus(), Focus::Trigger, "Type None while CURSOR: the focus before");
    // opened with Type != None from another focus
    m.set(Setting::CursorType, 1);
    m.key(Key::Hor, 110);
    m.key(Key::Measure, 120);
    assert_eq!(m.focus(), Focus::Horizontal);
    m.key(Key::F2, 130);
    assert_eq!(m.focus(), Focus::Cursor, "Cursor menu opened, Type != None");
}

#[test]
fn focus_fft_switch_from_outside_the_menu() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    m.fft_switched(true);
    assert_eq!(m.focus(), Focus::Fft);
    m.fft_switched(false);
    assert_eq!(m.focus(), Focus::Horizontal, "FFT Off: the focus before");
}

/// FFT on, Cursor Type on, FFT off, Type None: the focus is not FFT.
#[test]
fn focus_fft_on_cursor_type_on_fft_off_type_none_is_not_fft() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    m.fft_switched(true);
    m.key(Key::Measure, 10);
    m.key(Key::F2, 20);
    assert_eq!(m.key(Key::F1, 30), Event::Set(Setting::CursorType, 1));
    assert_eq!(m.focus(), Focus::Cursor);
    m.fft_switched(false);
    assert_eq!(m.focus(), Focus::Cursor);
    m.key(Key::F1, 40);
    m.key(Key::F1, 50);
    assert_eq!(m.key(Key::F1, 60), Event::Set(Setting::CursorType, 0));
    assert_ne!(m.focus(), Focus::Fft);
    assert_eq!(m.focus(), Focus::Channel(ChannelId::Ch1));
}

/// Render: the open Type list is a 78-px column over F3 (the 12 types and Clear all), the
/// highlighted entry on the look's select fill, a filled 7 x 7 square for a checked type and a
/// hollow one for an unchecked type, in the entry's ink; closed = no column.
#[test]
fn type_list_popup_draws_checks() {
    use Key::*;
    // per look: entry 0's first row, the column fill, the ink of the entries off the highlight
    let (row0, fill, ink) = (28, crate::carbon::SURFACE, crate::carbon::GREY2);
    let mut m = Menu::new();
    press(&mut m, &[Measure, F1]);
    let closed = bar(&m);
    assert_ne!(closed.get(170, 100), fill, "no popup before the first press");
    press(&mut m, &[F3, F3]); // open, check Freq; the highlight moves to Period
    let f = bar(&m);
    let at = |x: i32, y: i32| f.get(x as usize, y as usize);
    // entry k spans rows row0 + 12k ..= row0 + 12k + 11; the square sits at cols 165..171, rows
    // +2..+8
    assert_eq!(at(168, row0 + 2 + 3), ink, "Freq checked: filled square in the entry ink");
    assert_eq!(
        at(168, row0 + 12 + 2 + 3),
        crate::look::SELECT_FILL,
        "Period (highlighted): hollow square, select fill"
    );
    assert_eq!(
        at(165, row0 + 12 + 2 + 3),
        crate::look::SELECT_INK,
        "Period: square frame in the highlighted ink"
    );
    assert_eq!(at(168, row0 + 24 + 2 + 3), fill, "Amp unchecked: hollow, the column fill inside");
    assert_eq!(at(165, row0 + 24 + 2 + 3), ink, "Amp: square frame in the entry ink");
}

/// CH1, F4 (page 2), F2 sets Math = A+B and the reply says so (Reapply), not "Set(Ch1Switch, 0)"
/// (that read as CH1 switched; Ch1Switch 0 = On); Switch is untouched, a second F2 goes to the next
/// Math option.
#[test]
fn ch1_f4_f2_sets_math_and_replies_reapply_not_a_channel_switch() {
    let mut m = Menu::new();
    let switch = m.get(Setting::Ch1Switch);
    assert_eq!(m.key(Key::Ch1, 0), Event::Redraw);
    assert_eq!(m.key(Key::F4, 0), Event::Redraw);
    assert_eq!(m.current().unwrap().1, 1, "F4 on CH1 page 1 = page 2 (Bandwidth, Math, Invert)");
    assert_eq!(m.user.math(), 0);
    assert_eq!(m.key(Key::F2, 0), Event::Reapply);
    assert_eq!(scope_core::chan_math::MATH_OPTIONS[m.user.math() as usize], "A+B");
    assert_eq!(m.get(Setting::Ch1Switch), switch, "CH1 Switch is not what F2 acted on");
    assert_eq!(m.key(Key::F2, 0), Event::Reapply);
    assert_eq!(scope_core::chan_math::MATH_OPTIONS[m.user.math() as usize], "A-B");
}

/// CH page 2 F3 = Invert Off / On per channel (runtime only): each press toggles that channel's bit
/// and re-applies the menu (a no-change Set); the user Setup's channel takes it (`put_choices` sets
/// `Setup.ch[i].invert`, which the front end reads); the saved values do not change.
#[test]
fn ch_page2_invert_toggles_the_channel_and_reaches_the_setup() {
    let mut m = Menu::new();
    let saved = m.values();
    m.key(Key::Ch2, 0);
    m.key(Key::F4, 0);
    assert_eq!(m.current().unwrap().1, 1, "CH2 page 2");
    assert_eq!(m.key(Key::F3, 0), Event::Reapply, "re-apply");
    assert_eq!((m.user.invert(ChannelId::Ch1), m.user.invert(ChannelId::Ch2)), (0, 1));
    let mut s = scope_core::setup::Setup::default();
    scope_core::user::put_choices(&mut s, &m.user.acq_choices());
    assert_eq!((s.ch[0].invert, s.ch[1].invert), (false, true));
    assert_eq!(m.values(), saved, "not in the saved record");
    m.key(Key::F3, 0);
    assert_eq!(m.user.invert(ChannelId::Ch2), 0, "second press = Off");
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 0);
    m.key(Key::F3, 0);
    assert_eq!((m.user.invert(ChannelId::Ch1), m.user.invert(ChannelId::Ch2)), (1, 0));
}

/// HOR page 2 F3 = Hold Normal / Average / Envelope / Persist / Mask, runtime only: each press
/// steps the option (a redraw; the fw reads it at every take-run start), the slot shows it, the
/// saved values do not change.
#[test]
fn hor_page2_hold_steps_the_mode() {
    let mut m = Menu::new();
    let saved = m.values();
    m.key(Key::Hor, 0);
    m.key(Key::F4, 0);
    assert_eq!(m.current().unwrap().1, 1, "HOR page 2");
    assert_eq!(m.user.hold(), 0, "Normal at power-on");
    let names = ["Normal", "Average", "Envelope", "Persist", "Mask"];
    for want in [1u8, 2, 3, 4, 0] {
        assert_eq!(m.key(Key::F3, 0), Event::Redraw);
        assert_eq!(m.user.hold(), want);
        // the slot's own list and the option it shows
        let (_, shown, entries) = bar_view(&m).peek_shown().expect("the peek list");
        assert_eq!((shown, entries[shown as usize]), (want, names[want as usize]));
    }
    m.key(Key::F3, 0);
    assert_eq!(scope_core::hold::HOLD_OPTIONS[m.user.hold() as usize], "Average");
    assert_eq!(m.values(), saved, "not in the saved record");
}

/// Hold is refused while the FFT view shows CH1+CH2 (both lanes are the spectra), noted on the Hold
/// item; it steps again after the view leaves CH1+CH2; turning CH1+CH2 on switches a Hold mode in
/// force to Normal (noted).
#[test]
fn hold_refused_while_the_fft_shows_both_channels() {
    use scope_core::fft::MenuItem;
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    m.key(Key::F4, 0);
    m.store_view(&scope_core::fft::Fft {
        on: true,
        source: scope_core::fft::Source::Both { next_ch2: false },
        ..scope_core::fft::Fft::DEFAULT
    });
    assert_eq!(m.key(Key::F3, 0), Event::Redraw);
    assert_eq!(m.user.hold(), 0, "refused");
    assert_eq!(m.note(Act::Hold), Some("FFT CH1+2"));
    m.store_view(&scope_core::fft::Fft {
        on: true,
        source: scope_core::fft::Source::Ch2,
        ..scope_core::fft::Fft::DEFAULT
    });
    assert_eq!(m.key(Key::F3, 0), Event::Redraw);
    assert_eq!(m.user.hold(), 1, "FFT CH2 only: Hold steps");
    // FFT On with Source CH1+CH2 ends the Hold mode
    m.store_view(&scope_core::fft::Fft {
        on: false,
        source: scope_core::fft::Source::Both { next_ch2: false },
        ..scope_core::fft::Fft::DEFAULT
    });
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    assert_eq!(m.key(Key::F1, 0), Event::Fft(MenuItem::OnOff));
    assert_eq!((m.user.hold(), m.note(Act::Lane1)), (0, Some("Hold off")));
}

/// A Source step to CH1+CH2 that ends a Hold mode says so on the page it was made on.
#[test]
fn an_fft_source_step_that_ends_hold_is_noted_on_the_fft_page() {
    use scope_core::fft::{Fft, MenuItem, Source};
    let step = |hold| {
        let mut m = Menu::new();
        m.user.set_hold(hold);
        m.store_view(&Fft { on: true, source: Source::Ch2, ..Fft::DEFAULT });
        m.key(Key::Measure, 0);
        m.key(Key::F3, 0);
        assert_eq!(m.key(Key::F2, 0), Event::Fft(MenuItem::Source));
        assert_eq!((MenuItem::Source.get(m.options()), m.user.hold()), (3, 0));
        crate::tests::image(|b| draw(b, &bar_view(&m)))
    };
    assert!(step(1).as_bytes() != step(0).as_bytes(), "no note of the Hold mode that ended");
}

/// Source Math -> CH1+CH2 while the view is on: the FFT leaves the Math stream, so it takes lane 1
/// from Math, and both lanes from a Hold mode. While the view is off the Source step changes
/// neither.
#[test]
fn fft_source_leaving_math_switches_math_off() {
    use scope_core::fft::{Fft, MenuItem, Source};
    for on in [true, false] {
        let mut m = Menu::new();
        m.user.set_math(1);
        m.user.set_hold(1);
        m.store_view(&Fft { on, source: Source::Math, ..Fft::DEFAULT });
        m.key(Key::Measure, 0);
        m.key(Key::F3, 0);
        assert_eq!(m.key(Key::F2, 0), Event::Fft(MenuItem::Source));
        assert_eq!(MenuItem::Source.get(m.options()), 3);
        assert_eq!(
            (m.user.math(), m.user.hold()),
            if on { (0, 0) } else { (1, 1) },
            "view on: {on}"
        );
        let want = if on { Some("Math+Hld off") } else { None };
        assert_eq!(m.note(Act::Lane1), want, "one note names Math and Hold (on: {on})");
        assert_eq!(m.note(Act::Hold), None, "no second note over it");
    }
}

/// The On press of FFT CH1+CH2 with Math and Hold on ends both: one Lane1 note names both,
/// it shows on the On item of Measure > FFT and fits the box.
#[test]
fn fft_both_on_ends_math_and_hold_with_one_visible_note() {
    use scope_core::fft::{Fft, MenuItem, Source};
    let mut m = Menu::new();
    m.user.set_math(1);
    m.user.set_hold(1);
    m.store_view(&Fft { on: false, source: Source::Both { next_ch2: false }, ..Fft::DEFAULT });
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    assert_eq!(m.key(Key::F1, 0), Event::Fft(MenuItem::OnOff));
    assert_eq!((m.user.math(), m.user.hold()), (0, 0));
    let note = m.note(Act::Lane1);
    assert_eq!(note, Some("Math+Hld off"));
    assert!(crate::draw::text_width(note.unwrap()) <= 76, "fits the 76 px box");
    // Trend plus Hold
    let mut m = Menu::new();
    m.user.set_trend(true);
    m.user.set_hold(1);
    m.store_view(&Fft { on: false, source: Source::Both { next_ch2: false }, ..Fft::DEFAULT });
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.note(Act::Lane1), Some("Trnd+Hld off"));
    assert!(crate::draw::text_width("Trnd+Hld off") <= 76);
}

/// Source CH2 -> Math while the view is on: the FFT shows the Math stream, so Math stays on.
#[test]
fn fft_source_entering_math_keeps_math_on() {
    use scope_core::fft::{Fft, MenuItem, Source};
    let mut m = Menu::new();
    m.user.set_math(1);
    m.store_view(&Fft { on: true, source: Source::Ch2, ..Fft::DEFAULT });
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    assert_eq!(m.key(Key::F2, 0), Event::Fft(MenuItem::Source));
    assert_eq!((MenuItem::Source.get(m.options()), m.user.math()), (2, 1));
    assert_eq!(m.note(Act::Lane1), None);
}

/// Measure > Auto F4 = Trend Off / On (runtime only): the slot shows it, the saved values do not
/// change, and lane 1 has one owner (Trend on = Math off, noted on the slot).
#[test]
fn measure_auto_f4_trend_toggles_and_takes_lane1() {
    let mut m = Menu::new();
    let saved = m.values();
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.current().map(|(d, _)| d.name), Some(MEASURE_AUTO.name));
    assert!(!m.user.trend(), "Off at power-on");
    assert_eq!(m.key(Key::F4, 0), Event::Redraw);
    assert!(m.user.trend());
    assert_eq!(m.key(Key::F4, 0), Event::Redraw);
    assert!(!m.user.trend());
    m.user.set_math(1);
    assert_eq!(m.key(Key::F4, 0), Event::Reapply);
    assert!(m.user.trend() && m.user.math() == 0, "Trend on switched Math off");
    assert_eq!(m.note(Act::Lane1), Some("Math off"));
    assert_eq!(m.values(), saved, "not in the saved record");
}

/// Lane 1 owners from the menu state (at most one of Trend / the FFT view / Math; the FFT view of
/// the Math stream is the Math owner's view, so it counts with Math).
fn lane1_owners(m: &Menu) -> (bool, bool, bool) {
    let fft_on = scope_core::fft::MenuItem::OnOff.get(m.options()) == 1;
    (
        m.user.trend(),
        fft_on,
        m.user.math() != 0 && !(fft_on && scope_core::fft::MenuItem::Source.get(m.options()) == 2),
    )
}

/// From the legal state FFT view of the Math stream (FFT on, Source Math, Math on), Trend On takes
/// lane 1 from both: Math off AND the FFT view off (the early return after Math off left Trend and
/// FFT both on).
#[test]
fn trend_on_from_fft_of_math_takes_lane1_from_both() {
    use scope_core::fft::{Fft, MenuItem};
    let mut m = Menu::new();
    m.user.set_math(1);
    m.store_view(&Fft { on: true, source: scope_core::fft::Source::Math, ..Fft::DEFAULT });
    assert_eq!(lane1_owners(&m), (false, true, false), "legal start: FFT of Math");
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0); // Auto page: F4 = Trend
    assert_eq!(m.key(Key::F4, 0), Event::Fft(MenuItem::OnOff), "the FFT view is pressed off");
    assert!(m.user.trend());
    assert_eq!(m.user.math(), 0, "Math off");
    assert_eq!(MenuItem::OnOff.get(m.options()), 0, "FFT off");
    assert_eq!(m.note(Act::Lane1), Some("FFT off"));
    assert_eq!(MenuItem::Source.get(m.options()), 0, "the Math source went to CH1 with Math off");
}

/// (plain paths of the same helper): Trend On over Math only, over an FFT of a channel only, and
/// every owner switch leaves exactly one owner.
#[test]
fn lane1_has_one_owner_on_every_path() {
    use scope_core::fft::{Fft, MenuItem};
    let mut m = Menu::new();
    m.user.set_math(2);
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.key(Key::F4, 0), Event::Reapply);
    assert_eq!(lane1_owners(&m), (true, false, false));
    // FFT On takes Trend
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    assert_eq!(m.key(Key::F1, 0), Event::Fft(MenuItem::OnOff));
    assert_eq!(lane1_owners(&m), (false, true, false));
    // Trend On takes the FFT of CH1
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.key(Key::F4, 0), Event::Fft(MenuItem::OnOff));
    assert_eq!(lane1_owners(&m), (true, false, false));
    // Math On takes Trend; then FFT On takes Math
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 0);
    m.key(Key::F2, 0);
    assert_eq!(lane1_owners(&m), (false, false, true));
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    m.key(Key::F1, 0);
    assert_eq!(lane1_owners(&m), (false, true, false));
    let _ = Fft::DEFAULT;
}

/// Math -> Off while the FFT shows the Math stream: the FFT source is redirected to CH1 (the FFT of
/// Math needs the Math trace), the FFT stays on a channel; one owner.
#[test]
fn math_off_redirects_the_fft_math_source() {
    use scope_core::fft::{Fft, MenuItem};
    let mut m = Menu::new();
    m.user.set_math(5); // LPF2, the last option: the next press = Off
    m.store_view(&Fft { on: true, source: scope_core::fft::Source::Math, ..Fft::DEFAULT });
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 0);
    m.key(Key::F2, 0);
    assert_eq!(m.user.math(), 0);
    assert_eq!(MenuItem::Source.get(m.options()), 0, "Source Math -> CH1");
    assert_eq!(MenuItem::OnOff.get(m.options()), 1, "the FFT stays on");
    assert_eq!(m.note(Act::Lane1), Some("FFT CH1"));
}

/// FFT Source skips Math while the Math item is off (CH1 -> CH2 -> CH1+CH2 -> CH1); with Math on it
/// cycles through Math.
#[test]
fn fft_source_skips_math_while_math_is_off() {
    use scope_core::fft::MenuItem;
    let mut m = Menu::new();
    m.key(Key::Measure, 0);
    m.key(Key::F3, 0);
    let mut seen = std::vec::Vec::new();
    for _ in 0..4 {
        m.key(Key::F2, 0);
        seen.push(MenuItem::Source.get(m.options()));
    }
    assert_eq!(seen, [1, 3, 0, 1], "no Math (2) with Math off");
    m.user.set_math(1);
    m.fft = MenuItem::Source.with_option(m.fft, 1);
    m.key(Key::F2, 0);
    assert_eq!(MenuItem::Source.get(m.options()), 2, "Math on: the Math source is offered");
}

/// Hold = Mask shows "On fail" (Count / Stop) in HOR page 2 F1 in place of Hor Center (the page has
/// no free slot), F3 stays Hold; F1 toggles the runtime-only choice; leaving Mask brings Hor Center
/// back.
#[test]
fn hor_page2_on_fail_shows_only_while_hold_is_mask() {
    let titles = |m: &Menu| {
        let (def, page) = m.current().unwrap();
        shown_page_for(def, page, &m.user).map(|i| match i {
            Item::Field { title, .. } | Item::Action { title, .. } | Item::Choice { title, .. } => {
                title
            }
            _ => "-",
        })
    };
    let mut m = Menu::new();
    let saved = m.values();
    m.key(Key::Hor, 0);
    m.key(Key::F4, 0);
    assert_eq!(titles(&m), ["Hor", "Counter", "Hold", "-"]);
    for _ in 0..4 {
        m.key(Key::F3, 0);
    }
    assert_eq!(scope_core::hold::HOLD_OPTIONS[m.user.hold() as usize], "Mask");
    assert_eq!(titles(&m), ["On fail", "Counter", "Hold", "-"]);
    assert!(!m.user.on_fail_stop(), "Count at power-on");
    assert_eq!(m.key(Key::F1, 0), Event::Redraw);
    assert!(m.user.on_fail_stop());
    assert_eq!(m.key(Key::F1, 0), Event::Redraw);
    assert!(!m.user.on_fail_stop());
    m.key(Key::F1, 0);
    assert_eq!(m.values(), saved, "not in the saved record");
    m.key(Key::F3, 0); // Mask -> Normal
    assert_eq!(titles(&m), ["Hor", "Counter", "Hold", "-"]);
    assert_eq!(m.key(Key::F1, 0), Event::Do(Act::HorCenter), "Hor Center acts again");
}

/// Save > File with Type Log csv: F1 Type, F2 File no. (LOG<n>), F3 Interval (1 s / 10 s / 60 s),
/// F4 Start; while the log runs F4 reads Stop; Source is not shown.
#[test]
fn save_file_log_csv_page_has_interval_and_start_stop() {
    let mut m = Menu::new();
    m.key(Key::Save, 0);
    m.key(Key::F3, 10); // File
    assert_eq!(m.key(Key::F1, 1000), Event::Set(Setting::FileKind, 1), "Type -> Image");
    assert_eq!(m.key(Key::F1, 1001), Event::Set(Setting::FileKind, 2), "Type -> Log csv");
    assert_eq!(m.key(Key::F2, 1002), Event::Set(Setting::FileNumber, 1), "File no. 2 = LOG2");
    assert_eq!(m.key(Key::F3, 2000), Event::Set(Setting::LogInterval, 1), "F3 = Interval 10 s");
    assert_eq!(m.key(Key::F3, 2001), Event::Set(Setting::LogInterval, 2), "60 s");
    assert_eq!(m.key(Key::F4, 2002), Event::Do(Act::LogStart), "F4 = Start");
    m.user.set_log_running(true);
    assert_eq!(m.key(Key::F4, 3000), Event::Do(Act::LogStop), "running: F4 = Stop");
    let page = shown_page_for(&SAVE_FILE, 0, &m.user);
    assert!(matches!(page[2], Item::Choice { title: "Interval", .. }));
    assert!(matches!(page[3], Item::Action { title: "Stop", .. }));
    m.set(Setting::FileKind, 0);
    assert!(
        matches!(shown_page_for(&SAVE_FILE, 0, &m.user)[3], Item::Action { title: "Save", .. }),
        "Wave: Save again"
    );
}

/// The titles of the five trigger items shown on TRIG pages 3 and 4 ("-" = no item), per type;
/// reached by the page key (key F4) from page 1.
fn trig_pages(m: &mut Menu) -> [std::vec::Vec<&'static str>; 2] {
    let t = |m: &Menu, page: u8| {
        shown_page_for(&TRIGGER, page, &m.user)
            .iter()
            .filter_map(|i| match i {
                Item::Choice { title, .. } => Some(*title),
                _ => None,
            })
            .collect::<std::vec::Vec<_>>()
    };
    [t(m, 2), t(m, 3)]
}

#[test]
fn trigger_pages_3_4_show_the_items_of_the_type() {
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    // Edge: no serial page, so the label counts four
    for (page, label) in [(1, "2/4"), (2, "3/4"), (3, "4/4"), (0, "1/4")] {
        m.key(Key::F4, 10);
        assert_eq!(m.current().unwrap().1, page, "F4 reaches page {}", page + 1);
        assert_eq!(page_label(&TRIGGER, page, &m.user), label);
    }
    // type -> (page 3, page 4)
    let want: [(&str, &[&str], &[&str]); 7] = [
        ("Edge", &["Mode"], &["Holdoff", "Qualifier"]),
        ("Pulse", &["Mode", "Cond", "Time"], &["Holdoff"]),
        ("Timeout", &["Mode", "Time"], &["Holdoff"]),
        ("Runt", &["Mode"], &["Band", "Holdoff"]),
        ("Slope", &["Mode", "Cond", "Time"], &["Band", "Holdoff"]),
        ("Window", &["Mode"], &["Band", "Holdoff"]),
        ("Serial", &["Mode"], &["Holdoff"]),
    ];
    assert_eq!(want.len(), TRIG_MODES.len());
    for (k, (name, p3, p4)) in want.iter().enumerate() {
        assert_eq!(TRIG_MODES[k], *name);
        m.set(Setting::TriggerType, k as u8);
        let [a, b] = trig_pages(&mut m);
        assert_eq!((a.as_slice(), b.as_slice()), (*p3, *p4), "type {name}");
    }
}

/// The page switch skips every page without a shown item and the label counts the reachable pages
/// only: Edge 1/4..4/4 (never the empty serial page), Serial 1/5..5/5.
#[test]
fn trigger_page_label_counts_reachable_pages() {
    let cycle = |m: &mut Menu| {
        m.key(Key::Trigger, 0);
        let mut seen = std::vec::Vec::new();
        for _ in 0..6 {
            let (def, page) = m.current().unwrap();
            assert!(page_reachable(def, page, &m.user), "never on an empty page: {page}");
            seen.push((page, page_label(def, page, &m.user)));
            m.key(Key::F4, 10);
        }
        seen
    };
    let mut m = Menu::new();
    assert_eq!(
        cycle(&mut m),
        [(0, "1/4"), (1, "2/4"), (2, "3/4"), (3, "4/4"), (0, "1/4"), (1, "2/4")]
    );
    let mut m = Menu::new();
    m.set(Setting::TriggerType, 6);
    assert_eq!(
        cycle(&mut m),
        [(0, "1/5"), (1, "2/5"), (2, "3/5"), (3, "4/5"), (4, "5/5"), (0, "1/5")]
    );
    // the other menus keep their static page counts
    let mut m = Menu::new();
    m.key(Key::Hor, 0);
    let (def, _) = m.current().unwrap();
    assert_eq!(def.pages.len(), 3);
    assert_eq!([0, 1, 2].map(|p| page_label(def, p, &m.user)), ["1/3", "2/3", "3/3"]);
}

#[test]
fn trigger_option_lists_follow_the_tables() {
    use scope_core::acq::{TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES, trig_time_ns};
    let opts = |s: Setting| {
        let mut found = None;
        for item in TRIGGER.pages.iter().flatten() {
            if let Item::Choice { setting, options, .. } = *item {
                if setting == s {
                    found = Some(options);
                }
            }
        }
        found.unwrap()
    };
    assert_eq!(opts(Setting::TriggerType).len(), scope_core::acq::TrigKind::Serial as usize + 1);
    assert_eq!(opts(Setting::TriggerCondition).len(), 2);
    assert_eq!(opts(Setting::TriggerTime).len(), TRIG_TIMES);
    assert_eq!(opts(Setting::TriggerBand).len(), TRIG_BANDS);
    assert_eq!(opts(Setting::TriggerHoldoff).len(), TRIG_HOLDOFFS);
    // Number + unit with no gap (`note::UNIT_GAP`)
    assert_eq!(opts(Setting::TriggerTime)[0], "20ns");
    assert_eq!(opts(Setting::TriggerTime)[2], "100ns");
    // The micro is the prefix of `main_chrome::CHROME_PREFIX`: "μ"
    assert_eq!(opts(Setting::TriggerTime)[5], "1μs");
    assert_eq!(opts(Setting::TriggerTime)[TRIG_TIMES - 1], "20s");
    assert_eq!(opts(Setting::TriggerBand), ["0.5div", "1div", "2div", "4div"]);
    let (gap, micro_s) = ("", "μs");
    assert_eq!(opts(Setting::TriggerHoldoff)[0], "Off");
    let t500us = (0..TRIG_TIMES).position(|i| trig_time_ns(i) == 500_000).unwrap();
    assert_eq!(opts(Setting::TriggerHoldoff)[t500us + 1], "500μs");
    for i in 0..TRIG_TIMES {
        let ns = trig_time_ns(i);
        let (v, unit) = if ns < 1_000 {
            (ns, "ns")
        } else if ns < 1_000_000 {
            (ns / 1_000, micro_s)
        } else if ns < 1_000_000_000 {
            (ns / 1_000_000, "ms")
        } else {
            (ns / 1_000_000_000, "s")
        };
        assert_eq!(opts(Setting::TriggerTime)[i], std::format!("{v}{gap}{unit}"), "time {i}");
        assert_eq!(
            opts(Setting::TriggerHoldoff)[i + 1],
            opts(Setting::TriggerTime)[i],
            "holdoff {}",
            i + 1
        );
    }
    // each item steps through all its options and wraps (a Choice press)
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    m.set(Setting::TriggerType, 4);
    for _ in 0..2 {
        m.key(Key::F4, 10);
    }
    assert_eq!(m.key(Key::F2, 20), Event::Set(Setting::TriggerCondition, 1));
    assert_eq!(m.key(Key::F3, 30), Event::Set(Setting::TriggerTime, 1));
    m.key(Key::F4, 40);
    assert_eq!(m.key(Key::F1, 50), Event::Set(Setting::TriggerBand, 1));
    assert_eq!(m.key(Key::F2, 60), Event::Set(Setting::TriggerHoldoff, 1));
    m.set(Setting::TriggerHoldoff, TRIG_HOLDOFFS as u8 - 1);
    assert_eq!(m.key(Key::F2, 70), Event::Set(Setting::TriggerHoldoff, 0), "wraps");
}

/// Mode Serial = TRIG page 5 "Serial": its pages follow the protocol (labels
/// CAN Std Data Off 1/2, CAN Ext Data On 1/5, I2C Data On 1/3); the digits, ID Ext, Data and R/W
/// make the Setup's serial value (0 in every other mode); Next skips page 5 in every other mode;
/// the mode is refused (stored Edge) for I2C / SPI unless both channels are on.
#[test]
fn trigger_serial_page_value_and_refusals() {
    use scope_core::decode::menu::{Protocol, with_protocol};
    use scope_core::serial_rows::SerialValue;
    let label = |m: &Menu| page_label(&TRIG_SERIAL, 0, &m.user);
    let proto = |m: &mut Menu, p: Protocol| m.user.set_decode(with_protocol(m.user.decode(), p));
    let mut m = Menu::new();
    m.set(Setting::TriggerType, 6);
    assert_eq!(m.values()[Setting::TriggerType as usize], 6, "UART: no second channel");
    proto(&mut m, Protocol::Can);
    assert_eq!(label(&m), "1/2", "CAN Std Data Off");
    for (s, v) in
        [(Setting::TriggerDigit2, 1), (Setting::TriggerDigit1, 0), (Setting::TriggerDigit0, 0xA)]
    {
        m.set(s, v);
    }
    let c = m.user.choices();
    assert_eq!(
        (c.trig_qual.kind, c.trig_qual.serial(), c.trig_decode.get()),
        (scope_core::acq::TrigKind::Serial, 0x10A, m.user.decode())
    );
    for (s, v) in [
        (Setting::TriggerIdExt, 1),
        (Setting::TriggerDataOn, 1),
        (Setting::TriggerDigit7, 1),
        (Setting::TriggerDigit6, 2),
    ] {
        m.set(s, v);
    }
    for (s, v) in [
        (Setting::TriggerDigit5, 3),
        (Setting::TriggerDigit4, 4),
        (Setting::TriggerDigit3, 5),
        (Setting::TriggerByteHi, 5),
        (Setting::TriggerByteLo, 0xA),
    ] {
        m.set(s, v);
    }
    assert_eq!(label(&m), "1/5", "CAN Ext Data On");
    assert_eq!(
        m.user.choices().trig_qual.serial_value(),
        SerialValue {
            id: 0x1234_510A,
            ext: true,
            data: Some(0x5A),
            rw: scope_core::acq::ReadWrite::Either
        }
    );
    proto(&mut m, Protocol::I2c);
    m.set(Setting::TriggerRw, 2);
    assert_eq!(label(&m), "1/3", "I2C Data On: Protocol R/W Data; Digit 1 / 0; Data hi / lo");
    assert_eq!(shown_page_for(&TRIG_SERIAL, 0, &m.user)[1], TRIG_RW);
    assert_eq!(
        m.user.choices().trig_qual.serial_value(),
        SerialValue {
            id: 0x0A,
            ext: false,
            data: Some(0x5A),
            rw: scope_core::acq::ReadWrite::Read
        },
        "7-bit address"
    );
    proto(&mut m, Protocol::Can);
    assert_eq!(m.values()[Setting::TriggerType as usize], 6, "CAN");
    // Next reaches page 5 in Mode Serial, skips it otherwise
    m.key(Key::Trigger, 0);
    for page in [1, 2, 3, 4, 0] {
        m.key(Key::F4, 10);
        assert_eq!(m.current().unwrap().1, page);
    }
    m.set(Setting::TriggerType, 0);
    assert_eq!(m.user.choices().trig_qual.serial(), 0, "other modes: no value in the Setup");
    for page in [1, 2, 3, 0] {
        m.key(Key::F4, 10);
        assert_eq!(m.current().unwrap().1, page);
    }
    // refusals: I2C / SPI with one channel off
    let mut m = Menu::new();
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::I2c));
    m.set(Setting::TriggerType, 6);
    assert_eq!(m.values()[Setting::TriggerType as usize], 6, "both channels on");
    m.set(Setting::Ch2Switch, 1);
    assert_eq!(m.values()[Setting::TriggerType as usize], 0, "channel 2 off: refused");
}

/// The Digit rows of the serial trigger show the ID the trigger matches, for each value the menu
/// lets the user set: the lowest value whose rows are the rows of the trigger's ID (UART with 7
/// data bits matches the low 7 bits of the byte, LIN the 6-bit ID, CAN the 11-bit ID).
#[test]
fn the_shown_serial_trigger_digits_are_the_id_the_trigger_matches() {
    use Setting::{TriggerDigit0, TriggerDigit1, TriggerDigit2, TriggerType};
    use scope_core::decode::menu::{DecodeOptions, Protocol, with_protocol};
    use scope_core::decode::uart::Bits;
    use scope_core::serial_rows::serial_rows;
    let mut wrong = std::vec::Vec::new();
    // `top` = the largest value the protocol's ID can hold (a literal): every value up to it is
    // kept as set
    for (p, bits, digits, top) in [
        (Protocol::Can, Bits::Eight, 3, 0x7FFu32),
        (Protocol::I2c, Bits::Eight, 2, 0x7F),
        (Protocol::Lin, Bits::Eight, 2, 0x3F),
        (Protocol::Uart, Bits::Eight, 2, 0xFF),
        (Protocol::Uart, Bits::Seven, 2, 0x7F),
        (Protocol::Spi, Bits::Eight, 2, 0xFF),
    ] {
        let mut m = Menu::new();
        m.set(TriggerType, 6);
        let d = with_protocol(m.user.decode(), p);
        m.user.set_decode(DecodeOptions { bits, ..d });
        let decode = m.user.decode();
        let rows = |id: u32| serial_rows(decode, id as u16);
        let all: std::vec::Vec<_> = (0..1u32 << (4 * digits)).map(rows).collect();
        let differ: std::vec::Vec<(u32, u32)> = (0..1u32 << (4 * digits))
            .filter_map(|n| {
                for (k, s) in [TriggerDigit0, TriggerDigit1, TriggerDigit2]
                    .into_iter()
                    .enumerate()
                    .take(digits)
                {
                    m.set(s, (n >> (4 * k) & 15) as u8);
                }
                let v = m.values();
                let shown = u32::from(v[TriggerDigit0 as usize])
                    | u32::from(v[TriggerDigit1 as usize]) << 4
                    | if digits == 3 { u32::from(v[TriggerDigit2 as usize]) << 8 } else { 0 };
                let c = m.user.choices();
                assert_eq!(c.trig_qual.kind, scope_core::acq::TrigKind::Serial, "{p:?}");
                let id = c.trig_qual.serial_value().id;
                // the ID whose rows the trigger programs (LIN: 6 ID bits, UART 7 bits: 7)
                let matched = (0..all.len()).find(|&n| all[n] == rows(id)).unwrap() as u32;
                // a value inside the ID's range is shown as it was set (a clamp that clears digits
                // fails here)
                let kept = n > top || shown == n;
                (shown != matched || !kept).then_some((shown, matched))
            })
            .collect();
        if let Some(&(shown, matched)) = differ.first() {
            wrong.push(std::format!(
                "{p:?} {bits:?}: {shown:X} shown, {matched:X} matched, {} IDs",
                differ.len()
            ));
        }
    }
    assert_eq!(wrong, [""; 0]);
}

/// A protocol press in Mode Serial changes the trigger's Setup, so its event makes the app apply
/// the menu (also when the new protocol cannot run and Mode falls back to Edge); in another mode it
/// is a redraw only.
#[test]
fn protocol_press_applies_a_serial_trigger() {
    let on_protocol_item = || {
        let mut m = Menu::new();
        m.set(Setting::TriggerType, 6);
        m.key(Key::Trigger, 0);
        for _ in 0..4 {
            m.key(Key::F4, 10);
        }
        m.key(Key::F1, 15);
        assert!(core::ptr::eq(m.current().unwrap().0, &raw const TRIG_SERIAL));
        m
    };
    let mut m = on_protocol_item();
    let before = m.user.choices().trig_decode.get();
    assert_eq!(m.key(Key::F1, 20), Event::Reapply);
    assert_ne!(m.user.choices().trig_decode.get(), before, "the Setup holds the new protocol");
    let mut m = on_protocol_item();
    m.set(Setting::Ch2Switch, 1);
    assert_eq!(m.key(Key::F1, 20), Event::Reapply, "UART -> I2C with one channel");
    assert_eq!(m.values()[Setting::TriggerType as usize], 0, "falls back to Edge");
    assert_eq!(m.key(Key::F1, 30), Event::Redraw, "Edge does not use the protocol");
}

/// Every act that puts a file, a REF or a setting slot on the drive takes the fw's battery /
/// host-write guard.
#[test]
fn every_save_and_export_act_writes_the_drive() {
    for &a in Act::ALL {
        let n = a.name();
        let saves = n.starts_with("Save")
            || n.ends_with("Export")
            || matches!(a, Act::LogStart | Act::FactorySetting | Act::Restore);
        assert_eq!(a.writes_drive(), saves, "{n}");
    }
}

/// A step of Length, Acquisition, Mode or a channel Switch names the stored value in its event,
/// whatever the other choices refuse, and never stays on the entry it left.
#[test]
fn step_event_carries_the_stored_value() {
    use scope_core::decode::menu::{Protocol, with_protocol};
    let steps: [(Setting, &[Key]); 5] = [
        (Setting::Ch1Switch, &[Key::Ch1, Key::F1]),
        (Setting::Ch2Switch, &[Key::Ch2, Key::F1]),
        (Setting::Acquisition, &[Key::Hor, Key::F1]),
        (Setting::RecordLength, &[Key::Hor, Key::F2]),
        (Setting::TriggerType, &[Key::Trigger, Key::F4, Key::F4, Key::F1]),
    ];
    for case in 0..64u8 {
        let bit = |n: u8| case >> n & 1;
        for (setting, keys) in steps {
            let mut m = Menu::new();
            m.user.set_decode(with_protocol(
                m.user.decode(),
                if bit(0) == 1 { Protocol::I2c } else { Protocol::Uart },
            ));
            m.set(Setting::Ch1Switch, bit(1));
            m.set(Setting::Ch2Switch, bit(2));
            m.set(Setting::Acquisition, bit(3));
            m.user.set_math(bit(4));
            m.user.set_hold(bit(5));
            for &k in &keys[..keys.len() - 1] {
                m.key(k, 0);
            }
            for t in 0..18 {
                let before = m.user.get(setting);
                // both directions past every entry (the peek list takes Up)
                let key = if t >= 9 { Key::Up } else { keys[keys.len() - 1] };
                let ev = m.key(key, 10 + t);
                let stored = m.user.get(setting);
                assert_eq!(ev, Event::Set(setting, stored), "case {case} step {t}");
                assert_ne!(stored, before, "case {case} step {t}: {setting:?} moves");
            }
        }
    }
}

/// Mode Serial that cannot run (I2C with one channel) is skipped by both step directions; the event
/// names the stored value.
#[test]
fn mode_step_skips_a_refused_serial() {
    use scope_core::decode::menu::{Protocol, with_protocol};
    let mut m = Menu::new();
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::I2c));
    m.set(Setting::Ch2Switch, 1);
    m.key(Key::Trigger, 0);
    m.key(Key::F4, 1);
    m.key(Key::F4, 2);
    let n = scope_core::acq::TrigKind::Serial as u8;
    for want in (1..n).chain([0]) {
        assert_eq!(m.key(Key::F1, 10), Event::Set(Setting::TriggerType, want));
        assert_eq!(m.values()[Setting::TriggerType as usize], want);
    }
    for want in (0..n).rev() {
        assert_eq!(m.key(Key::Up, 20), Event::Set(Setting::TriggerType, want));
        assert_eq!(m.values()[Setting::TriggerType as usize], want);
    }
}

/// Mode Serial shows the "Serial" sub menu on TRIG page 5 (F1; no other mode shows it); its page 1
/// starts with Protocol and every page keeps Next on F4 in every protocol; a Protocol press writes
/// the decode protocol bits only: with decode Off the on bit stays clear (the trigger reads the
/// protocol, the Decode menu stays the Off one), with decode On the Decode menu is the new
/// protocol's.
#[test]
fn trigger_protocol_item_sets_the_decode_protocol_bits() {
    use scope_core::decode::menu::{DecodeItem, Protocol};
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    let shown = |m: &Menu| shown_page_for(&TRIGGER, TRIG_SERIAL_PAGE, &m.user);
    assert_eq!(shown(&m)[0], Item::Empty, "no Serial outside Mode Serial");
    m.set(Setting::TriggerType, 6);
    for _ in 0..4 {
        m.key(Key::F4, 10);
    }
    assert_eq!(m.current().unwrap().1, TRIG_SERIAL_PAGE);
    assert!(matches!(
        shown(&m),
        [Item::Sub { title: "Serial", .. }, Item::Empty, Item::Empty, Item::Next]
    ));
    let p4 = shown_page_for(&TRIGGER, TRIG_SERIAL_PAGE - 1, &m.user);
    assert!(
        matches!(p4, [Item::Choice { title: "Holdoff", .. }, Item::Empty, Item::Empty, Item::Next]),
        "{p4:?}"
    );
    for pr in Protocol::TRIGGER {
        m.user.set_decode(scope_core::decode::menu::with_protocol(m.user.decode(), pr));
        assert_eq!(shown_page_for(&TRIG_SERIAL, 0, &m.user)[0], TRIG_PROTOCOL, "{pr:?}");
        for page in 0..TRIG_SERIAL.pages.len() as u8 {
            assert_eq!(shown_page_for(&TRIG_SERIAL, page, &m.user)[3], Item::Next, "{pr:?} {page}");
        }
        // page 1 per protocol: ID Std/Ext = CAN; R/W in ID's slot = I2C; Data = CAN / UART / I2C;
        // the rest re-packs
        let name = |i: Item| match i {
            Item::Empty => "-",
            Item::Choice { title, .. } => title,
            _ => "?",
        };
        let p1 = shown_page_for(&TRIG_SERIAL, 0, &m.user);
        let want = match pr {
            Protocol::Can => ["ID", "Data"],
            Protocol::I2c => ["R/W", "Data"],
            Protocol::Uart => ["Data", "-"],
            _ => ["-", "-"],
        };
        assert_eq!([name(p1[1]), name(p1[2])], want, "{pr:?}: Serial page 1");
        let p4 = shown_page_for(&TRIG_SERIAL, 3, &m.user);
        assert_eq!(
            matches!(p4[0], Item::Choice { title: "Digit 2", .. }),
            pr == Protocol::Can,
            "{pr:?}"
        );
    }
    m.key(Key::F1, 15);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const TRIG_SERIAL), "F1 opens Serial");
    m.user.set_decode(scope_core::decode::menu::with_protocol(m.user.decode(), Protocol::Uart));
    // decode Off: the protocol changes, the on bit stays clear, the Decode menu is the Off one
    assert!(!m.user.decode().on);
    for want in
        [Protocol::I2c, Protocol::Spi, Protocol::Can, Protocol::Lin, Protocol::Dmx, Protocol::Uart]
    {
        m.key(Key::F1, 20);
        assert_eq!(m.user.decode().protocol, want);
        assert!(!m.user.decode().on, "Decode still Off");
        assert_eq!(DecodeItem::Decode.get(m.user.decode()), 0);
        assert!(
            core::ptr::eq(
                decode_def(m.user.decode()),
                decode_def(scope_core::decode::menu::DEFAULT)
            ),
            "Off menu"
        );
    }
    // the option names are the protocols' own
    let Item::Field { options, .. } = TRIG_PROTOCOL else { panic!("Protocol is a field") };
    assert_eq!(options, Protocol::TRIGGER.map(Protocol::name));
    // decode On: the Decode menu follows the protocol
    m.user.set_decode(DecodeItem::Decode.put(m.user.decode(), 1));
    m.key(Key::F1, 30);
    assert_eq!(m.user.decode().protocol, Protocol::I2c);
    assert!(m.user.decode().on, "Decode still On");
    assert_eq!(DecodeItem::Decode.get(m.user.decode()), 2);
    assert!(core::ptr::eq(decode_def(m.user.decode()), decode_menu(Protocol::I2c)));
}

fn overlay_is(m: &Menu, def: &'static MenuDef) -> bool {
    matches!(m.current(), Some((d, 0)) if core::ptr::eq(d, def))
}

/// The System key opens the whole System menu as an overlay (DMM and GEN), F1 acts on its items
/// (Display sub), Return goes up and then closes, the same key closes; Mode closes (`Menu::close`).
#[test]
fn system_overlay_opens_acts_and_closes() {
    for gen_screen in [false, true] {
        let mut m = Menu::new();
        assert_eq!(
            m.overlay_key(Key::F1, 0, gen_screen),
            Event::Ignored,
            "no overlay: F1 is the mode screen's"
        );
        assert_eq!(m.overlay_key(Key::System, 10, gen_screen), Event::Redraw);
        assert!(overlay_is(&m, &SYSTEM));
        assert_eq!(m.overlay_key(Key::F1, 20, gen_screen), Event::Redraw, "F1 = Display submenu");
        assert!(overlay_is(&m, &SYSTEM_DISPLAY), "the Display submenu, page 1");
        let before = m.user.get(Setting::Brightness);
        assert!(
            matches!(m.overlay_key(Key::F1, 30, gen_screen), Event::Set(Setting::Brightness, _)),
            "F1 = Brightness item"
        );
        assert_ne!(m.user.get(Setting::Brightness), before);
        assert_eq!(m.overlay_key(Key::Return, 40, gen_screen), Event::Redraw);
        assert!(overlay_is(&m, &SYSTEM), "Return goes up one level");
        assert_eq!(m.overlay_key(Key::Return, 50, gen_screen), Event::Redraw);
        assert!(!m.is_open(), "Return on the top level closes");
        assert_eq!(m.overlay_key(Key::System, 60, gen_screen), Event::Redraw);
        assert_eq!(m.overlay_key(Key::System, 70, gen_screen), Event::Redraw);
        assert!(!m.is_open(), "the same key closes");
        m.overlay_key(Key::System, 80, gen_screen);
        m.close();
        assert!(!m.is_open(), "Mode closes it");
    }
}

/// Keys the overlay does not use are swallowed while it is open: the mode screen gets none and no
/// scope menu opens.
#[test]
fn overlay_swallows_other_keys() {
    let mut m = Menu::new();
    m.overlay_key(Key::System, 0, false);
    for key in [
        Key::Ch1,
        Key::Hor,
        Key::Measure,
        Key::Trigger,
        Key::Up,
        Key::Down,
        Key::Left,
        Key::Right,
        Key::Save,
        Key::Auto,
        Key::RunStop,
    ] {
        assert_eq!(m.overlay_key(key, 10, false), Event::Ignored, "{key:?}");
        assert!(
            overlay_is(&m, &SYSTEM),
            "{key:?} keeps the System overlay (DMM Save is the data log, not a menu)"
        );
    }
}

/// GEN Save overlay: only the file number (images) and the screenshot; Setting and Reference are
/// hidden; F4 = the Shot key's save; the Save key again or Return closes; System replaces it.
#[test]
fn gen_save_overlay_shows_file_number_and_screenshot_only() {
    let mut m = Menu::new();
    assert_eq!(m.overlay_key(Key::Save, 0, true), Event::Redraw);
    assert!(overlay_is(&m, &SAVE_GEN));
    let page = shown_page_for(&SAVE_GEN, 0, &m.user);
    assert!(
        matches!(page[0], Item::Empty) && matches!(page[1], Item::Empty),
        "Setting / Reference hidden"
    );
    assert!(matches!(page[2], Item::Choice { setting: Setting::FileNumber, .. }));
    assert!(matches!(page[3], Item::Action { act: Act::SaveImage, confirm: false, .. }));
    // the file number shows IMAGE<n> whatever the File Type is set to
    m.user.set(Setting::FileKind, 0);
    let before = m.user.get(Setting::FileNumber);
    assert_eq!(m.overlay_key(Key::F3, 10, true), Event::Set(Setting::FileNumber, (before + 1) % 8));
    assert_eq!(m.overlay_key(Key::F1, 20, true), Event::Ignored, "hidden Setting item");
    assert_eq!(m.overlay_key(Key::F2, 30, true), Event::Ignored, "hidden Reference item");
    assert_eq!(m.overlay_key(Key::F4, 40, true), Event::Do(Act::SaveImage));
    assert_eq!(m.overlay_key(Key::Return, 50, true), Event::Redraw);
    assert!(!m.is_open());
    m.overlay_key(Key::Save, 60, true);
    m.overlay_key(Key::Save, 70, true);
    assert!(!m.is_open(), "the same key closes");
    m.overlay_key(Key::Save, 80, true);
    m.overlay_key(Key::System, 90, true);
    assert!(overlay_is(&m, &SYSTEM), "System replaces the Save overlay");
    m.overlay_key(Key::Save, 100, true);
    assert!(overlay_is(&m, &SAVE_GEN), "Save replaces the System overlay");
}

/// The Save overlay of the GEN screen (not in `TOP`) has its own path code; `SETUP3?` no
/// longer says "closed"
/// and the code rebuilds the overlay.
#[test]
fn gen_save_overlay_has_a_path_code() {
    use crate::menu::{Menu as M, TOP};
    let mut m = Menu::new();
    assert_eq!(m.overlay_key(Key::Save, 0, true), Event::Redraw);
    let code = m.menu.path_code(&m.user);
    assert_eq!(code, [TOP.len() as u8 + 1, 0, PATH_END, 0, PATH_END, 0], "not closed (0)");
    let back = M::from_path_code(code, &m.user, 0, false).unwrap();
    assert!(back.is_open() && core::ptr::eq(back.current().unwrap().0, &raw const SAVE_GEN));
    assert_eq!(back.path_code(&m.user), code);
}

/// Every menu state reached by the Sub / Next keys from each top key is read back by `path_code`
/// and rebuilt by `from_path_code` into a menu that draws the same bar (the host render of
/// `uirender --scope` takes the code from the `SETUP3?` reply).
#[test]
fn path_code_round_trips_every_menu_path() {
    use crate::menu::{Menu as M, UserSettings};
    let u = UserSettings::new();
    let closed = M::new();
    assert_eq!(closed.path_code(&u), [0, 0, PATH_END, 0, PATH_END, 0]);
    assert!(!M::from_path_code(closed.path_code(&u), &u, 0, false).unwrap().is_open());
    fn walk(m: &M, u: &UserSettings, seen: &mut std::vec::Vec<[u8; 6]>) {
        let code = m.path_code(u);
        if seen.contains(&code) {
            return;
        }
        seen.push(code);
        let back = M::from_path_code(code, u, 0, false).unwrap();
        assert_eq!(back.path_code(u), code, "{code:?}");
        assert_eq!(draw_bytes(&back, u), draw_bytes(m, u), "{code:?}");
        let (def, page) = m.current().unwrap();
        for (slot, item) in shown_page_for(def, page, u).iter().enumerate() {
            if matches!(item, Item::Sub { .. } | Item::Next) {
                let mut next = m.clone();
                next.key(&mut u.clone(), 0, [Key::F1, Key::F2, Key::F3, Key::F4][slot], 0);
                walk(&next, u, seen);
            }
        }
    }
    let mut seen = std::vec::Vec::new();
    // decode Off (default) and On (the on Decode menus have the Setup third level; Off has none)
    let mut u_on = u;
    u_on.set_decode(scope_core::decode::menu::DecodeItem::Decode.put(u.decode(), 1));
    for u in [&u, &u_on] {
        // one `seen` per setting: the same path code draws differently with decode Off and On
        let mut seen_u = std::vec::Vec::new();
        for (key, _) in TOP {
            let mut base = M::new();
            base.key(&mut u.clone(), 0, key, 0);
            walk(&base, u, &mut seen_u);
        }
        seen.extend(seen_u);
    }
    assert!(seen.len() > 20, "{}", seen.len());
    assert!(seen.iter().any(|c| c[4] != PATH_END), "a third level is reached");
    assert!(
        M::from_path_code([9, 0, PATH_END, 0, PATH_END, 0], &u, 0, false).is_none(),
        "no top menu 9"
    );
    assert!(
        M::from_path_code([1, 99, PATH_END, 0, PATH_END, 0], &u, 0, false).is_none(),
        "no page 99"
    );
}

/// The bar a menu draws, as pixels (menu::draw into a whole screen: the softkey bar sits in the
/// last bands, a single `Frame` is band 0 only).
fn draw_bytes(m: &crate::menu::Menu, u: &UserSettings) -> std::vec::Vec<u8> {
    let (mut img, mut band) = (crate::Image::new(), crate::Frame::new());
    img.render(&mut band, |f| crate::menu::draw(f, &crate::menu::view(m, u, 0)));
    img.as_bytes().to_vec()
}

/// An act is read back by its `code` (the `SETUP3?` reply names the item-box note's act with it)
/// and the replayed confirm key / note the host render of `uirender --scope` sets draw a bar that
/// differs from the open menu's.
#[test]
fn act_codes_round_trip_and_confirm_and_note_draw() {
    use crate::menu::{Act, Menu as M, UserSettings};
    for (i, a) in Act::ALL.iter().enumerate() {
        assert_eq!((a.code() as usize, Act::from_code(i as u8)), (i, Some(*a)));
    }
    assert_eq!(Act::from_code(Act::ALL.len() as u8), None);
    let mut u = UserSettings::new();
    let mut m = M::new();
    m.key(&mut u, 0, Key::System, 0);
    m.key(&mut u, 0, Key::F4, 10); // System page 2: F2 = Self-cal (a confirm item)
    let code = m.path_code(&u);
    let mut back = M::from_path_code(code, &u, 0, false).unwrap();
    let open = draw_bytes(&back, &u);
    back.key(&mut u.clone(), 0, Key::F2, 1000);
    assert_eq!(back.confirm_slot(), Some(1));
    let armed = draw_bytes(&back, &u);
    assert_ne!(armed, open, "the armed prompt is drawn");
    let mut noted = M::from_path_code(code, &u, 0, false).unwrap();
    noted.set_selfcal_running();
    assert_eq!(noted.note_shown(), Some((Act::SelfCal, "Running")));
    assert_ne!(draw_bytes(&noted, &u), open, "the item-box note is drawn");
}

/// The titles of the shown page of the menu now open (empty slots left out).
fn open_titles(m: &Menu) -> std::vec::Vec<&'static str> {
    let (def, page) = m.current().expect("a menu is open");
    shown_page_for(def, page, &m.user)
        .iter()
        .filter_map(|i| match *i {
            Item::Field { title, .. } | Item::Sub { title, .. } => Some(title),
            _ => None,
        })
        .collect()
}

/// With decode Off the Decode menu shows the Decode item and Format only, also for a protocol kept
/// in the options; the on menus show Input / Setup / Format.
#[test]
fn decode_off_menu_shows_the_decode_and_format_items_only() {
    use scope_core::decode::menu::{DecodeItem, Protocol, with_protocol};
    let mut m = Menu::new();
    assert_eq!(DecodeItem::Decode.get(m.user.decode()), 0, "default: Off");
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(open_titles(&m), ["Decode", "Format"], "Off");
    // an old value: off + LIN (the protocol bits kept by Off) loads and shows the same Off menu
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::Lin));
    assert_eq!(DecodeItem::Decode.get(m.user.decode()), 0);
    assert_eq!(
        protocol_of(&m),
        Protocol::Lin,
        "the protocol bits stay for the trigger's serial page"
    );
    let mut m2 = Menu::new();
    m2.user.set_decode(m.user.decode());
    let mut m = m2;
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(open_titles(&m), ["Decode", "Format"], "old off + LIN value: Off menu");
    // F1 from Off picks UART (the option after Off), the UART menu shows
    press(&mut m, &[Key::F1]);
    assert_eq!(DecodeItem::Decode.get(m.user.decode()), 1, "UART");
    assert_eq!(open_titles(&m), ["Decode", "Input", "Setup"]);
}

/// F2 (Format, the page re-packs) on the Off menu steps Hex -> ASCII -> Dec on the kept format
/// bits, the menu stays the Off menu, Decode and the protocol bits are untouched, and the format is
/// still set after the decode goes On.
#[test]
fn decode_off_format_change_is_kept_after_on() {
    use scope_core::decode::menu::{DecodeItem, Format, Protocol};
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!((DecodeItem::Decode.get(m.user.decode()), m.user.decode().format), (0, Format::Hex));
    let proto = protocol_of(&m);
    press(&mut m, &[Key::F2]);
    assert_eq!(
        (DecodeItem::Decode.get(m.user.decode()), m.user.decode().format),
        (0, Format::Ascii),
        "Off, ASCII"
    );
    assert_eq!(open_titles(&m), ["Decode", "Format"], "still the Off menu");
    assert_eq!(protocol_of(&m), proto, "protocol bits untouched");
    press(&mut m, &[Key::F2]);
    assert_eq!(m.user.decode().format, Format::Dec);
    press(&mut m, &[Key::F1]);
    assert_eq!(
        (DecodeItem::Decode.get(m.user.decode()), protocol_of(&m), m.user.decode().format),
        (1, Protocol::Uart, Format::Dec),
        "On keeps Dec"
    );
    assert_eq!(open_titles(&m), ["Decode", "Input", "Setup"]);
    // and back Off: the format stays
    for _ in 0..Protocol::ALL.len() {
        press(&mut m, &[Key::F1]);
    }
    assert_eq!((DecodeItem::Decode.get(m.user.decode()), m.user.decode().format), (0, Format::Dec));
    assert_eq!(open_titles(&m), ["Decode", "Format"]);
}

/// The Baud item of the UART / Modbus Setup steps through 16 bauds up to 2000000 and wraps to 1200;
/// the LIN Setup stays at 8 (115200, then 1200).
#[test]
fn decode_setup_baud_steps_to_2m_for_uart_and_modbus_only() {
    use scope_core::decode::menu::{DecodeItem, Protocol, baud, with_protocol};
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1, Key::F1, Key::F3]);
    assert_eq!((protocol_of(&m), baud(m.user.decode())), (Protocol::Uart, 9600));
    let mut seen = std::vec::Vec::new();
    for _ in 0..16 {
        press(&mut m, &[Key::F1]);
        seen.push(baud(m.user.decode()));
    }
    assert_eq!(
        seen,
        [
            19200, 38400, 57600, 115200, 230400, 250000, 460800, 500000, 921600, 1000000, 1500000,
            2000000, 1200, 2400, 4800, 9600
        ]
    );
    assert_eq!(protocol_of(&m), Protocol::Uart, "the baud steps never change the protocol");
    // Modbus (the UART field plus the view bit) has the same list
    let mut m = Menu::new();
    m.user.set_decode(with_protocol(DecodeItem::Decode.put(m.user.decode(), 1), Protocol::Modbus));
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(open_titles(&m), ["Decode", "Input", "Setup"]);
    press(&mut m, &[Key::F3]);
    for _ in 0..10 {
        press(&mut m, &[Key::F1]);
    }
    assert_eq!((protocol_of(&m), baud(m.user.decode())), (Protocol::Modbus, 1_000_000));
    // LIN: 8 bauds
    let mut m = Menu::new();
    m.user.set_decode(with_protocol(DecodeItem::Decode.put(m.user.decode(), 1), Protocol::Lin));
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(open_titles(&m), ["Decode", "Input", "Setup"]);
    press(&mut m, &[Key::F3]);
    let mut seen = std::vec::Vec::new();
    for _ in 0..5 {
        press(&mut m, &[Key::F1]);
        seen.push(baud(m.user.decode()));
    }
    assert_eq!(seen, [19200, 38400, 57600, 115200, 1200]);
}

fn protocol_of(m: &Menu) -> scope_core::decode::menu::Protocol {
    m.user.decode().protocol
}

/// Off -> UART -> I2C ->... -> LIN -> Off by F1 presses, the menu follows each step; the round trip
/// ends on the Off menu and one more press is UART again.
#[test]
fn decode_off_uart_off_round_trip_by_keys() {
    use scope_core::decode::menu::{DecodeItem, Protocol};
    let mut m = Menu::new();
    press(&mut m, &[Key::Measure, Key::F4, Key::F1]);
    assert_eq!(open_titles(&m), ["Decode", "Format"]);
    let mut seen = std::vec::Vec::new();
    for _ in 0..Protocol::ALL.len() {
        press(&mut m, &[Key::F1]);
        seen.push(protocol_of(&m));
        // Decode, Input, and Setup when the protocol has something to set up
        let setup = !matches!(
            protocol_of(&m),
            Protocol::I2c
                | Protocol::Dmx
                | Protocol::OneWire
                | Protocol::Nec
                | Protocol::Ws2812
                | Protocol::Dali
        );
        assert_eq!(open_titles(&m).len(), 2 + usize::from(setup), "on menu");
    }
    assert_eq!(seen, Protocol::ALL);
    press(&mut m, &[Key::F1]);
    assert_eq!(DecodeItem::Decode.get(m.user.decode()), 0, "Off again");
    assert_eq!(open_titles(&m), ["Decode", "Format"]);
    press(&mut m, &[Key::F1]);
    assert_eq!(
        (DecodeItem::Decode.get(m.user.decode()), protocol_of(&m)),
        (1, Protocol::Uart),
        "Off -> UART"
    );
}

// -- (fresh look): F1..F4 focus with no menu, the peek
// list ---------------------------------------------------

/// The first closed-menu F press moves the focus to its status cell (F3 = HOR; F1 at power-up would
/// open CH1 at once, its cell has the focus); then a menu key opens its menu, another switches, the
/// same closes, F4 turns the pages.
#[test]
fn keys_open_switch_close() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    assert_eq!(m.key(Key::F3, 0), Event::Redraw, "closed: F3 = focus on the HOR cell");
    assert!(!m.is_open(), "no menu opens");
    assert_eq!(m.focus(), Focus::Horizontal);
    assert_eq!(m.key(Key::Ch1, 0), Event::Redraw);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const CH1));
    assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::Ch1Coupling, 1));
    assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::Ch1Coupling, 2));
    assert_eq!(m.key(Key::F2, 0), Event::Set(Setting::Ch1Coupling, 0), "wraps");
    assert_eq!(m.key(Key::Ch2, 0), Event::Redraw, "other menu key switches");
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const CH2));
    assert_eq!(m.key(Key::Ch2, 0), Event::Redraw, "same key closes");
    assert!(!m.is_open());
    assert_eq!(m.key(Key::Up, 0), Event::Ignored);
    m.key(Key::Hor, 0);
    assert_eq!(m.key(Key::F4, 0), Event::Redraw);
    assert_eq!(m.current().unwrap().1, 1, "page 2");
    assert_eq!(m.key(Key::F1, 0), Event::Do(Act::HorCenter));
    m.key(Key::F4, 0);
    assert_eq!(m.current().unwrap().1, 2, "page 3");
    m.key(Key::F4, 0);
    assert_eq!(m.current().unwrap().1, 0, "page wraps");
    assert_eq!(m.key(Key::Return, 0), Event::Redraw);
    assert!(!m.is_open(), "Return at level 1 closes");
}

/// Step 3: with no menu, Fk focuses cell k (CH1, CH2, HOR, TRIG) without opening; a press on the
/// focused cell is its TOP key (opens the menu, the same key closes it as the TOP key does).
#[test]
fn f_keys_focus_the_status_cells_with_no_menu() {
    use scope_core::focus::Focus;
    let mut m = Menu::new();
    assert_eq!(m.key(Key::F1, 0), Event::Redraw, "power-up focus CH1: F1 = the Ch1 key");
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const CH1));
    m.key(Key::Return, 10);
    for (f, top, want, ch) in [
        (Key::F4, &TRIGGER, Focus::Trigger, ChannelId::Ch1),
        (Key::F2, &CH2, Focus::Channel(ChannelId::Ch2), ChannelId::Ch2),
        (Key::F3, &HOR, Focus::Horizontal, ChannelId::Ch2),
        (Key::F1, &CH1, Focus::Channel(ChannelId::Ch1), ChannelId::Ch1),
    ] {
        assert_eq!(m.key(f, 20), Event::Redraw, "{f:?}: focus only");
        assert!(!m.is_open(), "{f:?}: no menu");
        assert_eq!(m.focus(), want, "{f:?}");
        assert_eq!(m.selected_channel(), ch, "{f:?}: selected channel");
        assert_eq!(m.key(f, 30), Event::Redraw, "{f:?}: second press = the TOP key");
        assert!(core::ptr::eq(m.current().unwrap().0, top), "{f:?} opens its menu");
        m.key(Key::Return, 40);
    }
    // an open menu: F keys are its items again
    m.key(Key::Ch1, 50);
    assert_eq!(m.key(Key::F2, 60), Event::Set(Setting::Ch1Coupling, 1));
}

/// Step 4: a Choice press opens the peek list over its slot for PEEK_MS; Down / Up step it (each
/// step restarts the time); the expiry clears it in `tick` without a `true` (no `menu_closed`), the
/// menu stays open.
#[test]
fn peek_opens_steps_and_expires() {
    let mut m = Menu::new();
    m.key(Key::Ch1, 0);
    assert_eq!(m.peek_slot(), None);
    assert_eq!(m.key(Key::Down, 5), Event::Ignored, "no peek: the arrows are the caller's");
    assert_eq!(m.key(Key::F2, 10), Event::Set(Setting::Ch1Coupling, 1));
    assert_eq!(m.peek_slot(), Some(1));
    assert_eq!(m.confirm_slot(), None, "a peek is not a confirm prompt");
    assert_eq!(m.key(Key::Down, 100), Event::Set(Setting::Ch1Coupling, 2), "Down = next");
    assert_eq!(m.key(Key::Down, 200), Event::Set(Setting::Ch1Coupling, 0), "wraps");
    assert_eq!(m.key(Key::Up, 300), Event::Set(Setting::Ch1Coupling, 2), "Up = previous");
    assert!(!m.tick(300 + PEEK_MS - 1));
    assert_eq!(m.peek_slot(), Some(1), "restarted by the last step");
    let before = m.menu.clone();
    assert!(!m.tick(300 + PEEK_MS), "expiry is not a menu close");
    assert_eq!(m.peek_slot(), None);
    assert!(m.is_open());
    assert_eq!(m.drawn_change(&before), MenuChange::All, "the expiry redraws through drawn_change");
    // an expired (not yet ticked) peek takes no arrow
    m.key(Key::F2, 2000);
    assert_eq!(m.key(Key::Down, 2000 + PEEK_MS), Event::Ignored);
    assert_eq!(m.peek_slot(), None);
    // FileNumber has a peek (entries = the file names)
    let mut m = Menu::new();
    m.key(Key::Save, 0);
    m.key(Key::F3, 5); // File
    let page = shown_page_for(&SAVE_FILE, 0, &m.user);
    let slot = page
        .iter()
        .position(|i| matches!(i, Item::Choice { setting: Setting::FileNumber, .. }))
        .expect("the File page shows the File no. item");
    assert!(overlay_is(&m, &SAVE_FILE), "the File page is open");
    assert!(matches!(m.key([Key::F1, Key::F2, Key::F3, Key::F4][slot], 10), Event::Set(..)));
    assert_eq!(m.peek_slot(), Some(slot as u8));
    let (_, _, entries) = bar_view(&m).peek_shown().expect("the peek list");
    assert_eq!(entries.len(), 8, "the eight file numbers");
}

/// Step 4: the peek closes on close(), a TOP key, Return (going up one level in the same press),
/// Next, a non-Choice F key (Event as without the peek) and any other key (which then acts; no
/// `cancelled`).
#[test]
fn peek_closes_on_other_keys() {
    let open = || {
        let mut m = Menu::new();
        m.key(Key::Ch1, 0);
        m.key(Key::F2, 10);
        assert_eq!(m.peek_slot(), Some(1));
        m
    };
    let mut m = open();
    m.close();
    assert_eq!(m.peek_slot(), None, "close()");
    let mut m = open();
    assert_eq!(m.key(Key::Hor, 20), Event::Redraw);
    assert_eq!(m.peek_slot(), None, "TOP key");
    let mut m = open();
    assert_eq!(m.key(Key::F4, 20), Event::Redraw);
    assert_eq!((m.peek_slot(), m.current().unwrap().1), (None, 1), "Next: page 2, no peek");
    let mut m = open();
    assert_eq!(m.key(Key::Auto, 20), Event::Ignored, "another key acts (the caller's)");
    assert_eq!(m.peek_slot(), None);
    assert!(!m.panel_cancelled(), "a peek is no confirm panel");
    let mut m = open();
    assert!(matches!(m.key(Key::F1, 20), Event::Set(..)), "F1 = Switch");
    assert_eq!(m.peek_slot(), Some(0), "another Choice slot moves the peek there");
    // Return: closes the peek and goes up one level in the same press
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F1, 10);
    assert!(matches!(m.key(Key::F1, 20), Event::Set(Setting::Brightness, _)));
    assert_eq!(m.peek_slot(), Some(0));
    assert_eq!(m.key(Key::Return, 30), Event::Redraw);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const SYSTEM), "up one level");
    assert_eq!(m.peek_slot(), None);
    // the menu time-out closes it with the menu
    let mut m = open();
    assert!(m.tick(10 + 60_000));
    assert_eq!(m.peek_slot(), None);
}

/// On the DMM / GEN overlays the peek closes by time-out, an F key or Return only; Up / Down stay
/// swallowed (no step); an F key on a hidden (Empty) slot returns Ignored as without a peek.
#[test]
fn peek_on_overlays() {
    let mut m = Menu::new();
    m.overlay_key(Key::Save, 0, true);
    let before = m.user.get(Setting::FileNumber);
    assert!(matches!(m.overlay_key(Key::F3, 10, true), Event::Set(Setting::FileNumber, _)));
    assert_eq!(m.peek_slot(), Some(2));
    let v = m.user.get(Setting::FileNumber);
    assert_ne!(v, before);
    for key in [Key::Up, Key::Down, Key::Left, Key::Auto, Key::Ch1] {
        assert_eq!(m.overlay_key(key, 20, true), Event::Ignored, "{key:?} swallowed");
        assert_eq!(
            (m.peek_slot(), m.user.get(Setting::FileNumber)),
            (Some(2), v),
            "{key:?}: no step, no close"
        );
    }
    assert_eq!(m.overlay_key(Key::F1, 30, true), Event::Ignored, "hidden slot: Ignored as before");
    assert_eq!(m.peek_slot(), None, "an F key closes it");
    m.overlay_key(Key::F3, 40, true);
    assert!(!m.tick(40 + PEEK_MS));
    assert_eq!(m.peek_slot(), None, "time-out");
    assert!(m.is_open());
    m.overlay_key(Key::F3, 50, true);
    assert_eq!(m.overlay_key(Key::Return, 60, true), Event::Redraw);
    assert_eq!(m.peek_slot(), None, "Return");
    assert!(!m.is_open(), "Return closes the level as before");
}

/// (behaviour change, fresh look): Cursor Type F1 then Up within 1500 ms steps the Type; after 1500
/// ms Up is the caller's again (it moves the cursor line).
#[test]
fn cursor_type_f1_then_up_within_1500_ms_steps_the_type_after_1500_ms_moves_the_line() {
    let mut m = Menu::new();
    m.key(Key::Measure, 0);
    m.key(Key::F2, 10);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const CURSOR));
    assert_eq!(m.key(Key::F1, 20), Event::Set(Setting::CursorType, 1));
    assert_eq!(
        m.key(Key::Down, 100),
        Event::Set(Setting::CursorType, 2),
        "within 1500 ms: Down steps the Type"
    );
    assert_eq!(
        m.key(Key::Up, 200),
        Event::Set(Setting::CursorType, 1),
        "within 1500 ms: Up steps the Type"
    );
    assert_eq!(m.focus(), scope_core::focus::Focus::Cursor, "CursorTypeSet kept");
    assert_eq!(
        m.key(Key::Up, 200 + PEEK_MS),
        Event::Ignored,
        "after 1500 ms: Up is the caller's (moves the line)"
    );
    assert_eq!(m.get(Setting::CursorType), 1);
}

/// The menu opened by `path` (keys at t = 0), as the instrument runs it.
fn field_menu(path: &[Key]) -> Menu {
    let mut m = Menu::new();
    for &k in path {
        m.key(k, 0);
    }
    m
}

/// What a Field step leaves (the step's event, the user model, the FFT options, the note, the open
/// menu and page, the peek shown): two menus that compare equal here draw and apply the same.
#[expect(
    clippy::type_complexity,
    reason = "the tuple is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn field_after(
    m: &Menu,
    e: Event,
) -> (
    Event,
    UserSettings,
    scope_core::fft::MenuOptions,
    Option<(Act, &'static str)>,
    Option<(&'static str, u8)>,
    Option<(u8, u8, &'static [&'static str])>,
) {
    (
        e,
        m.user,
        m.options(),
        m.note_shown(),
        m.current().map(|(d, p)| (d.name, p)),
        bar_view(m).peek_shown(),
    )
}

/// Task 1: a press on a Field slot with a list acts as before (same Event) and opens the peek list
/// over the slot: entries = the item's options, current = the option the slot shows; Segment (no
/// list) opens none.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn field_press_opens_the_peek_with_its_options() {
    use Key::*;
    let seg = SegShown { count: 1, max: 16, held: false, finished: 0, k: 0, ts_clocks: 0 };
    // (menu path, F key, event, slot, current, entries)
    let cases: [(&[Key], Key, Event, u8, u8, &[&str]); 7] = [
        (&[Ch1, F4], F2, Event::Reapply, 1, 1, scope_core::chan_math::MATH_OPTIONS),
        (&[Ch1, F4], F3, Event::Reapply, 2, 1, &["Off", "On"]),
        (&[Hor, F4], F3, Event::Redraw, 2, 1, &scope_core::hold::HOLD_OPTIONS),
        (&[Hor, F4, F4], F1, Event::Do(Act::Segments), 0, 1, &SEGMENTS_OPTIONS),
        (
            &[Measure, F3],
            F2,
            Event::Fft(MenuItem::Source),
            1,
            1,
            &["CH1", "CH2", "Math", "CH1+CH2"],
        ),
        (
            &[Measure, F4, F1],
            F1,
            Event::Redraw,
            0,
            1,
            &[
                "Off", "UART", "I2C", "SPI", "CAN", "LIN", "DMX", "1-Wire", "NEC", "Modbus",
                "WS2812", "DALI",
            ],
        ),
        (
            &[Measure, F1],
            F1,
            Event::Set(Setting::MeasureOn, 1),
            0,
            1,
            &["Off", "On", "Stats", "All"],
        ),
    ];
    for (path, f, event, slot, current, entries) in cases {
        let mut m = field_menu(path);
        m.menu.set_inputs(m.menu.inputs().with_segments(seg));
        assert_eq!(m.peek_slot(), None);
        assert_eq!(m.key(f, 10), event, "{path:?} {f:?}");
        assert_eq!(m.peek_slot(), Some(slot), "{path:?} {f:?}");
        assert_eq!(m.confirm_slot(), None, "a peek is not a confirm prompt");
        assert_eq!(bar_view(&m).peek_shown(), Some((slot, current, entries)), "{path:?} {f:?}");
    }
    assert!(
        core::ptr::eq(
            field_menu(&[Measure, F4, F1, F1]).current().unwrap().0,
            &raw const MEASURE_DECODE
        ),
        "Decode: the UART menu"
    );
    // Segment: no list, no peek (and a Segment press closes the Segments peek)
    let mut m = field_menu(&[Hor, F4, F4]);
    m.menu.set_inputs(m.menu.inputs().with_segments(seg));
    assert_eq!(m.current().unwrap().1, 2, "HOR page 3");
    m.key(F1, 10);
    assert_eq!(m.key(F2, 20), Event::Redraw);
    assert_eq!((m.peek_slot(), bar_view(&m).peek_shown()), (None, None));
    // a refused Hold (FFT of CH1+CH2) opens none
    let mut m = field_menu(&[Hor, F4]);
    m.store_view(&scope_core::fft::Fft {
        on: true,
        source: scope_core::fft::Source::Both { next_ch2: false },
        ..scope_core::fft::Fft::DEFAULT
    });
    assert_eq!(m.key(F3, 10), Event::Redraw);
    assert_eq!((m.user.hold(), m.note(Act::Hold), m.peek_slot()), (0, Some("FFT CH1+2"), None));
    // the Field peek expires as the Choice one (tick, no menu close)
    let mut m = field_menu(&[Ch1, F4]);
    m.key(F2, 10);
    assert!(!m.tick(10 + PEEK_MS));
    assert_eq!(m.peek_slot(), None);
    assert!(m.is_open());
    assert_eq!(m.key(Down, 20 + PEEK_MS), Event::Ignored, "no peek: the arrows are the caller's");
    assert_eq!(m.user.math(), 1);
}

/// Task 2: Down in a Field's peek list = one more press of the slot (same event, side effects,
/// notes, peek).
#[test]
fn field_peek_down_equals_a_press() {
    use Key::*;
    let seg = SegShown { count: 1, max: 4, held: false, finished: 0, k: 0, ts_clocks: 0 };
    let cases: [(&[Key], Key); 9] = [
        (&[Ch1, F4], F2),
        (&[Ch2, F4], F3),
        (&[Hor, F4], F3),
        (&[Hor, F4, F4], F1),
        (&[Measure, F3], F1),
        (&[Measure, F3], F2),
        (&[Measure, F4, F1], F1),
        (&[Measure, F1], F1),
        (&[Measure, F1], F4),
    ];
    for (path, f) in cases {
        let mut down = field_menu(path);
        down.menu.set_inputs(down.menu.inputs().with_segments(seg));
        down.user.set_trend(true); // lane 1 side effects on the Math / FFT steps
        down.key(f, 10);
        let mut press = down.clone();
        for t in [20, 30, 40, 50, 60, 70] {
            let (a, b) = (down.key(Down, t), press.key(f, t));
            assert_eq!(field_after(&down, a), field_after(&press, b), "{path:?} {f:?} t {t}");
        }
    }
}

/// Task 2 / Up in a Field's peek list = the previous entry with the side effects the forward press
/// applies on reaching that value (not those of the values in between).
#[test]
fn field_peek_up_steps_back_with_the_forward_side_effects() {
    use Key::*;
    use scope_core::fft::{Fft, Source};
    // Math Up 2 -> 1: Reapply, no note; 1 -> Off with the FFT of Math: the "FFT CH1" note (the
    // source goes to CH1)
    let mut m = field_menu(&[Ch1, F4]);
    m.user.set_math(1);
    m.store_view(&Fft { on: true, source: Source::Math, ..Fft::DEFAULT });
    assert_eq!(m.key(F2, 10), Event::Reapply);
    assert_eq!(m.user.math(), 2);
    assert_eq!(m.key(Up, 20), Event::Reapply);
    assert_eq!((m.user.math(), m.note_shown()), (1, None), "Up 2 -> 1: no note");
    assert_eq!(MenuItem::Source.get(m.options()), 2, "the FFT of Math stays");
    assert_eq!(m.key(Up, 30), Event::Reapply);
    assert_eq!((m.user.math(), m.note(Act::Lane1)), (0, Some("FFT CH1")), "Up 1 -> Off");
    assert_eq!(MenuItem::Source.get(m.options()), 0, "fft_math_guard: Source CH1");
    assert_eq!(bar_view(&m).peek_shown(), Some((1, 0, scope_core::chan_math::MATH_OPTIONS)));
    // Math Up Off -> the last option with Trend on: Trend off (noted), one step (no Off / A+B / A-B
    // in between)
    m.store_view(&Fft::DEFAULT); // FFT off (with it on, Math on also presses it off, as F2)
    m.user.set_trend(true);
    assert_eq!(m.key(Up, 40), Event::Reapply);
    assert_eq!(
        (m.user.math() as usize, m.user.trend(), m.note(Act::Lane1)),
        (scope_core::chan_math::MATH_OPTIONS.len() - 1, false, Some("Trend off"))
    );
    // FFT Source Up CH1 -> CH1+CH2 with a Hold mode on: Hold Normal plus the note; Up CH1+CH2 with
    // Math off = CH2
    let mut m = field_menu(&[Measure, F3]);
    m.store_view(&Fft { on: true, source: Source::Ch1, ..Fft::DEFAULT });
    assert_eq!(m.key(F2, 10), Event::Fft(MenuItem::Source));
    assert_eq!(m.key(Up, 20), Event::FftBack(MenuItem::Source));
    assert_eq!(MenuItem::Source.get(m.options()), 0, "back on CH1");
    m.user.set_hold(2);
    assert_eq!(m.key(Up, 30), Event::FftBack(MenuItem::Source));
    assert_eq!(MenuItem::Source.get(m.options()), 3, "CH1+CH2");
    assert_eq!((m.user.hold(), m.note(Act::Lane1)), (0, Some("Hold off")));
    assert_eq!(m.key(Up, 40), Event::FftBack(MenuItem::Source));
    assert_eq!(MenuItem::Source.get(m.options()), 1, "Math off: the Math entry is skipped, CH2");
    assert_eq!(bar_view(&m).peek_shown(), Some((1, 1, &["CH1", "CH2", "Math", "CH1+CH2"][..])));
    // Decode Up UART -> Off: the Off menu, the peek stays on slot 0
    let mut m = field_menu(&[Measure, F4, F1]);
    m.key(F1, 10);
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const MEASURE_DECODE));
    assert_eq!(m.key(Up, 20), Event::Redraw);
    assert_eq!(scope_core::decode::menu::DecodeItem::Decode.get(m.decode()), 0);
    assert_eq!(m.current().unwrap().0.name, "Decode");
    assert_eq!(m.peek_slot(), Some(0));
    assert_eq!(bar_view(&m).peek_shown().map(|p| (p.0, p.1)), Some((0, 0)));
    assert_eq!(m.key(Up, 30), Event::Redraw, "Up Off -> last protocol");
    assert_eq!(
        (scope_core::decode::menu::DecodeItem::Decode.get(m.decode()) as usize, m.peek_slot()),
        (scope_core::decode::menu::Protocol::ALL.len(), Some(0))
    );
    // Hold Up wraps Normal -> Mask in one step; Show Up Off -> All
    let mut m = field_menu(&[Hor, F4]);
    m.key(F3, 10);
    m.key(Up, 20);
    m.key(Up, 30);
    assert_eq!(
        (m.user.hold() as usize, m.peek_slot()),
        (scope_core::hold::HOLD_OPTIONS.len() - 1, Some(2))
    );
    let mut m = field_menu(&[Measure, F1]);
    m.key(F1, 10);
    assert_eq!(m.key(Up, 20), Event::Set(Setting::MeasureOn, 0));
    assert_eq!(m.key(Up, 30), Event::Set(Setting::MeasureOn, 1));
    assert_eq!(m.user.show(), 3, "All");
    // Segments: the entries above the setup's largest are skipped: Up from Off lands on the
    // largest; none possible = Off
    let mut m = field_menu(&[Hor, F4, F4]);
    m.menu.set_inputs(m.menu.inputs().with_segments(SegShown {
        count: 1,
        max: 4,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    assert_eq!(m.key(F1, 10), Event::Do(Act::Segments));
    assert_eq!(m.key(Up, 20), Event::Do(Act::Segments));
    assert_eq!(m.user.seg_choice(), 0);
    assert_eq!(m.key(Up, 30), Event::Do(Act::Segments));
    assert_eq!((m.user.seg_choice(), m.peek_slot()), (2, Some(0)), "Off -> 4 (max 4)");
    m.menu.set_inputs(m.menu.inputs().with_segments(SegShown {
        count: 1,
        max: 1,
        held: false,
        finished: 0,
        k: 0,
        ts_clocks: 0,
    }));
    assert_eq!(m.key(Up, 40), Event::Do(Act::Segments));
    assert_eq!(m.user.seg_choice(), 0, "none possible: Off");
}

/// Every two-option Field toggles: Up == Down (event, side effects, notes, peek).
#[test]
fn field_peek_two_options_up_equals_down() {
    use Key::*;
    let cases: [(&[Key], Key, bool); 8] = [
        (&[Ch1, F4], F3, false),                         // Invert
        (&[Measure, F1], F4, false),                     // Trend
        (&[Measure, F3], F1, false),                     // FFT On / Off
        (&[Measure, F4, F1, F1], F2, false),             // Decode Input
        (&[Measure, F4, F1, F1, F3], F2, false),         // Decode Bits
        (&[Measure, F4, F1, F1, F1, F1, F3], F1, false), // Decode SPI Clock edge
        (&[Measure, F4, F1, F1, F1, F1, F3], F2, false), // Decode SPI Bit order
        (&[Hor, F4], F1, true),                          // On fail (Hold Mask)
    ];
    for (path, f, mask) in cases {
        let mut m = Menu::new();
        if mask {
            m.user.set_hold(4);
        }
        m.user.set_math(1); // the FFT / Trend lane 1 side effects
        for &k in path {
            m.key(k, 0);
        }
        m.key(f, 10);
        assert!(m.peek_slot().is_some(), "{path:?} {f:?}: a peek");
        let (_, _, _, _, _, peek) = field_after(&m, Event::Redraw);
        assert_eq!(peek.map(|p| p.2.len()), Some(2), "{path:?} {f:?}: two options");
        for t in [20, 30, 40] {
            let mut up = m.clone();
            let (a, b) = (up.key(Up, t), m.key(Down, t));
            assert_eq!(field_after(&up, a), field_after(&m, b), "{path:?} {f:?} t {t}");
        }
    }
}

/// The FFT back step adds no byte to `Event` (two bytes: `Set(Setting, u8)`; the fw main loop
/// compares it).
#[test]
fn event_size_unchanged_by_the_fft_back_step() {
    assert_eq!(core::mem::size_of::<Event>(), 2);
}

/// F1..F4 act as the TOP key of their status cell. With the focus on CURSOR or FFT and no menu
/// open, F1..F4 move the focus to their status cell exactly as that cell's TOP key does (pressed
/// twice: open, same key closes; key rows keep the stored "before"), and open no menu.
#[test]
fn closed_f_keys_from_cursor_and_fft_focus_match_the_top_key() {
    use scope_core::focus::Focus;
    let cells = [
        (Key::F1, Key::Ch1, Focus::Channel(ChannelId::Ch1)),
        (Key::F2, Key::Ch2, Focus::Channel(ChannelId::Ch2)),
        (Key::F3, Key::Hor, Focus::Horizontal),
        (Key::F4, Key::Trigger, Focus::Trigger),
    ];
    let start = |m: &mut Menu, fft: bool| {
        press(m, &[Key::Hor, Key::Return]);
        if fft {
            m.fft_switched(true);
            assert_eq!(m.focus(), Focus::Fft);
        } else {
            press(m, &[Key::Measure, Key::F2, Key::F1, Key::Return, Key::Return]);
            assert_eq!(m.focus(), Focus::Cursor);
        }
        assert!(!m.is_open());
    };
    for fft in [false, true] {
        for (fk, top, cell) in cells {
            let (mut f, mut t) = (Menu::new(), Menu::new());
            start(&mut f, fft);
            start(&mut t, fft);
            assert_eq!(f.key(fk, 1000), Event::Redraw, "{fk:?} fft={fft}");
            assert!(!f.is_open(), "{fk:?}: no menu opens");
            t.key(top, 1000);
            t.key(top, 1010);
            assert!(!t.is_open());
            assert_eq!(f.focus(), cell, "{fk:?} fft={fft}");
            assert_eq!(f.focus(), t.focus(), "{fk:?} fft={fft}: same as {top:?}");
            // leaving CURSOR / FFT afterwards changes nothing (the focus is not CURSOR / FFT any
            // more)
            if fft {
                f.fft_switched(false);
            } else {
                f.set(Setting::CursorType, 0);
            }
            assert_eq!(f.focus(), cell, "{fk:?} fft={fft}: kept after leave");
        }
    }
}

/// Utility > Display page 2: F1 cycles Auto dim Off / 15 s / 30 s / 60 s (default Off), the setting
/// is clamped to 4 options.
#[test]
fn display_page_2_auto_dim_cycles_four_options() {
    let mut m = Menu::new();
    assert_eq!(m.get(Setting::AutoDim), 0, "default Off");
    m.key(Key::System, 0);
    m.key(Key::F1, 10); // Display
    assert_eq!(m.key(Key::F4, 20), Event::Redraw, "page 2");
    assert_eq!(m.key(Key::F1, 30), Event::Set(Setting::AutoDim, 1));
    assert_eq!(m.key(Key::F1, 40), Event::Set(Setting::AutoDim, 2));
    assert_eq!(m.key(Key::F1, 50), Event::Set(Setting::AutoDim, 3));
    assert_eq!(m.key(Key::F1, 60), Event::Set(Setting::AutoDim, 0), "wraps to Off");
    assert_eq!(AUTO_DIM.len(), 4);
    m.set_values(&[255; SETTINGS]);
    assert_eq!(m.get(Setting::AutoDim), 3, "a loaded value is clamped to the last option");
}

/// CH page 2 Math cycles through LPF1 / LPF2 and page 3 LPF cutoff steps the five cutoff options
/// (not saved).
#[test]
fn math_lpf_options_and_the_cutoff_item() {
    let mut m = Menu::new();
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 10); // page 2
    for want in 1..=5u8 {
        assert_eq!(m.key(Key::F2, 20), Event::Reapply);
        assert_eq!(m.user.math(), want);
    }
    assert_eq!(scope_core::chan_math::MATH_OPTIONS[m.user.math() as usize], "LPF2");
    assert_eq!(m.user.math_packed(), 5);
    assert_eq!(m.key(Key::F4, 30), Event::Redraw, "page 3");
    for want in [1u8, 2, 3, 4, 0] {
        assert_eq!(m.key(Key::F1, 40), Event::Reapply);
        assert_eq!(m.user.math_cutoff(), want);
    }
    m.key(Key::F1, 50);
    assert_eq!(m.user.math_packed(), 5 | 1 << 4, "option + cutoff for the take_run");
    assert_eq!(m.user.math(), 5, "the option itself is unchanged by the cutoff");
    m.user.set_math(0);
    assert_eq!(m.user.math_packed(), 0, "Off carries no cutoff");
    assert_eq!(CH1.pages.len(), 3);
}

/// Measure page 2 F2 = Bode: Start / Stop / Points step the `UserSettings::bode` bytes (runtime
/// only), page 2 F1 Go sets the run bit and takes the Trend lane (Math off), the slot then reads
/// Stop, which clears the run bit; F2 Export is the act BodeExport.
#[test]
fn measure_bode_menu_items_go_and_stop_swap() {
    let m = field_menu(&[Key::Measure, Key::F4, Key::F2]);
    let saved = m.values();
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const BODE), "Measure F4 (next) F2 = Bode");
    assert!(!m.user.bode_running() && !m.user.trend());
    // the three items step their byte once per press, wrapping at the option count
    for (key, item, count) in [(Key::F1, 0usize, 5u8), (Key::F2, 1, 6), (Key::F3, 2, 4)] {
        let mut m = field_menu(&[Key::Measure, Key::F4, Key::F2]);
        let before = m.user.bode(item);
        assert_eq!(m.key(key, 10), Event::Redraw);
        assert_eq!(m.user.bode(item), (before + 1) % count, "item {item} stepped");
    }
    // Go (page 2 F1): run bit + Trend lane, Math off
    let mut m = field_menu(&[Key::Measure, Key::F4, Key::F2]);
    m.user.set_math(1);
    let shown = |m: &Menu| shown_page_for(m.current().unwrap().0, 1, &m.user)[0];
    assert_eq!(m.key(Key::F4, 40), Event::Redraw, "F4 (next) = page 2");
    assert!(matches!(shown(&m), Item::Action { act: Act::BodeGo, .. }));
    assert_eq!(m.key(Key::F1, 50), Event::Reapply);
    assert!(m.user.bode_running() && m.user.trend() && m.user.math() == 0);
    assert!(
        matches!(shown(&m), Item::Action { act: Act::BodeStop, .. }),
        "F1 reads Stop while the sweep runs"
    );
    // Stop: the run bit off, the Trend lane stays, F1 reads Go again
    assert_eq!(m.key(Key::F1, 60), Event::Redraw);
    assert!(!m.user.bode_running() && m.user.trend());
    assert!(matches!(shown(&m), Item::Action { act: Act::BodeGo, .. }));
    // Go with the Trend lane already on: no lane change
    assert_eq!(m.key(Key::F1, 70), Event::Redraw);
    assert!(m.user.bode_running());
    // F2 Export: the act for the fw (its refusals are the files crate's)
    assert_eq!(m.key(Key::F2, 80), Event::Do(Act::BodeExport));
    assert_eq!(m.values(), saved, "nothing of it is in the saved record");
}

/// HOR page 3 F3 Low-pass (Setting AcqLowPass): Off, then k 1..4 in the F key's cycle; the option
/// texts follow the channel count (both on = DUAL corners, else SINGLE); choices().lp = the value
/// and the Setup keeps it in XY and the FFT view; every k is allowed (no image capability gates
/// it); a stored k loads clamped to the options; saved with the others.
#[test]
fn hor_low_pass_choice_texts_and_cycle() {
    let words = |m: &Menu| match shown_page_for(&HOR, 2, &m.user)[2] {
        Item::Choice { title, setting: Setting::AcqLowPass, options } => (title, options),
        other => panic!("HOR 3/3 F3 is not the Low-pass item: {other:?}"),
    };
    let mut m = Menu::new();
    assert_eq!(words(&m), ("Low-pass", &LOW_PASS_DUAL[..]), "both channels on: DUAL corners");
    m.set(Setting::Ch2Switch, 1);
    assert_eq!(words(&m).1, &LOW_PASS_SINGLE[..], "one channel: SINGLE corners");
    assert_eq!(LOW_PASS_SINGLE.len(), LOW_PASS_DUAL.len());
    assert_eq!(value_max()[Setting::AcqLowPass as usize] as usize, LOW_PASS_SINGLE.len() - 1);
    // the F key cycle: HOR page 3 (two page switches), F3
    m.key(Key::Hor, 0);
    m.key(Key::F4, 10);
    m.key(Key::F4, 20);
    let seen: std::vec::Vec<Event> = (1..=5).map(|t| m.key(Key::F3, 100 + 10 * t)).collect();
    let want = [1, 2, 3, 4, 0].map(|v| Event::Set(Setting::AcqLowPass, v));
    assert_eq!(seen, want);
    m.set(Setting::AcqLowPass, 3);
    use scope_core::focus::{AcqChoices, MenuChoices, RuntimeChoices};
    let c = m.user.choices();
    assert_eq!(c.lp, 3);
    // XY and the FFT view keep the filter (it sits before every view); the Setup carries it
    let mut s = scope_core::setup::Setup::default();
    let c = AcqChoices { menu: c, runtime: RuntimeChoices::default() };
    scope_core::user::put_choices(&mut s, &c);
    assert_eq!(s.seg_lp.lp(), 3);
    scope_core::user::put_choices(
        &mut s,
        &AcqChoices {
            menu: MenuChoices { xy: true, ..c.menu },
            runtime: RuntimeChoices { fft: Some(scope_core::take::FftSize::K8), ..c.runtime },
        },
    );
    assert_eq!((s.seg_lp.lp(), s.mode), (3, scope_core::acq::AcqMode::Sample));
    assert_eq!(s.acq().derive().regs.lp, 3);
    // a saved record: its k loads, clamped to the options
    let mut n = Menu::new();
    let mut v = n.values();
    v[Setting::AcqLowPass as usize] = 2;
    n.user.set_values(&v, &value_max());
    assert_eq!(n.values()[Setting::AcqLowPass as usize], 2);
}

/// A Radio-only setting (Cursor active: A / B / AB) is bounded by its own slots: a stored byte
/// above 2 is cut.
#[test]
fn value_max_of_a_radio_setting() {
    assert_eq!(value_max()[Setting::CursorActive as usize], 2);
    let mut m = Menu::new();
    let mut v = m.values();
    v[Setting::CursorActive as usize] = 9;
    m.user.set_values(&v, &value_max());
    assert!(m.values()[Setting::CursorActive as usize] <= 2);
}

/// Measure > Auto > Show is a Field over the stored On / Off byte: a damaged record loads as On,
/// not as 255.
#[test]
fn a_damaged_measure_on_byte_loads_as_on() {
    let mut m = Menu::new();
    let mut v = m.values();
    v[Setting::MeasureOn as usize] = 255;
    m.set_values(&v);
    assert_eq!(m.get(Setting::MeasureOn), 1);
}

/// System page 2: a confirm prompt for Factory (key F1) is up; the F key of Self-cal (key F2) arms
/// Self-cal instead (at once and later), and a second F2 after the bounce time carries it out.
#[test]
fn a_second_confirm_item_rearms() {
    let slot_armed = |m: &Menu| m.menu.confirm_slot();
    for gap in [100, 5_000] {
        let mut m = Menu::new();
        m.key(Key::System, 0);
        m.key(Key::F4, 0);
        assert_eq!(m.key(Key::F1, 1_000), Event::Redraw);
        assert_eq!(slot_armed(&m), Some(0), "Factory armed");
        assert_eq!(
            m.key(Key::F2, 1_000 + gap),
            Event::Redraw,
            "gap {gap}: Self-cal is armed, not ignored or run"
        );
        assert_eq!(slot_armed(&m), Some(1), "gap {gap}");
        assert_eq!(m.key(Key::F2, 1_000 + gap + CONFIRM_MIN_MS), Event::Do(Act::SelfCal));
    }
}

/// The Type popup of the Auto measure page takes Up / Down and Return even while the decode event
/// list owns the arrows.
#[test]
fn type_popup_takes_the_keys() {
    let mut m = Menu::new();
    m.user.set_decode(
        scope_core::decode::menu::DecodeItem::Decode.put(scope_core::decode::menu::DEFAULT, 1),
    );
    m.user.set_decode_list(true);
    assert_eq!(
        m.key(Key::Down, 0),
        Event::Do(Act::ListDown),
        "the list owns the arrows while no popup is open"
    );
    m.key(Key::Measure, 0);
    m.key(Key::F1, 0);
    assert_eq!(m.key(Key::F3, 0), Event::Redraw);
    assert!(m.menu.list_open(), "popup open");
    let before = m.get(Setting::MeasureType);
    assert_eq!(
        m.key(Key::Down, 10),
        Event::Redraw,
        "the popup moves its highlight, the list gets no key"
    );
    assert_eq!(m.get(Setting::MeasureType), before + 1);
    let at = m.menu.current();
    assert_eq!(m.key(Key::Return, 20), Event::Redraw);
    assert!(!m.menu.list_open(), "Return closes the popup only");
    assert_eq!(m.menu.current(), at, "the menu level and page stay");
}

/// The FFT view's Source is kept with the view off and Measure > FFT shows it, so Math off with
/// Source Math moves it to CH1 (app::controls::fft_math_guard) and the note "FFT CH1" is true
/// with the view off too.
#[test]
fn math_off_with_the_fft_view_off_and_source_math_notes_ch1() {
    use scope_core::fft::{Fft, Source};
    let mut m = Menu::new();
    m.user.set_math(5);
    m.store_view(&Fft { on: false, source: Source::Math, ..Fft::DEFAULT });
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 0);
    m.key(Key::F2, 0);
    assert_eq!(m.user.math(), 0);
    assert_eq!(m.note(Act::Lane1), Some("FFT CH1"));
}

/// Math off with the FFT on a channel gives no note; the FFT of Math gives "FFT CH1"
/// (math_off_redirects_the_fft_math_source).
#[test]
fn math_off_with_an_fft_of_a_channel_notes_nothing() {
    use scope_core::fft::Fft;
    let mut m = Menu::new();
    m.user.set_math(5);
    m.store_view(&Fft { on: true, ..Fft::DEFAULT });
    m.key(Key::Ch1, 0);
    m.key(Key::F4, 0);
    m.key(Key::F2, 0);
    assert_eq!(m.user.math(), 0);
    assert_eq!(m.note(Act::Lane1), None);
}

// ---- System page 2 Restore (SYSTEM/TABLE.BIN) ----

/// The F3 item of System page 2 as shown with the table flag `restorable`.
fn system_page2_f3(restorable: bool) -> Item {
    let mut u = UserSettings::new();
    u.set_table_restore(restorable);
    shown_page_for(&SYSTEM, 1, &u)[2]
}

/// The item is in the page only while the file differs or is missing (the fw sets the flag), else
/// the slot is Empty.
#[test]
fn restore_item_is_in_system_page_2_only_while_the_table_flag_is_set() {
    assert_eq!(system_page2_f3(false), Item::Empty);
    assert_eq!(
        system_page2_f3(true),
        Item::Action { title: "Restore", label: "TABLE.BIN", act: Act::Restore, confirm: true }
    );
    // no other page and no other menu gets it
    let mut u = UserSettings::new();
    u.set_table_restore(true);
    assert_eq!(shown_page_for(&SYSTEM, 0, &u), SYSTEM.pages[0]);
    assert_eq!(shown_page_for(&SYSTEM_SYSTEM, 0, &u), SYSTEM_SYSTEM.pages[0]);
    assert!(Act::Restore.writes_drive(), "the battery and USB host refusals apply");
    // `*RST` keeps the file's state
    u.reset();
    assert!(u.table_restore());
}

#[test]
fn restore_item_asks_twice_and_is_an_empty_slot_without_the_flag() {
    let mut m = Menu::new();
    m.user.set_table_restore(true);
    m.key(Key::System, 0);
    m.key(Key::F4, 10); // Next: page 2
    assert_eq!(m.key(Key::F3, 20), Event::Redraw, "the first press only asks");
    assert_eq!(
        m.key(Key::F3, 30),
        Event::Ignored,
        "a second press inside the 0.4 s is a bounce: handed back, the prompt stays"
    );
    assert_eq!(m.key(Key::F3, 30 + CONFIRM_MIN_MS), Event::Do(Act::Restore));
    // the flag off (the state is Equal): F3 is an empty slot again
    m.user.set_table_restore(false);
    assert_eq!(m.key(Key::F3, 1000), Event::Ignored);
    // the item does not change the page count of System: both pages are reachable without it
    for on in [false, true] {
        let mut u = UserSettings::new();
        u.set_table_restore(on);
        assert_eq!(page_pos(&SYSTEM, 1, &u).0, 2);
    }
}

fn collect_confirms(
    def: &'static MenuDef,
    u: &UserSettings,
    out: &mut std::vec::Vec<(&'static str, Act)>,
) {
    for page in 0..def.pages.len() as u8 {
        for item in shown_page_for(def, page, u) {
            match item {
                Item::Action { title, act, confirm: true, .. } => out.push((title, act)),
                Item::Sub { menu, .. } => collect_confirms(menu, u, out),
                _ => {}
            }
        }
    }
}

/// Every confirm item of every menu (the table flag set, so Restore is in) has a confirm panel with
/// a title and a line, and every text line of the panels fits inside the frame.
#[test]
fn every_confirm_item_has_a_panel_with_a_title_and_text_inside_the_frame() {
    let mut u = UserSettings::new();
    u.set_table_restore(true);
    let mut found = std::vec::Vec::new();
    for (_, def) in TOP {
        collect_confirms(def, &u, &mut found);
    }
    assert!(
        found.iter().any(|&(_, a)| a == Act::Restore)
            && found.iter().any(|&(_, a)| a == Act::Unsafe),
        "{found:?}"
    );
    // PANEL_TEXT_X is 8 px in, the frame 1 px
    let inner = crate::menu::PANEL_AREA.x1 - crate::menu::PANEL_AREA.x0 - 1 - 8;
    for (item, act) in found {
        let text = panel_text(act);
        let mut parts = text.split('\n');
        let title = parts.next().unwrap_or("");
        assert!(!title.is_empty(), "{item} ({act:?}): empty panel title");
        assert!(parts.clone().next().is_some(), "{item} ({act:?}): no consequence line");
        for line in text.split('\n') {
            assert!(
                crate::draw::text_width(line) <= inner,
                "{act:?}: {line:?} is {} px, the panel holds {inner}",
                crate::draw::text_width(line)
            );
        }
        assert!(text.split('\n').count() <= 4, "{act:?}: title and three lines at most");
    }
    // the texts the brief fixes
    assert_eq!(
        panel_text(Act::Restore),
        "Restore TABLE.BIN\nWrites the original firmware's settings\nfile with this scope's calibration.\nThis firmware does not use the file."
    );
    assert_eq!(
        panel_text(Act::Unsafe),
        "Unsafe drive\nRestarts as a USB drive for check disk\nor format on a PC. TABLE.BIN is not\nprotected there. Power key: off."
    );
}

/// Writes the review renders of the Restore item, both panels and the boot note when HDS_RENDER_DIR
/// is set (PPM; the caller converts them to PNG).
#[test]
fn write_restore_renders_when_asked() {
    let Ok(dir) = std::env::var("HDS_RENDER_DIR") else { return };
    let scene =
        |act_slot: Option<(u8, u32)>, note: Option<(&str, crate::note::Tone)>, name: &str| {
            let mut m = Menu::new();
            m.user.set_table_restore(true);
            m.key(Key::System, 0);
            m.key(Key::F4, 10);
            if let Some((slot, at)) = act_slot {
                m.key([Key::F1, Key::F2, Key::F3, Key::F4][slot as usize], at);
            }
            let n = note.map(|(t, tone)| crate::note::Note::showing(t, tone));
            let img = crate::tests::image(|f| {
                crate::main_screen::draw(f, &crate::main_screen::REFERENCE_VIEW);
                crate::menu::draw(f, &crate::menu::view(&m, &m.user, 0));
                if let Some(n) = &n {
                    n.draw(f);
                }
            });
            crate::tests::write_ppm(&img, &std::format!("{dir}/{name}.ppm"));
        };
    scene(
        None,
        Some(("TABLE.BIN changed: System 2/2 > Restore", crate::note::Tone::Hint)),
        "restore_item_and_note",
    );
    scene(Some((2, 20)), None, "restore_panel");
    // the Unsafe drive panel: System > System page, F4 armed
    let mut m = Menu::new();
    m.key(Key::System, 0);
    m.key(Key::F2, 10);
    m.key(Key::F4, 20);
    let img = crate::tests::image(|f| {
        crate::main_screen::draw(f, &crate::main_screen::REFERENCE_VIEW);
        crate::menu::draw(f, &crate::menu::view(&m, &m.user, 0));
    });
    crate::tests::write_ppm(&img, &std::format!("{dir}/unsafe_panel.ppm"));
    let img = crate::tests::image(|f| {
        crate::main_screen::draw(f, &crate::main_screen::REFERENCE_VIEW);
        crate::note::Note::showing(
            "Drive not usable: System > System > Unsafe",
            crate::note::Tone::Error,
        )
        .draw(f);
    });
    crate::tests::write_ppm(&img, &std::format!("{dir}/nostore_note.ppm"));
}

/// A protocol set from the console while the Decode menu (or its Setup) is open: the menu
/// follows to the Input item and the Setup of the new protocol; Off gives the Off menu.
#[test]
fn console_protocol_change_reaches_the_open_decode_menu() {
    use scope_core::decode::menu::{Protocol, with_protocol};
    let mut m = field_menu(&[Key::Measure, Key::F4, Key::F1]);
    m.key(Key::F1, 10); // Decode: UART
    assert!(core::ptr::eq(m.current().unwrap().0, &raw const MEASURE_DECODE));
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::I2c));
    assert!(!m.tick(20));
    assert_eq!(m.current().unwrap().0.id, MenuId::DecodeI2c, "I2C: its Inputs item");
    // the Setup of SPI replaces the open UART Setup
    let mut m = field_menu(&[Key::Measure, Key::F4, Key::F1]);
    m.key(Key::F1, 10);
    m.key(Key::F3, 20); // Setup >
    assert_eq!(m.current().unwrap().0.id, MenuId::DecodeSetup);
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::Spi));
    m.tick(30);
    assert_eq!(m.current().unwrap().0.id, MenuId::DecodeSpi, "the old Setup is gone");
    m.key(Key::F3, 40);
    assert_eq!(m.current().unwrap().0.id, MenuId::DecodeSetupSpi, "its Setup opens");
    // a path without a Decode menu is untouched
    let mut m = field_menu(&[Key::Measure]);
    let before = m.current().map(|c| c.0.id);
    m.user.set_decode(with_protocol(m.user.decode(), Protocol::Can));
    m.tick(50);
    assert_eq!(m.current().map(|c| c.0.id), before);
}
