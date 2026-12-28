//! The scenes of the host tool, one table. A scene is a name and its picture; the pictures come
//! through one of three drawing APIs: a `ui::main_screen` view (the fresh-look pictures), the
//! product `ui::screen::draw` of a `Screen`, or a reference drawer of `ui::screens::ALL`. The
//! constructors of `Scene` take one each, `scenes` is the table every writer and the
//! `--fresh-check` read.
use crate::{render, uic_dumps};
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;
use ui::main_screen::{MainView, Pill};
use ui::screen::Screen;
use ui::{Frame, Image};

/// One scene: the name, the keys column and the why column of the `--uic-dumps` index (empty for
/// the groups without one) and the picture.
pub struct Scene {
    pub name: String,
    pub keys: String,
    pub why: &'static str,
    pub img: Box<Image>,
}

/// The writers (and the check) that read a scene list.
#[derive(Clone, Copy)]
pub enum Group {
    /// `--fresh-check` / `--fresh-ref`: the fresh-look views against the saved pictures.
    Fresh,
    /// `--hor-tag`: every acquisition tag of the HOR cell.
    HorTag,
    /// `--screens`: the reference screens of `ui::screens::ALL`.
    Reference,
    /// `--product`: the product screens.
    Product,
    /// `--bar-dumps`: the product menu screens.
    Bar,
    /// `--uic-dumps`: the scenes of the unit checks.
    Uic,
}

/// The scenes of `group`, in the order their writer lists them.
pub fn scenes(group: Group) -> Vec<Scene> {
    match group {
        Group::Fresh => fresh(),
        Group::HorTag => hor_tag(),
        Group::Reference => reference(),
        Group::Product => product(),
        Group::Bar => crate::bar_dumps::build(),
        Group::Uic => uic_dumps::build(),
    }
}

impl Scene {
    /// The picture `draw` fills as the firmware sweeps it (the base of every constructor).
    pub fn drawn(name: impl Into<String>, draw: impl FnMut(&mut Frame)) -> Scene {
        Scene { name: name.into(), keys: String::new(), why: "", img: render(draw) }
    }
    /// A product screen through `ui::screen::draw`.
    pub fn product(name: impl Into<String>, s: &Screen<'_>, held: bool) -> Scene {
        Scene::drawn(name, |f| ui::screen::draw(f, s, held))
    }
    /// A main-screen view through `ui::main_screen::draw`.
    pub fn main(name: impl Into<String>, v: &MainView<'_>) -> Scene {
        Scene::drawn(name, |f| ui::main_screen::draw(f, v))
    }
    /// A main-screen view with the menu over it, in `screen::draw`'s order: the main screen, the
    /// status cells at the menu stage, the menu.
    pub fn main_menu(
        name: impl Into<String>,
        v: &MainView<'_>,
        menu: &ui::menu::Menu,
        user: &ui::menu::UserSettings,
    ) -> Scene {
        Scene::drawn(name, |f| {
            ui::main_screen::draw(f, v);
            ui::main_screen::menu_cells(f, v);
            ui::menu::draw(f, &ui::menu::view(menu, user, 0));
        })
    }
    /// A reference screen of `ui::screens::ALL`.
    pub fn reference(name: impl Into<String>, draw: fn(&mut Frame)) -> Scene {
        Scene::drawn(name, draw)
    }
    /// The same scene with its `--uic-dumps` index columns.
    pub fn indexed(self, keys: String, why: &'static str) -> Scene {
        Scene { keys, why, ..self }
    }
}

/// The scope-screen view of the `--fresh-check` pictures (`scope_trig_ch1_focus`: Trig, focus CH1,
/// CH2 on; `scope_stop_trigger_focus`: Stop, TRIG focus, CH2 off).
pub(crate) fn scope_view(
    pill: ui::main_screen::Pill,
    mode: &'static str,
    focus: Focus,
    ch2_on: bool,
) -> ui::main_screen::MainView<'static> {
    use ui::main_screen::{ChannelView, Coupling, MainView, PowerShown, Quantity};
    let ch = |on: bool, tag, zero_row| ChannelView {
        on,
        tag,
        scale: Quantity { number: "1.00", unit: "V" },
        coupling: Coupling::Dc,
        zero_row,
    };
    MainView {
        mode,
        pill,
        acq_tag: "Sa",
        acq_lp: false,
        ets: scope_core::hold::EtsState::Off,
        record_len: "8K",
        running: pill != ui::main_screen::Pill::Stop,
        // the look's time/div label and zero T offset (fresh_look main_chrome::CHROME_PREFIX,
        // CHROME_ZERO)
        timebase: Quantity { number: "500", unit: "μs" },
        trig_delay: "0.000s",
        window: (150, 190),
        trig_col_bar: 172,
        power: PowerShown { external: true, battery_bars: Some(3), ..PowerShown::default() },
        ch: [ch(true, "1", 69), ch(ch2_on, "2", 169)],
        focus,
        sample_rate: "250kSa/s",
        trig_source: ChannelId::Ch1,
        trig_label: "CH1:DC",
        rising: true,
        trig_level: Quantity { number: "400", unit: "mV" },
        trig_coupling: Coupling::Dc,
        trig_level_row: 109,
        trig_time_col: 160,
        trig_pos_shown: true,
        menu_open: false,
    }
}

/// The DMM state of the `--fresh-check` DMM page: DC V 1.234 V (ui dmm_tests `DCV`), then Run/Stop
/// = HOLD.
fn dmm_hold() -> dmm::Session {
    let mut d = dmm::Session::new();
    let _ = d.enter();
    let _ = d.frame(&[0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0]);
    let _ = ui::dmm_screen::key(&mut d, ui::menu::Key::RunStop);
    d
}

/// The `--fresh-check` scenes as the product draws them today, in check order, the views of the
/// saved references: `scope_trig_ch1_focus` and `scope_stop_trigger_focus` (`scope_view`),
/// `dmm_hold`, `gen_output_on` (output on, power-up cursor), and the menu pages over the scope
/// view: `menu_trigger_page2` = the Trigger menu page 2 from keys Trigger, F4;
/// `menu_trigger_serial_5_pages` = the same in Mode Serial = 5 pages;
/// `menu_ch1_coupling_peek_list` = the CH1 menu (probe 1X) with the Coupling peek list from keys
/// Ch1, F2, F2, F2 under PEEK_MS, no tick.
fn fresh() -> Vec<Scene> {
    use ui::main_screen::PowerShown;
    let power = PowerShown { external: true, battery_bars: Some(3), ..Default::default() };
    let mut out = vec![
        Scene::main(
            "scope_trig_ch1_focus",
            &scope_view(Pill::Trig, "Trig", Focus::Channel(ChannelId::Ch1), true),
        ),
        Scene::main(
            "scope_stop_trigger_focus",
            &scope_view(Pill::Stop, "Stop", Focus::Trigger, false),
        ),
    ];
    let dmm_view = ui::dmm_screen::view(&dmm_hold()).with_power(power);
    out.push(Scene::drawn("dmm_hold", |f| ui::dmm_screen::draw(f, &dmm_view)));
    let (mut gs, gu) = (ui::gen_screen::GenSettings::new(), ui::gen_screen::GenUi::new());
    gs.on = true;
    let gen_view = ui::gen_screen::view(&gs, &gu).with_power(power);
    out.push(Scene::drawn("gen_output_on", |f| ui::gen_screen::draw(f, &gen_view)));
    let trig = MainView { menu_open: true, ..scope_view(Pill::Trig, "Trig", Focus::Trigger, true) };
    let mut m = ui::menu::Menu::new();
    let mut u = ui::menu::UserSettings::new();
    m.key(&mut u, 0, ui::menu::Key::Trigger, 0);
    m.key(&mut u, 0, ui::menu::Key::F4, 10);
    out.push(Scene::main_menu("menu_trigger_page2", &trig, &m, &u));
    let mut u5 = ui::menu::UserSettings::new();
    u5.set(ui::menu::Setting::TriggerType, 6); // "Serial" (menu defs TRIG_MODES)
    let mut m5 = ui::menu::Menu::new();
    m5.key(&mut u5, 0, ui::menu::Key::Trigger, 0);
    m5.key(&mut u5, 0, ui::menu::Key::F4, 10);
    out.push(Scene::main_menu("menu_trigger_serial_5_pages", &trig, &m5, &u5));
    let mut m = ui::menu::Menu::new();
    let mut u = ui::menu::UserSettings::new();
    u.set(ui::menu::Setting::Ch1Probe, 0); // "1X" (menu PROBE options; the power-up choice is 10X)
    for (t, key) in [
        (0, ui::menu::Key::Ch1),
        (10, ui::menu::Key::F2),
        (20, ui::menu::Key::F2),
        (30, ui::menu::Key::F2),
    ] {
        m.key(&mut u, 0, key, t);
    }
    let ch1 = MainView {
        menu_open: true,
        ..scope_view(Pill::Trig, "Trig", Focus::Channel(ChannelId::Ch1), true)
    };
    out.push(Scene::main_menu("menu_ch1_coupling_peek_list", &ch1, &m, &u));
    out
}

/// The scope screen with every acquisition tag (`ui::main_screen::acq_tag`, low-pass off / on),
/// the HOR cell focused or not, both channel layouts.
fn hor_tag() -> Vec<Scene> {
    use ui::main_screen::acq_tag;
    let modes = [
        (scope_core::setup::AcqMode::Sample, "Sa"),
        (scope_core::setup::AcqMode::Peak, "Pk"),
        (scope_core::setup::AcqMode::HiRes, "HR"),
    ];
    let mut out = Vec::new();
    for (ch2, chs) in [(true, "dual"), (false, "single")] {
        for (focused, fs_name) in [(false, "unfocused"), (true, "focused")] {
            for lp in [false, true] {
                for (m, mn) in modes {
                    let focus =
                        if focused { Focus::Horizontal } else { Focus::Channel(ChannelId::Ch1) };
                    let view = MainView {
                        acq_tag: acq_tag(m),
                        acq_lp: lp,
                        ..scope_view(Pill::Trig, "Trig", focus, ch2)
                    };
                    let lp_word = if lp { "on" } else { "off" };
                    out.push(Scene::main(format!("hor_{mn}_lp{lp_word}_{fs_name}_{chs}"), &view));
                }
            }
        }
    }
    out
}

/// The reference screens of `ui::screens::ALL`.
fn reference() -> Vec<Scene> {
    ui::screens::ALL.iter().map(|&(name, draw)| Scene::reference(name, draw)).collect()
}

/// The product screens (scope plain, scope with the Measure bar + cursors + counter, About, GEN,
/// DMM) as `ui::screen::Screen` values, named `product_<name>`.
fn product() -> Vec<Scene> {
    use ui::menu::{Key, Menu, Setting, UserSettings};
    use ui::screen::{Overlay, Page};
    let mut fx = ui::fixture::Fixture::default();
    // CH1 values for the Show = On / Stats / All panels (the panels of the other entries are Off)
    use scope_core::measure::Kind;
    use scope_core::measure::Value::{MilliHz, Ps, Uv};
    let run = |d: i64| {
        let mut a = [None; scope_core::measure::Kind::COUNT];
        a[Kind::Freq.index()] = Some(MilliHz((1_000_000 + 1000 * d) as u64));
        a[Kind::Period.index()] = Some(Ps((1_000_000_000 - 1000 * d) as u64));
        a[Kind::Amp.index()] = Some(Uv(2_000_000 + 1000 * d));
        a[Kind::Min.index()] = Some(Uv(-1_000_000));
        a[Kind::Max.index()] = Some(Uv(1_000_000 + 1000 * d));
        a[Kind::PkPk.index()] = Some(Uv(2_000_000));
        a[Kind::Mean.index()] = Some(Uv(50_000 + d));
        a[Kind::Rms.index()] = Some(Uv(700_000));
        a[Kind::Rise.index()] = Some(Ps(40_000_000));
        a[Kind::Fall.index()] = (d != 2).then_some(Ps(42_000_000));
        a[Kind::PosWidth.index()] = Some(Ps(500_000_000));
        a[Kind::NegWidth.index()] = Some(Ps(500_000_000));
        a
    };
    for d in [0, -3, 5, 2] {
        fx.stats.push(&run(d), None);
    }
    fx.meas = ui::screen::MeasShown { values: run(2), ..ui::screen::MeasShown::NEW };
    let (plain, plain_u) = (Menu::new(), UserSettings::new());
    let (busy, busy_u, _) = uic_dumps::menu_after(&[Key::Measure], |u| {
        u.set(Setting::CursorType, 1);
        u.set(Setting::Counter, 1);
        u.set(Setting::MeasureOn, 1);
    });
    let (mut stats_u, mut all_u) = (UserSettings::new(), UserSettings::new());
    let mask_of = |kinds: &[Kind]| kinds.iter().fold(0u32, |m, k| m | (1 << k.index()));
    let stats = [Kind::Freq, Kind::Period, Kind::PkPk, Kind::Mean, Kind::Rms, Kind::Fall];
    stats_u.set_measures(mask_of(&stats));
    all_u.set_measures(mask_of(&[Kind::Freq]));
    stats_u.set_show(2);
    all_u.set_show(3);
    let about = ui::about::About {
        model: "HDS307S",
        serial: "0",
        firmware: "product",
        image_id: 0x1234,
        v3: Some((1, 2)),
        on_ms: 65_000,
        display: scope_core::display_id::DisplayKind::Type1,
    };
    let mut out = Vec::new();
    for (name, page, (menu, user), overlay, held) in [
        ("scope", Page::Scope, (&plain, &plain_u), Overlay::None, false),
        ("scope_stopped", Page::Scope, (&plain, &plain_u), Overlay::None, true),
        ("scope_menu", Page::Scope, (&busy, &busy_u), Overlay::None, false),
        ("scope_about", Page::Scope, (&plain, &plain_u), Overlay::About(about), false),
        ("scope_meas_stats", Page::Scope, (&plain, &stats_u), Overlay::None, false),
        ("scope_meas_all", Page::Scope, (&plain, &all_u), Overlay::None, false),
        ("gen", Page::Gen, (&plain, &plain_u), Overlay::None, false),
        ("dmm", Page::Dmm, (&plain, &plain_u), Overlay::None, false),
    ] {
        let s = fx.screen(page, menu, user, overlay);
        out.push(Scene::product(format!("product_{name}"), &s, held));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{Group, scenes, scope_view};
    use scope_core::focus::Focus;
    use ui::main_screen::Pill;

    /// A writer names its files by scene name: no group may list a name twice or be empty.
    #[test]
    fn every_group_lists_each_scene_name_once() {
        use Group::{Bar, Fresh, HorTag, Product, Reference, Uic};
        for group in [Fresh, HorTag, Reference, Product, Bar, Uic] {
            let names: Vec<String> = scenes(group).into_iter().map(|s| s.name).collect();
            assert!(!names.is_empty());
            let mut sorted = names.clone();
            sorted.sort();
            sorted.dedup();
            assert_eq!(sorted.len(), names.len(), "{names:?}");
        }
    }

    /// The run flag of a scope view follows its pill: Stop = stopped, Trig / Wait = running.
    #[test]
    fn the_run_flag_of_a_scope_view_follows_its_pill() {
        for (pill, running) in [(Pill::Stop, false), (Pill::Trig, true), (Pill::Wait, true)] {
            assert_eq!(scope_view(pill, "x", Focus::Trigger, true).running, running, "{pill:?}");
        }
    }
}
