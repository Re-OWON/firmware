//! Host tests of the key policy on the menu model (app::controls): menu choices -> apply_menu, the
//! stored focus -> arrow.
extern crate std;
use scope_core::fft::{Fft, MenuOptions};
use ui::menu::*;

/// The menu with its two owners' values, as the instrument runs it: the user's choices
/// (app::command::App::settings) and the FFT view's options (the take-run view config). Every other
/// method is the real menu's (Deref).
struct Menu {
    menu: ui::menu::Menu,
    user: UserSettings,
    fft: MenuOptions,
}

impl core::ops::Deref for Menu {
    type Target = ui::menu::Menu;
    fn deref(&self) -> &ui::menu::Menu {
        &self.menu
    }
}

impl Menu {
    fn new() -> Self {
        Menu {
            menu: ui::menu::Menu::new(),
            user: UserSettings::new(),
            fft: Fft::DEFAULT.menu_options(),
        }
    }

    /// A key as the instrument runs it: an `Event::Fft(item)` moves the view's item to its next
    /// option.
    fn key(&mut self, key: Key, now_ms: u32) -> Event {
        let e = self.menu.key(&mut self.user, self.fft, key, now_ms).event;
        if let Event::Fft(item) = e {
            self.fft = item.put(self.fft, (item.get(self.fft) + 1) % item.options());
        }
        if let Event::FftBack(item) = e {
            self.fft =
                item.put(self.fft, (item.get(self.fft) + item.options() - 1) % item.options());
        }
        e
    }

    fn set(&mut self, s: Setting, v: u8) {
        self.user.set(s, v);
    }

    fn values(&self) -> [u8; SETTINGS] {
        self.user.values()
    }

    fn set_values(&mut self, values: &[u8; SETTINGS]) {
        load_values(&mut self.user, values);
    }

    fn focus(&self) -> scope_core::focus::Focus {
        self.menu.focus(&self.user)
    }
}

/// Deep-depth 1 channel 64K -> CH2 on -> CH2 off gives K64, K32, K32 (the stored value; menu, SCPI
/// and HEAD read it), one Set event and one acquisition restart (apply_menu change -> start: one
/// CMD_ARM) per change. The HDS2202 has 32K from the start.
#[test]
fn second_channel_at_64k_stores_32k() {
    use crate::controls::{NO_MEANS, apply_menu};
    use scope_core::acq::Depth;
    let mut m = Menu::new();
    m.set(Setting::Ch2Switch, 1);
    m.set(Setting::RecordLength, LENGTH_64K);
    let mut s = scope_core::setup::Setup::default();
    assert!(apply_menu(&mut s, &m.user.acq_choices(), NO_MEANS, None));
    assert_eq!(s.depth, crate::board_facts::longest_record().0);
    let mut depths = std::vec::Vec::new();
    for _ in 0..2 {
        m.key(Key::Ch2, 0);
        let ev = m.key(Key::F1, 10); // Switch: Off -> On, then On -> Off
        m.key(Key::Ch2, 20);
        assert!(matches!(ev, Event::Set(Setting::Ch2Switch, _)), "{ev:?}");
        let restarts = u32::from(apply_menu(&mut s, &m.user.acq_choices(), NO_MEANS, None))
            + u32::from(apply_menu(&mut s, &m.user.acq_choices(), NO_MEANS, None));
        assert_eq!(restarts, 1, "one restart per change");
        depths.push(s.depth);
    }
    assert_eq!(depths, [Depth::K32, Depth::K32]);
    assert_eq!(m.values()[Setting::RecordLength as usize], LENGTH_32K);
    // set() (SCPI / loaded) coerces as well
    let mut l = Menu::new();
    l.set(Setting::RecordLength, LENGTH_64K);
    assert_eq!(l.values()[Setting::RecordLength as usize], LENGTH_32K, "two channels: 32K");
}

/// Must have: Trig key, Return, Up changes the trigger level and not the channel position. A focus
/// that derives Trigger only while the Trigger menu is open would let Up after Return move the
/// channel.
#[test]
fn trig_key_return_up_changes_the_trigger_level_and_not_the_channel_position() {
    use crate::controls::{NO_MEANS, arrow};
    use scope_core::focus::Arrow;
    let mut m = Menu::new();
    let mut s = scope_core::setup::Setup::default();
    m.key(Key::Trigger, 0);
    m.key(Key::Return, 10);
    assert!(!m.is_open());
    let (pos, level) = (s.ch[0].pos, s.trig_level_px);
    assert!(arrow(&mut s, m.focus(), Arrow::Up, NO_MEANS, None, 0));
    assert_eq!(s.ch[0].pos, pos, "channel position unchanged");
    assert_ne!(s.trig_level_px, level, "trigger level moved");
}

/// `set_values` (SCPI menu change, settings recall, Factory default) with Type None while the
/// stored focus is CURSOR: the arrows go to the focus before, not nowhere.
#[test]
fn focus_cursor_then_set_values_type_none_gives_the_focus_before_and_up_moves_it() {
    use crate::controls::{NO_MEANS, arrow};
    use scope_core::focus::{Arrow, Focus};
    let mut m = Menu::new();
    m.key(Key::Trigger, 0);
    m.key(Key::Measure, 10);
    m.key(Key::F2, 20);
    assert_eq!(m.key(Key::F1, 30), Event::Set(Setting::CursorType, 1));
    assert_eq!(m.focus(), Focus::Cursor);
    let mut v = m.values();
    v[Setting::CursorType as usize] = 0;
    m.set_values(&v);
    assert_eq!(m.focus(), Focus::Trigger, "Type None: the focus before");
    let mut s = scope_core::setup::Setup::default();
    let level = s.trig_level_px;
    assert!(arrow(&mut s, m.focus(), Arrow::Up, NO_MEANS, None, 0));
    assert_ne!(s.trig_level_px, level, "Up moved the trigger level");
    // Type on again (set_values): the stored CURSOR focus is back
    v[Setting::CursorType as usize] = 1;
    m.set_values(&v);
    assert_eq!(m.focus(), Focus::Cursor);
}

// The fw key route (`App::key`) on the command_tests unit (App, menu, engine, bus).
mod route {
    use crate::command_tests::Unit;
    use crate::key_route::{KeyRoute, KeyStep, KeyUi, route_of};
    use crate::scpi_tree::Mode;
    use ui::menu::{Act, Event, Key};

    /// DC V input, range 2, 1.234 V, auto (ui dmm_tests `DCV`): a chip frame, the DMM screen then
    /// takes keys.
    const DCV: [u8; 7] = [0x32, 0x04, 0xD2, 0x10, 0x01, 0x20, 0];

    /// One key through `App::key` alone, with the About page open or not (fw menu_key's first
    /// stage).
    fn step(u: &mut Unit, key: Key, about_open: bool) -> KeyStep {
        let mut k = KeyUi {
            menu: &mut u.menu,
            note: &mut u.note,
            dmm: &mut u.dmm,
            act: &mut u.act,
            redraw: &mut u.redraw,
            about_open,
        };
        u.app.key(&mut u.engine, &mut k, key, 1000)
    }

    /// The unit on `mode` (Mode key presses from the scope screen).
    fn on(mode: Mode) -> Unit {
        let mut u = Unit::boot();
        while u.app.mode() != mode {
            assert_eq!(u.key(Key::Mode), Event::Redraw);
        }
        u
    }

    #[test]
    fn shot_saves_the_image_on_every_screen() {
        for mode in [Mode::Osc, Mode::Dmm, Mode::Gen] {
            let mut u = on(mode);
            for about in [false, true] {
                assert_eq!(
                    step(&mut u, Key::Shot, about),
                    KeyStep::Done(Event::Do(Act::SaveImage)),
                    "{mode:?} about {about}"
                );
                assert_eq!(u.app.mode(), mode);
            }
            // the menu over the DMM / GEN rows open: Shot still saves and the menu stays
            if mode != Mode::Osc {
                assert!(matches!(
                    step(&mut u, Key::System, false),
                    KeyStep::Menu { overlay: true, .. }
                ));
                assert!(u.menu.is_open());
                assert_eq!(
                    step(&mut u, Key::Shot, false),
                    KeyStep::Done(Event::Do(Act::SaveImage))
                );
                assert!(u.menu.is_open());
            }
            // any other key with the About page open only closes it
            assert_eq!(step(&mut u, Key::F1, true), KeyStep::AboutClose);
            assert_eq!(u.app.mode(), mode);
        }
    }

    /// The Shot key touches no screen state: the note line and a Trigger Center wait stay (the
    /// save's own note replaces the line when it ends).
    #[test]
    fn shot_leaves_the_note_and_the_centre_wait() {
        let mut u = on(Mode::Osc);
        u.note = ui::note::Note::showing("Kept", ui::note::Tone::Info);
        let user = *u.app.user();
        u.app.centre.start(&user, true, 1000);
        assert_eq!(step(&mut u, Key::Shot, false), KeyStep::Done(Event::Do(Act::SaveImage)));
        assert_eq!(u.note.text(), Some("Kept"));
        assert!(u.app.centre.pending());
    }

    #[test]
    fn mode_closes_the_overlay_and_cycles() {
        let mut u = on(Mode::Dmm);
        assert!(matches!(step(&mut u, Key::System, false), KeyStep::Menu { overlay: true, .. }));
        assert!(u.menu.is_open());
        u.redraw = ui::sweep::Redraw::default();
        assert_eq!(step(&mut u, Key::Mode, false), KeyStep::Done(Event::Redraw));
        assert!(!u.menu.is_open());
        assert_eq!(u.app.mode(), Mode::Gen);
        assert_ne!(u.redraw, ui::sweep::Redraw::default());
        assert_eq!(step(&mut u, Key::Mode, false), KeyStep::Done(Event::Redraw));
        assert_eq!(u.app.mode(), Mode::Osc);
        assert_eq!(step(&mut u, Key::Mode, false), KeyStep::Done(Event::Redraw));
        assert_eq!(u.app.mode(), Mode::Dmm);
    }

    #[test]
    fn dmm_save_stops_a_running_log() {
        let mut u = on(Mode::Dmm);
        u.app.set_log_running(true);
        assert_eq!(step(&mut u, Key::Save, false), KeyStep::Done(Event::Redraw));
        assert_eq!(
            u.act,
            Some(Act::LogStop),
            "a running log: the Save key stops it (a stop is no drive write)"
        );
        u.app.set_log_running(false);
        assert_eq!(step(&mut u, Key::Save, false), KeyStep::Done(Event::Redraw));
        assert_eq!(u.act, Some(Act::LogStart));
    }

    #[test]
    fn dmm_save_starts_the_log() {
        let mut u = on(Mode::Dmm);
        assert_eq!(step(&mut u, Key::Save, false), KeyStep::Done(Event::Redraw));
        assert_eq!(u.act, Some(Act::LogStart));
        assert!(!u.menu.is_open());
        assert_eq!(u.dmm.queued(), None);
    }

    #[test]
    fn dmm_key_asks_for_a_chip_plan() {
        let mut u = on(Mode::Dmm);
        // no chip frame yet: the DMM key waits for the chip (ignored, nothing pending)
        assert_eq!(step(&mut u, Key::Auto, false), KeyStep::Done(Event::Ignored));
        assert_eq!(u.dmm.queued(), None);
        let _ = u.dmm.enter();
        let _ = u.dmm.frame(&DCV);
        assert_eq!(step(&mut u, Key::Auto, false), KeyStep::Done(Event::Redraw));
        assert_eq!(u.dmm.queued(), Some(dmm::auto_plan()));
        assert_eq!(u.act, None);
    }

    #[test]
    fn gen_key_handled_and_ignored() {
        let mut u = on(Mode::Gen);
        u.engine.bus.clear_log();
        // Run/Stop switches the output on: handled, written to the bus
        assert_eq!(step(&mut u, Key::RunStop, false), KeyStep::Done(Event::Redraw));
        assert!(u.app.gen_settings().on);
        assert!(!u.engine.bus.writes().is_empty());
        // Auto is no GEN key: ignored, nothing written
        u.engine.bus.clear_log();
        assert_eq!(step(&mut u, Key::Auto, false), KeyStep::Done(Event::Ignored));
        assert!(u.engine.bus.writes().is_empty());
        assert!(u.app.gen_settings().on);
    }

    /// The Shot key routes to the image save (`Act::SaveImage` in the fw) on the scope screen, the
    /// DMM screen, the GEN screen and with the About page open, and in no state to anything else;
    /// every other key keeps its route.
    #[test]
    fn shot_key_routes_to_the_image_save_on_every_screen() {
        // (about open, screen) = About over the scope screen, DMM, GEN, scope
        let states =
            [(true, Mode::Osc), (false, Mode::Dmm), (false, Mode::Gen), (false, Mode::Osc)];
        for (about, mode) in states {
            assert_eq!(
                route_of(Key::Shot, about, mode, false),
                KeyRoute::Shot,
                "about {about} {mode:?}"
            );
            for key in Key::ALL.into_iter().filter(|k| *k != Key::Shot) {
                let want = match (about, key, mode) {
                    (true, ..) => KeyRoute::AboutClose,
                    (_, Key::Mode, _) => KeyRoute::Mode,
                    // System opens the overlay on DMM and GEN, Save only on GEN (DMM Save = the
                    // data log)
                    (_, Key::System, Mode::Dmm | Mode::Gen) | (_, Key::Save, Mode::Gen) => {
                        KeyRoute::Overlay
                    }
                    (_, _, Mode::Dmm) => KeyRoute::Dmm,
                    (_, _, Mode::Gen) => KeyRoute::Gen,
                    _ => KeyRoute::Scope,
                };
                assert_eq!(
                    route_of(key, about, mode, false),
                    want,
                    "{key:?} about {about} {mode:?}"
                );
            }
        }
    }

    /// With an overlay open every key but Shot / Mode (and the About close) goes to the overlay on
    /// DMM and GEN; the scope route is unchanged by the flag.
    #[test]
    fn overlay_open_takes_every_key_on_dmm_and_gen() {
        for key in Key::ALL.into_iter().filter(|k| !matches!(k, Key::Shot | Key::Mode)) {
            assert_eq!(route_of(key, false, Mode::Dmm, true), KeyRoute::Overlay, "{key:?} DMM");
            assert_eq!(route_of(key, false, Mode::Gen, true), KeyRoute::Overlay, "{key:?} GEN");
            assert_eq!(route_of(key, false, Mode::Osc, true), KeyRoute::Scope, "{key:?} scope");
        }
        assert_eq!(route_of(Key::Mode, false, Mode::Gen, true), KeyRoute::Mode);
        assert_eq!(route_of(Key::Shot, false, Mode::Dmm, true), KeyRoute::Shot);
        assert_eq!(
            route_of(Key::Save, false, Mode::Dmm, false),
            KeyRoute::Dmm,
            "DMM Save stays the data log"
        );
    }
}
