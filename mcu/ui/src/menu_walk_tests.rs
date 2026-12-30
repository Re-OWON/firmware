//! Host tests over every page of every menu: what each key answers there, and the steps of each
//! packed field.
extern crate std;
use crate::menu::*;
use crate::menu_harness::{bar_view, every_menu_page};
use scope_core::acq::TrigKind;
use scope_core::decode::menu::DecodeItem;
use scope_core::fft::MenuItem;
use std::vec::Vec;

const F_KEYS: [Key; 4] = [Key::F1, Key::F2, Key::F3, Key::F4];

/// The choices that together show every item: the power-up ones, then each choice that swaps items
/// in.
fn users() -> Vec<UserSettings> {
    let new = UserSettings::new;
    let mut users = std::vec![new()];
    for kind in 1..=TrigKind::Serial as u8 {
        let mut u = new();
        u.set(Setting::TriggerType, kind);
        users.push(u);
    }
    for protocol in 1..DecodeItem::Decode.options_in(new().decode()) {
        let mut u = new();
        u.set_decode(DecodeItem::Decode.put(u.decode(), protocol));
        users.push(u);
    }
    for kind in 1..=FileKind::DecodeLog as u8 {
        let mut u = new();
        u.set(Setting::FileKind, kind);
        users.push(u);
    }
    let mut u = new();
    u.set_hold(scope_core::hold::HOLD_OPTIONS.count() as u8 - 1); // Mask: "On fail" shows
    u.set(Setting::CursorType, 1);
    u.set_bode_running(true);
    users.push(u);
    users
}

/// `UserSettings::set` takes any number: a choice past the options of its item would walk a state
/// no key can make.
#[test]
fn the_walked_users_choose_only_options_of_the_menu() {
    for user in users() {
        for (name, page_menu) in every_menu_page(&user) {
            let (def, page) = page_menu.current().unwrap();
            for item in shown_page_for(def, page, &user) {
                if let Item::Choice { setting, options, .. } = item {
                    let choice = user.get(setting);
                    assert!((choice as usize) < options.count(), "{name} {setting:?} = {choice}");
                }
            }
        }
    }
}

/// The event a press on a `Field` item answers: the same for the first press (an F key) and each
/// step after it. `shown` = the option the field shows after the press.
fn field_answer(item: Field, key: Key, options: usize, serial: bool, shown: u8) -> Event {
    match item {
        Field::Fft(i) if key == Key::Up && options > 2 => Event::FftBack(i),
        Field::Fft(i) => Event::Fft(i),
        Field::Show => Event::Set(Setting::MeasureOn, u8::from(shown != 0)),
        Field::Segments => Event::Do(Act::Segments),
        Field::Math | Field::MathCutoff | Field::Invert(_) => Event::Reapply,
        Field::Decode(_) if serial => Event::Reapply,
        _ => Event::Redraw,
    }
}

/// Each F key on each page answers by the item over it: the event, the menu it opens and what it
/// arms. The first press of a `Field` answers like each step of
/// `each_field_steps_through_its_options_and_wraps_at_both_ends`, which also checks the value it
/// takes.
#[test]
fn each_f_key_on_every_menu_page_answers_by_its_item() {
    let mut pressed = 0;
    for user in users() {
        for (name, page_menu) in every_menu_page(&user) {
            let (def, page) = page_menu.current().unwrap();
            for (slot, item) in shown_page_for(def, page, &user).into_iter().enumerate() {
                let mut m = page_menu.clone();
                let event = m.key(F_KEYS[slot], 10);
                let at = std::format!("{name} F{} {item:?}", slot + 1);
                pressed += 1;
                let mut open = (def.id, page);
                let mut armed = None;
                let expected = match item {
                    Item::Empty | Item::Info { .. } => Event::Ignored,
                    Item::Choice { setting, options, .. } => {
                        let n = options.count() as u8;
                        let next = (1..=n)
                            .map(|k| (user.get(setting).min(n - 1) + k) % n)
                            .find(|&v| user.allowed(setting, v));
                        let mut after = user;
                        after.set(setting, next.unwrap());
                        assert_eq!(m.peek_slot(), Some(slot as u8), "{at}: the peek list");
                        assert_eq!(m.get(setting), after.get(setting), "{at}: the next option");
                        Event::Set(setting, after.get(setting))
                    }
                    Item::Radio { setting, value, .. } => {
                        assert_eq!(m.get(setting), value, "{at}");
                        Event::Set(setting, value)
                    }
                    Item::Checklist { .. } => {
                        assert!(m.list_open(), "{at}: the popup");
                        assert_eq!(m.user, user, "{at}: the first press checks nothing");
                        Event::Redraw
                    }
                    Item::Field { item, options, .. } => {
                        if item == Field::Decode(DecodeItem::Decode) {
                            open = (decode_def(m.decode()).id, 0);
                        }
                        let serial = user.get(Setting::TriggerType) == TrigKind::Serial as u8;
                        let shown = (user.show() + 1) % options.count().max(1) as u8;
                        field_answer(item, F_KEYS[slot], options.count(), serial, shown)
                    }
                    Item::Action { act: Act::BodeGo, .. } => {
                        assert!(m.user.bode_running() && m.user.trend(), "{at}");
                        Event::Redraw
                    }
                    Item::Action { act: Act::BodeStop, .. } => {
                        assert!(!m.user.bode_running(), "{at}");
                        Event::Redraw
                    }
                    Item::Action { confirm: true, .. } => {
                        armed = Some(slot as u8);
                        Event::Redraw
                    }
                    Item::Action { act, .. } => Event::Do(act),
                    Item::Sub { menu, .. } => {
                        let of_protocol = menu.id == MenuId::MeasureDecode;
                        open =
                            (if of_protocol { decode_def(user.decode()).id } else { menu.id }, 0);
                        Event::Redraw
                    }
                    Item::Next => {
                        let n = def.pages.len() as u8;
                        let next = (1..=n)
                            .map(|k| (page + k) % n)
                            .find(|&p| p == page || page_reachable(def, p, &user));
                        open = (def.id, next.unwrap());
                        Event::Redraw
                    }
                };
                assert_eq!(event, expected, "{at}");
                assert_eq!(m.current().map(|(d, p)| (d.id, p)), Some(open), "{at}: the open page");
                assert_eq!(m.confirm_slot(), armed, "{at}: the confirm prompt");
            }
        }
    }
    assert!(pressed > 1000, "{pressed} presses: the walk reaches the pages");
}

/// The other keys on each page: Return goes one level up, a menu key opens its menu (or closes it
/// when it is the open one), every key without a menu is handed back and changes nothing.
#[test]
fn each_other_key_on_every_menu_page_moves_the_menu_or_is_handed_back() {
    let user = UserSettings::new();
    for (name, page_menu) in every_menu_page(&user) {
        let levels = name.matches('>').count() + 1;
        for key in Key::ALL.into_iter().filter(|k| !F_KEYS.contains(k)) {
            let mut m = page_menu.clone();
            let event = m.key(key, 10);
            let at = std::format!("{name} {key:?}");
            assert_eq!(m.user, user, "{at}: no choice changes");
            if key == Key::Return {
                assert_eq!((event, m.is_open()), (Event::Redraw, levels > 1), "{at}");
                continue;
            }
            if key == Key::Chan {
                // the channel key is a menu key (state.rs channel_key): the other channel's menu
                // menu is open, else the last one's
                let was = page_menu.current().unwrap().0.id;
                let id = m.current().map(|(d, _)| (d.id, m.is_open()));
                assert_eq!(event, Event::Redraw, "{at}");
                match was {
                    MenuId::Ch1 => assert_eq!(id, Some((MenuId::Ch2, true)), "{at}"),
                    MenuId::Ch2 => assert_eq!(id, Some((MenuId::Ch1, true)), "{at}"),
                    _ => assert!(matches!(id, Some((MenuId::Ch1 | MenuId::Ch2, true))), "{at}"),
                }
                continue;
            }
            let Some((_, def)) = TOP.iter().find(|(k, _)| *k == key) else {
                assert_eq!(event, Event::Ignored, "{at}");
                assert_eq!(m.path_code(&user), page_menu.path_code(&user), "{at}");
                continue;
            };
            let closes = levels == 1 && page_menu.current().unwrap().0.id == def.id;
            let open = if closes { None } else { Some((def.id, 0)) };
            assert_eq!(event, Event::Redraw, "{at}");
            assert_eq!(m.current().map(|(d, p)| (d.id, p)), open, "{at}");
        }
    }
}

/// Each packed field with a list goes through its options in order: the press (and Down) from the
/// last one shows the first, Up from the first one the last; each step returns the event of its
/// field.
#[test]
fn each_field_steps_through_its_options_and_wraps_at_both_ends() {
    let segments = SegShown { count: 1, max: 16, held: false, finished: 0, k: 0, ts_clocks: 0 };
    let mut fields = Vec::new();
    for user in users() {
        for (name, page_menu) in every_menu_page(&user) {
            let (def, page) = page_menu.current().unwrap();
            for (slot, item) in shown_page_for(def, page, &user).into_iter().enumerate() {
                let Item::Field { item, options, .. } = item else { continue };
                if options.count() < 2 {
                    continue;
                }
                let at = std::format!("{name} {item:?}");
                let mut m = page_menu.clone();
                m.menu.set_inputs(m.menu.inputs().with_segments(segments));
                let show_start = m.user.show();
                let mut step = |key: Key| {
                    let serial = m.get(Setting::TriggerType) == TrigKind::Serial as u8;
                    let event = m.key(key, 10);
                    let (_, shown, entries) = bar_view(&m).peek_shown().expect("the peek list");
                    assert_eq!(entries, options, "{at}");
                    let expected = field_answer(item, key, options.count(), serial, shown);
                    assert_eq!(event, expected, "{at} {key:?} -> {shown}");
                    shown
                };
                // the options the field can take here: with Math off no FFT source Math, a decode
                // item by its protocol
                let mut can: Vec<u8> = (0..options.count() as u8).collect();
                match item {
                    Field::Fft(MenuItem::Source) => can.retain(|&v| v != 2),
                    Field::Decode(i) => can.truncate(usize::from(i.options_in(user.decode()))),
                    _ => {}
                }
                let first = step(F_KEYS[slot]);
                if item == Field::Show {
                    // the value is the next one of the cycle, not what the code under test shows
                    assert_eq!(
                        first,
                        (show_start + 1) % options.count() as u8,
                        "{at}: first press"
                    );
                }
                let from = can.iter().position(|&v| v == first).unwrap();
                for k in 1..=can.len() {
                    assert_eq!(step(Key::Down), can[(from + k) % can.len()], "{at} Down {k}");
                }
                for k in 1..=can.len() {
                    let back = (from + can.len() - k) % can.len();
                    assert_eq!(step(Key::Up), can[back], "{at} Up {k}");
                }
                if !fields.contains(&item) {
                    fields.push(item);
                }
            }
        }
    }
    assert!(fields.len() >= 25, "{} fields: {fields:?}", fields.len());
}

/// Each menu is walked over all of its own pages: the Decode item opens the Setup of the protocol
/// in use, whose page count is not the UART one.
#[test]
fn every_page_of_the_menu_a_path_opens_is_walked() {
    for user in users() {
        let mut seen: Vec<(std::string::String, usize, usize)> = Vec::new();
        for (name, m) in every_menu_page(&user) {
            let (def, _) = m.menu.current().expect("an open menu");
            let menu = name.rsplit_once("/p").map(|(a, _)| std::string::String::from(a)).unwrap();
            match seen.iter_mut().find(|(n, _, _)| *n == menu) {
                Some(e) => e.2 += 1,
                None => seen.push((menu, def.pages.len(), 1)),
            }
        }
        for (menu, pages, walked) in seen {
            assert_eq!(walked, pages, "{menu}: pages walked / pages of the menu");
        }
    }
}
