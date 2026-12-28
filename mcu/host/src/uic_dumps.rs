//! `uirender --uic-dumps <dir>`: the FRAME? dumps (`uic_<scene>.txt`, the `--bar-dumps` writer) of
//! the fresh-look scenes that a layout check judges, and `uic_scenes.txt`, one line per scene
//! `scene<TAB>keys[<TAB>why]`: `keys` = the key names (console `KEY` names, space separated) that
//! reach the scene from its start state (empty = the start state itself); `-` = the fixture sets
//! the state directly (a keypad cannot reach it) and `why` says why. A key-reachable scene is built
//! by playing exactly those keys through the product code (`Menu::key`, `GenUi::key`, the note
//! rules of the fw), so index and picture cannot drift apart. Start states: scope scenes = the
//! scope screen at power-up; gen_* = the GEN screen at power-up; dmm_* = DMM screen entered.
use crate::scene::{Group, Scene, scenes};
use scope_core::timebase::Tb;
use std::{fs, path::Path};
use ui::fixture::Fixture;
use ui::menu::{Act, Event, Key, Menu, Setting, UserSettings};
use ui::note::Message;
use ui::screen::{Overlay, Page};

fn names(keys: &[Key]) -> String {
    keys.iter().map(|k| k.name()).collect::<Vec<_>>().join(" ")
}

/// The scope-screen menu after `keys` (10 ms apart, as the bar dumps) and the last event; `set`
/// puts settings in first, as the menu finds them when the keys open it.
pub fn menu_after(
    keys: &[Key],
    set: impl FnOnce(&mut UserSettings),
) -> (Menu, UserSettings, Event) {
    let fft = scope_core::fft::Fft::default().menu_options();
    let (mut m, mut u) = (Menu::new(), UserSettings::new());
    set(&mut u);
    let mut last = Event::Ignored;
    for (i, k) in keys.iter().enumerate() {
        last = m.key(&mut u, fft, *k, 10 * i as u32).event;
    }
    (m, u, last)
}

/// `menu_after` for the `--bar-dumps` and `--uic-dumps` scenes: the save-file kind and number
/// (`file`) set first, no event.
pub fn menu_open(keys: &[Key], file: Option<(u8, u8)>) -> (Menu, UserSettings) {
    let (m, u, _) = menu_after(keys, |u| {
        if let Some((kind, number)) = file {
            u.set(Setting::FileKind, kind);
            u.set(Setting::FileNumber, number);
        }
    });
    (m, u)
}

/// The scope screen over `fx` after `keys` (the menu state they leave), with `overlay`.
fn scope_scene(
    name: &'static str,
    fx: &Fixture,
    keys: &[Key],
    overlay: Overlay<ui::about::About<'_>>,
    why: &'static str,
) -> Scene {
    let (m, u, _) = menu_after(keys, |_| ());
    let s = fx.screen(Page::Scope, &m, &u, overlay);
    Scene::product(name, &s, false).indexed(names(keys), why)
}

/// The GEN screen after `keys` from the power-up GenUi, with the note line the fw raises for the
/// last key (limit refusals, scope keys on the GEN screen: ui::note).
fn gen_scene(name: &'static str, keys: &[Key]) -> Scene {
    let fx = gen_fixture(keys);
    let (m, u) = (Menu::new(), UserSettings::new());
    let scr = fx.screen(Page::Gen, &m, &u, Overlay::None);
    Scene::product(name, &scr, false).indexed(names(keys), "")
}

/// The GEN fixture after `keys`: settings, edit state and the note the product raises for the last
/// key.
fn gen_fixture(keys: &[Key]) -> Fixture {
    let mut fx = Fixture::default();
    let (mut s, mut g) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    for k in keys {
        let _ = g.key(&mut s, *k);
        if ui::note::scope_key_refused(*k) {
            fx.note.show(0, Message::ScopeKey(*k));
        } else if let Some(message) = g.limit_message(&s) {
            // the product's rule (key_route::gen_limit_notes): amplitude, offset, frequency, edge
            fx.note.show(0, message);
        }
    }
    fx.gen = s;
    fx.gen_ui = g;
    fx
}

pub fn build() -> Vec<Scene> {
    use Key::*;
    let fx = Fixture::default();
    // About: SYSTEM F2 (System page) F2 = About (Event::Do(Act::About) opens the panel; the panel
    // is the overlay over the closed bar)
    let about = ui::about::About {
        model: "HDS307S",
        serial: "0001",
        firmware: "0.1",
        image_id: 0x53C3,
        v3: Some((1, 0xa07b)),
        on_ms: 3_725_000,
        display: scope_core::display_id::DisplayKind::Type1,
    };
    let keys = [System, F2, F2];
    assert_eq!(menu_after(&keys, |_| ()).2, Event::Do(Act::About), "SYSTEM F2 F2 opens About");
    let (closed, user) = (Menu::new(), UserSettings::new());
    let s = fx.screen(Page::Scope, &closed, &user, Overlay::About(about));
    let mut v = vec![Scene::product("about", &s, false).indexed(names(&keys), "")];
    // cursor_time_us: Measure > Cursor (key F2) > Type (key F1) three times = Time; the timebase is
    // a knob / SCPI setting, not a menu key
    let mut fx_us = Fixture::default();
    assert_eq!(Tb::Us100.label(), "100us");
    fx_us.shown.tb = Tb::Us100;
    let keys = [Measure, F2, F1, F1, F1];
    assert_eq!(menu_after(&keys, |_| ()).1.get(Setting::CursorType), 3, "Type Time");
    v.push(scope_scene(
        "cursor_time_us",
        &fx_us,
        &keys,
        Overlay::None,
        "timebase 100us/div (tb 13) set directly in the fixture; the unit script sets it first",
    ));
    // measure_type_list: Measure > Auto (key F1) > Type (key F3) opens the list on the first entry,
    // nothing ticked
    let keys = [Measure, F1, F3];
    let (m, u, _) = menu_after(&keys, |_| ());
    assert!(m.list_open() && u.measures() == 0);
    v.push(scope_scene("measure_type_list", &fx, &keys, Overlay::None, ""));
    // the list shows a 13-entry window around the highlight (17 entries: ui fresh_look menu_bar
    // peek_window): the highlight at 7..10 scrolls it by 1..4 entries (highlight on window row 6),
    // the other highlights keep it at the ends
    for (name, at) in [
        ("measure_type_list_at7", 7usize),
        ("measure_type_list_at8", 8),
        ("measure_type_list_at9", 9),
        ("measure_type_list_at10", 10),
    ] {
        let mut keys = vec![Measure, F1, F3];
        keys.extend(std::iter::repeat_n(Down, at));
        let (m, u, _) = menu_after(&keys, |_| ());
        assert!(m.list_open() && m.type_highlight() as usize == at && u.measures() == 0);
        v.push(scope_scene(
            name,
            &fx,
            &keys,
            Overlay::None,
            "the Type list scrolled: highlight on window row 6",
        ));
    }
    // measure_mean_readout: Down x6 to Mean, F3 ticks it, Return closes the list (the menu stays);
    // a value of -50 mV at the BNC (10X probe: -500.0mV) in the fixture
    let mut fx_mean = Fixture::default();
    fx_mean.meas.values[6] = Some(scope_core::measure::Value::Uv(-50_000));
    let keys = [Measure, F1, F3, Down, Down, Down, Down, Down, Down, F3, Return];
    let (m, u, _) = menu_after(&keys, |_| ());
    assert!(!m.list_open() && u.measures() == 1 << 6, "only Mean ticked, list closed");
    v.push(scope_scene("measure_mean_readout", &fx_mean, &keys, Overlay::None, "the Mean value (-500.0mV = -50 mV x 10X probe) is the fixture's; the unit shows its own measurement"));
    v.push(gen_scene("gen_freq", &[]));
    v.push(gen_scene("gen_period", &[F2]));
    v.push(gen_scene("gen_load", &[F4, F4, F4]));
    v.push(gen_scene("gen_limit_note", &[F4, Up, Up]));
    v.push(gen_scene("gen_scope_key", &[Ch1]));
    // dmm_failed: the link fails after the 10 s start timeout (DMMPWR 0): a time and a power state,
    // not a key
    let mut fx_dmm = Fixture::default();
    fx_dmm.dmm_ui.enter();
    fx_dmm.dmm_ui.start_timeout();
    assert_eq!(fx_dmm.dmm_ui.meter(), dmm::Meter::Failed);
    let (m, u) = (Menu::new(), UserSettings::new());
    let s = fx_dmm.screen(Page::Dmm, &m, &u, Overlay::None);
    v.push(Scene::product("dmm_failed", &s, false).indexed(
        String::new(),
        "Meter::Failed set directly: the start timeout (10 s) with DMMPWR 0 is not a key",
    ));
    v
}

/// `--uic-dumps`: the dumps and the index in `dir`.
pub fn run(dir: &Path) -> Result<(), String> {
    crate::screens::make_dir(dir)?;
    let mut index = String::new();
    for sc in scenes(Group::Uic) {
        let txt = dir.join(format!("uic_{}.txt", sc.name));
        fs::write(&txt, crate::bar_dumps::frame_dump_text(&sc.img))
            .map_err(|e| format!("{}: {e}", txt.display()))?;
        crate::screens::put_png(&sc.img, &dir.join(format!("uic_{}.png", sc.name)), 1)?;
        index.push_str(&format!(
            "{}\t{}",
            sc.name,
            if sc.keys.is_empty() && !sc.why.is_empty() { "-" } else { &sc.keys }
        ));
        if !sc.why.is_empty() {
            index.push_str(&format!("\t{}", sc.why));
        }
        index.push('\n');
        println!("{}", txt.display());
    }
    let idx = dir.join("uic_scenes.txt");
    fs::write(&idx, index).map_err(|e| format!("{}: {e}", idx.display()))
}

#[cfg(test)]
mod tests {
    /// `--uic-dumps` writes a dump per scene (each with the FRAME rows and an end line) and the
    /// index with one line per scene.
    #[test]
    fn uic_dumps_write_all_scenes_and_the_index() {
        let dir = crate::scratch::Scratch::new("uic_dumps");
        super::run(&dir).unwrap();
        let index = std::fs::read_to_string(dir.join("uic_scenes.txt")).unwrap();
        let lines: Vec<&str> = index.lines().collect();
        assert_eq!(lines.len(), super::build().len(), "{index}");
        for l in &lines {
            let name = l.split('\t').next().unwrap();
            let dump = std::fs::read_to_string(dir.join(format!("uic_{name}.txt"))).unwrap();
            assert!(
                dump.lines().count() > crate::HEIGHT && dump.len() > 1000,
                "{name}: dump too small"
            );
            assert!(l.contains('\t'), "{l}: no keys column");
        }
    }
}

#[cfg(test)]
mod gen_note_tests {
    use super::*;

    /// The GEN scenes raise the note of the product rule (`GenUi::limit_message`, called by
    /// `app::key_route::gen_limit_notes`): the offset and frequency limits show, not the amplitude
    /// limit alone.
    #[test]
    fn the_gen_scene_note_is_the_product_note_of_every_limit() {
        use Key::{Down, F1, F2, F4, Left, Up};
        for (keys, text) in [
            (&[F4, Up, Up][..], "Max 2.500Vpp at 50\u{3a9}"),
            (&[F4, F4, Left, Up], "Max offset 0.750V at this amplitude"),
            (&[Down], "Min 0.1Hz"),
            (&[F2, Down], "Max 30.000MHz for Sine"),
            (&[F2, F1, Down], "Max 6.000MHz for Square"),
            (&[F4, Down], "At limit"),
        ] {
            assert_eq!(gen_fixture(keys).note.text(), Some(text), "{keys:?}");
        }
    }
}
