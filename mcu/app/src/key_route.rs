//! The key route: one menu key (a panel key or console `KEY <name>`) from the press up to the menu
//! step, `App::key`. The fw then runs its hardware menu effects (disk, kick, battery, bus)
//! and, for a scope key, `App::key_after_menu`; the two stages keep that order. The GEN key and the
//! note-line helpers of the route live here too (bus-free `ui::note` policy); they keep their own
//! frames (`#[inline(never)]`, the stack-frame budget check).
use crate::command::{App, Command, Ports};
use crate::controls::fft_options;
use crate::scpi_tree::Mode;
use ui::gen_screen::{GenSettings, GenUi};
use ui::menu::{Act, Event, Key, KeyResult, Menu};
use ui::note::Note;

/// Where `App::key` sends a key; the first matching row wins. The Shot key is the screenshot
/// (`Act::SaveImage`) on every screen: it neither closes the About page nor touches the DMM, GEN or menu state (no
/// `Menu::key`: that would clear the menu note and disarm a confirm prompt).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum KeyRoute {
    Shot,
    /// About page open: any other key closes it and does nothing else.
    AboutClose,
    /// Mode cycle SCOPE -> DMM -> GEN -> SCOPE.
    Mode,
    /// DMM / GEN screen, the System key (DMM, GEN) or the Save key (GEN only: in DMM it is the data log) opens an
    /// overlay menu over the soft-key rows (`Menu::overlay_key`); while one is open it takes every other key.
    Overlay,
    Dmm,
    Gen,
    Scope,
}

/// The route of `key` with the About page open (`about`), on the `mode` screen and a menu open over the DMM / GEN
/// screen (`overlay`: Save and System work in every mode).
pub const fn route_of(key: Key, about: bool, mode: Mode, overlay: bool) -> KeyRoute {
    let gen_save = matches!((mode, key), (Mode::Gen, Key::Save));
    if matches!(key, Key::Shot) {
        KeyRoute::Shot
    } else if about {
        KeyRoute::AboutClose
    } else if matches!(key, Key::Mode) {
        KeyRoute::Mode
    } else if !matches!(mode, Mode::Osc) && (overlay || matches!(key, Key::System) || gen_save) {
        KeyRoute::Overlay
    } else {
        match mode {
            Mode::Dmm => KeyRoute::Dmm,
            Mode::Gen => KeyRoute::Gen,
            Mode::Osc => KeyRoute::Scope,
        }
    }
}

/// What `App::key` left to the fw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStep {
    /// The key is done: this event is the reply (Shot = `Do(SaveImage)`, Mode, the DMM / GEN screen keys).
    Done(Event),
    /// An open About page closes (fw `about_close`); the key does nothing else (reply `Redraw`).
    AboutClose,
    /// The menu took the key (`overlay` = the menu over the DMM / GEN soft-key rows, which has no scope step after it):
    /// the fw runs the menu effects, then for a scope key `App::key_after_menu`.
    Menu { result: KeyResult, overlay: bool },
}

/// The fw screen state a key route reads and writes (fw `UiState` fields).
pub struct KeyUi<'a> {
    pub menu: &'a mut Menu,
    pub note: &'a mut Note,
    /// The DMM screen session (fw `UiState::dmm_ui`).
    pub dmm: &'a mut dmm::Session,
    /// The menu action the fw runs next (`pass_menu_act`).
    pub act: &'a mut Option<Act>,
    pub redraw: &'a mut ui::sweep::Redraw,
    /// The About page is shown.
    pub about_open: bool,
}

impl App {
    /// One menu key up to the menu step (fw `pass::keys::menu_key` runs the rest): any key clears
    /// the note line and the Trigger Center wait and still does its job. `route_of` (host-tested):
    /// the Shot key saves the screen image on every screen; any other key closes an open About page
    /// and does nothing else; Mode cycles SCOPE -> DMM -> GEN -> SCOPE (HDS300 manual p22, p25);
    /// the DMM and GEN screens take the other keys. The generator output stays as set in every mode
    /// (manual p25: watch it on the scope input). Save (GEN only; DMM Save = the data log) and
    /// System open a menu over the DMM / GEN soft-key rows.
    pub fn key<P: Ports>(
        &mut self,
        ports: &mut P,
        ui: &mut KeyUi<'_>,
        key: Key,
        ms: u32,
    ) -> KeyStep {
        note_key_clears(ui.note); // any key clears the note line and still does its job
        self.centre_clear(); // a chord below sets it again
        let route = route_of(key, ui.about_open, self.mode, ui.menu.is_open());
        if matches!(route, KeyRoute::Shot | KeyRoute::Mode | KeyRoute::Dmm | KeyRoute::Gen) {
            // these routes never reach `key_after_menu`: a running autoset ends here, back to the user's Setup
            self.autoset_end_key(ports, false);
        }
        let overlay = match route {
            KeyRoute::Shot => return KeyStep::Done(Event::Do(Act::SaveImage)),
            KeyRoute::AboutClose => return KeyStep::AboutClose,
            KeyRoute::Mode => {
                ui.menu.close(); // an overlay does not follow the Mode key to the next screen
                self.mode_key(ports);
                ui.redraw.request();
                return KeyStep::Done(Event::Redraw);
            }
            KeyRoute::Overlay => true,
            KeyRoute::Dmm => {
                // The Save key starts / stops the DMM data log (fw menu_act_run -> log_act)
                if key == Key::Save {
                    // a stop writes no file of its own: save_refusal does not hold it back at a low battery
                    *ui.act = Some(if self.settings().log_running() {
                        Act::LogStop
                    } else {
                        Act::LogStart
                    });
                    return KeyStep::Done(Event::Redraw);
                }
                let event = ui::dmm_screen::key(ui.dmm, key);
                if let ui::dmm_screen::DmmEvent::Run(p) = event {
                    ui.dmm.queue(p);
                }
                if event == ui::dmm_screen::DmmEvent::Ignored {
                    return KeyStep::Done(Event::Ignored);
                }
                scope_key_note(ui.note, key, ms);
                ui.redraw.request();
                return KeyStep::Done(Event::Redraw);
            }
            KeyRoute::Gen => {
                let handled = self.gen_key(ports, ui.note, key, ms);
                if handled {
                    ui.redraw.request();
                }
                return KeyStep::Done(if handled { Event::Redraw } else { Event::Ignored });
            }
            KeyRoute::Scope => false,
        };
        let fft = fft_options(ports);
        let result = if overlay {
            self.menu_overlay_key(ui.menu, fft, key, ms, self.mode == Mode::Gen)
        } else {
            self.menu_key(ui.menu, fft, key, ms)
        };
        KeyStep::Menu { result, overlay }
    }

    /// One key on the GEN screen; output changes go to the FPGA (digit edits with the same table: retune, no
    /// gap). False = not a GEN key. A failed write turns the output off with the reason on the screen.
    #[inline(never)]
    pub fn gen_key<P: Ports>(&mut self, ports: &mut P, note: &mut Note, key: Key, ms: u32) -> bool {
        if self.apply(Command::GenKey(key), ports) != Ok(true) {
            return false;
        }
        gen_limit_notes(note, &self.gen, &self.gen_ui, ms);
        if self.gen_ui.state().note == ui::gen_screen::GenNote::Busy {
            note_show(note, |n| {
                n.file_result(ms, ui::note::FileResult::Busy, "");
            }); // a file load runs: the edit was refused
        }
        scope_key_note(note, key, ms);
        true
    }
}

/// A scope key (CH1/2, HOR, Cursor) on the DMM / GEN screen: the note line says so. The screens
/// answer Redraw for these keys (ui::note::scope_key_refused).
#[inline(never)]
pub fn scope_key_note(note: &mut Note, key: Key, ms: u32) {
    if ui::note::scope_key_refused(key) {
        note_show(note, |n| n.scope_key(ms, key));
    }
}

/// The note line for a GEN step the limit cut short (note line): amplitude past the load limit, offset past the level
/// limit (batch2), frequency / period past the shape's top or the lowest frequency. At most one applies.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn gen_limit_notes(note: &mut Note, s: &GenSettings, g: &GenUi, ms: u32) {
    use ui::gen_screen::FreqLimit;
    if let Some((max_mv, ohm)) = g.limit_refused(s) {
        note_show(note, |n| n.gen_limit(ms, max_mv, ohm));
    } else if let Some(max_mv) = g.offset_limit_refused(s) {
        note_show(note, |n| n.gen_offset_limit(ms, max_mv));
    } else if let Some(limit) = g.freq_limit_refused(s) {
        match limit {
            FreqLimit::Max(uhz) => note_show(note, |n| n.gen_freq_max(ms, uhz, s.kind.name())),
            FreqLimit::Min => note_show(note, |n| n.gen_freq_min(ms)),
        }
    } else if g.edge_refused() {
        note_show(note, |n| n.gen_edge(ms));
    }
}

/// Change the note slot (the band redraws by ui::screen::dirty).
#[inline(never)]
pub fn note_show(note: &mut Note, f: impl FnOnce(&mut Note)) {
    f(note); // the band redraws from the note state (ui::screen::dirty)
}

/// A key press: the note goes (the key still does its job); the band redraws by ui::screen::dirty.
pub fn note_key_clears(note: &mut Note) {
    note.clear();
}
