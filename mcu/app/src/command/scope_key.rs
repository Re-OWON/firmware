//! The key front-end of the scope screen: `App::key_after_menu` (a key after the menu took it), the
//! Trigger Center wait and the console's FFT view, which acts as a menu change.
use super::{App, Command, Ports};
use crate::controls::{
    self, Chord, Means, RemoteEvent, arrow_of, chord_of_key, fft_item_store, fft_key,
    fft_math_guard, focus, source_extremes,
};
use core::fmt;
use fpgamap::fft::Fft;
use fpgamap::focus::Focus;
use ui::menu::{Act, Event, Key, KeyResult, Menu};
use ui::note::{Message, Note};

/// What a scope-mode key did beyond the menu (`App::key_after_menu`): RUN/STOP toggled the
/// acquisition, AUTO started the autoset passes. Arrows and chords (acting on the focus) are not
/// named: their reply stays the menu event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyDid {
    Nothing,
    RunStop,
    Autoset,
}

/// The result of `App::key_after_menu`: the redraw request and what the key did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AfterMenu {
    pub redraw: bool,
    pub did: KeyDid,
}

/// One scope-mode key after the menu took it: the press, the menu's `event`, and the focus and the
/// chord (None = no chord, or the menu took the key) as they are before the key acts.
struct ScopeKey {
    press: crate::keyrep::Press,
    event: Event,
    focus: Focus,
    chord: Option<Chord>,
    ms: u32,
}

/// The console `KEY <name> <this>` text: the menu event, except that a key the menu ignored
/// (`Event::Ignored`) which the app then acted on is named by what it did (`RunStop`, `Autoset`),
/// so `Ignored` keeps meaning "nothing happened / no redraw" for those keys.
pub struct KeyReply(pub Event, pub KeyDid);

impl KeyReply {
    /// `RunStop` / `Autoset` when the menu ignored the key and the app acted on it, else None (the
    /// console prints the menu event then).
    pub const fn done(&self) -> Option<&'static str> {
        match (self.0, self.1) {
            (Event::Ignored, KeyDid::RunStop) => Some("RunStop"),
            (Event::Ignored, KeyDid::Autoset) => Some("Autoset"),
            _ => None,
        }
    }
}

impl fmt::Debug for KeyReply {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.done() {
            None => fmt::Debug::fmt(&self.0, f),
            Some(done) => f.write_str(done),
        }
    }
}

impl App {
    /// The Left+Right / Up+Down chord of the focus (`controls::chord`); true = the Setup changed.
    fn chord_key<P: Ports>(
        &mut self,
        ports: &mut P,
        chord: Chord,
        note: &mut Note,
        ms: u32,
    ) -> bool {
        match chord {
            Chord::HorCentre => controls::hor_centre(&mut self.user),
            Chord::PosCentre(c) => controls::pos_centre(&mut self.user, c),
            Chord::TrigCentre => self.trigger_centre_chord(ports, note, ms),
            // the cursor lines and the FFT view config are not the Setup: `cursor_key` / `fft_key`
            Chord::CursorCentre | Chord::FftRefDefault | Chord::FftStartZero | Chord::None => false,
        }
    }

    /// Trigger Center, the menu item and the Up+Down chord in the Trigger focus alike: the level to
    /// the middle of the source's record now; none yet while the acquisition runs (a level step
    /// before the chord, or a setting before the item, restarted it) = centre on the next record
    /// (`CentreWait::pending`); source off / nothing running = red "No signal" on the note line.
    pub(crate) fn trigger_centre_chord<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
    ) -> bool {
        use controls::{CentreChord, centre_chord};
        let running = self.acq_setup.is_some();
        let live = running && self.user.ch[self.user.trig_channel().index()].on;
        let ext = source_extremes(
            &self.user,
            &self.acq_setup.unwrap_or(*self.user),
            &self.meas_last,
            ports.trig_means(),
        );
        let out = centre_chord(&mut self.user, ext, live, ports.trig_means());
        self.centre.pending = out == CentreChord::Wait;
        self.centre.deadline_ms = ms.wrapping_add(controls::centre_wait_ms(&self.user));
        match out {
            CentreChord::Centred(changed) => changed,
            CentreChord::Wait => false,
            CentreChord::NoSignal => {
                note.show(ms, Message::NoSignal);
                false
            }
        }
    }

    /// Main loop, `CentreWait::pending` set: the source's record arrived -> the pending chord
    /// centres the level now; none by `CentreWait::deadline_ms` -> red "No signal" note, flag
    /// cleared. true = restarted (redraw).
    pub fn centre_tick<P: Ports>(&mut self, ports: &mut P, note: &mut Note, ms: u32) -> bool {
        use controls::{CentreTick, centre_pending_tick};
        let ext = source_extremes(
            &self.user,
            &self.acq_setup.unwrap_or(*self.user),
            &self.meas_last,
            ports.trig_means(),
        );
        let deadline = self.centre.deadline_ms;
        let mut restarted = false;
        let tick = centre_pending_tick(&mut self.user, ext, deadline, ms, ports.trig_means());
        match tick {
            CentreTick::Centred(true) => {
                self.restart_with(ports);
                self.show_start_note(note, ms);
                restarted = true;
            }
            CentreTick::NoSignal => {
                note.show(ms, Message::NoSignal);
            }
            CentreTick::Centred(false) | CentreTick::Idle => {}
        }
        self.centre.pending = tick == CentreTick::Idle;
        restarted
    }

    /// The scope-mode key after the menu took it (`result` = `Menu::key`), in this order:
    /// the cursor lines or the FFT view (Cursor / FFT focus), the user Setup (a change
    /// restarts a running acquisition, as a settings recall does), then AUTO, the end of a
    /// running autoset and RUN/STOP. `redraw` = the main screen needs a redraw; `did` =
    /// which of the keys the menu ignored acted here (the console KEY reply, `KeyReply`).
    pub fn key_after_menu<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        cursors: &mut ui::cursor::Cursors,
        note: &mut Note,
        press: crate::keyrep::Press,
        result: KeyResult,
        ms: u32,
    ) -> AfterMenu {
        let KeyResult { event, redraw: menu_redraw } = result;
        self.start_note = None;
        let focus = focus(menu, &self.settings);
        let ignored = event == Event::Ignored;
        let chord = chord_of_key(press.key).filter(|_| ignored).map(|k| controls::chord(focus, k));
        let k = ScopeKey { press, event, focus, chord, ms };
        let moved = ignored && self.cursor_key(cursors, &k);
        // The FFT focus keys change the FFT view config (not the Setup: no acquisition restart)
        let fft_moved = ignored && fft_key(focus, press.key, chord, press.repeat, ports);
        let changed = self.setup_key(ports, menu, note, &k);
        if changed {
            self.restart_with(ports);
        }
        let (did, autoset_ended) = self.run_key(ports, &k, changed);
        let redraw =
            menu_redraw || moved || fft_moved || changed || did != KeyDid::Nothing || autoset_ended;
        self.show_start_note(note, ms);
        AfterMenu { redraw, did }
    }

    /// A key the menu ignored, on the cursor lines: the arrows move the active line(s), Up+Down
    /// centres them. true = a line moved. The stored focus decides, not the open menu: the lines
    /// keep moving after the menu closes or times out.
    fn cursor_key(&self, cursors: &mut ui::cursor::Cursors, k: &ScopeKey) -> bool {
        if k.focus != Focus::Cursor {
            return false;
        }
        let kind = ui::cursor::Kind::from_menu(&self.settings);
        let active = ui::cursor::Active::from_menu(&self.settings);
        cursors.key_repeat(kind, active, k.press.key, k.press.repeat)
            || (k.chord == Some(Chord::CursorCentre) && cursors.centre(kind, active))
    }

    /// The key's change of the user Setup: the menu's event, or a key the menu ignored on the
    /// focus. true = the Setup changed (the caller restarts). Force and the next segment act here
    /// too; they change no Setup.
    fn setup_key<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        note: &mut Note,
        k: &ScopeKey,
    ) -> bool {
        let means = ports.trig_means();
        let math_on = self.settings.math() != 0;
        match k.event {
            Event::Set(..) | Event::Reapply => {
                fft_math_guard(math_on, ports); // Math off takes the FFT's Math source with it
                self.menu_apply(ports, means)
            }
            // Measure > FFT item: the same config path as the console FFT command (set_fft_view),
            // then the menu apply (Peak -> Sample while the view is on)
            Event::Fft(item) | Event::FftBack(item) => {
                let back = matches!(k.event, Event::FftBack(_));
                fft_item_store(item, back, math_on, ports);
                fft_math_guard(math_on, ports);
                self.menu_apply(ports, means)
            }
            Event::Do(Act::HorCenter) => controls::hor_centre(&mut self.user),
            // HOR page 3 Segments: the choice (`UserSettings::seg_choice`) like any menu value
            Event::Do(Act::Segments) => self.menu_apply(ports, means),
            // HOR page 3 Segment (held, more than one finished): the next segment, wrapping; the
            // fw's seg sync shows the new k
            Event::Do(Act::SegmentNext) => {
                let s = menu.segments();
                if s.finished > 0 {
                    let next = (s.k + 1) % s.finished;
                    let _ = self.apply(Command::SelectSegment { k: next }, ports);
                }
                false
            }
            Event::Do(Act::TriggerCenter) => self.trigger_centre_chord(ports, note, k.ms),
            // one forced trigger of the running acquisition (manual: mainly Normal / Single)
            Event::Do(Act::Force) => {
                let _ = self.apply(Command::Force, ports);
                false
            }
            Event::Ignored => self.focus_key(ports, note, k, means),
            _ => false,
        }
    }

    /// An arrow or chord the menu ignored, on the focus (HDS300 manual p12/p13). In the Cursor
    /// focus the keys belong to the lines (`cursor_key`), except Left+Right = horizontal centre.
    /// true = the user Setup changed.
    fn focus_key<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        k: &ScopeKey,
        means: Means,
    ) -> bool {
        if k.focus == Focus::Cursor && k.chord != Some(Chord::HorCentre) {
            return false;
        }
        match k.chord {
            Some(chord) => self.chord_key(ports, chord, note, k.ms),
            None => arrow_of(k.press.key).is_some_and(|a| {
                controls::arrow(&mut self.user, k.focus, a, means, k.press.repeat)
            }),
        }
    }

    /// AUTO starts the autoset passes; any other key ends a running autoset (`autoset_end_key`).
    /// RUN/STOP holds or resumes a started acquisition; during an autoset it holds the record of
    /// the pass (`run_stop_shown`). Both act only when the menu ignored
    /// them. Returns what the key did and whether the end of an autoset restarted the acquisition.
    #[inline(always)] // one caller, whose key path fw/memory.x puts in slow flash
    fn run_key<P: Ports>(&mut self, ports: &mut P, k: &ScopeKey, changed: bool) -> (KeyDid, bool) {
        let ignored = k.event == Event::Ignored;
        if k.press.key == Key::Auto && ignored {
            let begun = self.apply(Command::Autoset { ms: k.ms }, ports).is_ok();
            return (if begun { KeyDid::Autoset } else { KeyDid::Nothing }, false);
        }
        if k.press.key == Key::RunStop && ignored {
            self.autoset = None;
            let toggled = self.apply(Command::RunStopToggle, ports) == Ok(true);
            return (if toggled { KeyDid::RunStop } else { KeyDid::Nothing }, false);
        }
        (KeyDid::Nothing, self.autoset_end_key(ports, changed))
    }

    /// The console's FFT view (FFT / FFT view: `fft_view_store`) applied as a menu change: the menu
    /// choices now carry fft_on, so Peak gives Sample while the view is on. true = the user Setup
    /// changed on a started acquisition (the caller ends a running self-cal, then
    /// `App::restart_with`).
    pub fn console_fft_view<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        view: &Fft,
    ) -> bool {
        controls::fft_view_store(menu, &mut self.settings, view, ports);
        let means = ports.trig_means();
        let changed = self.menu_apply(ports, means);
        if changed && self.acq_setup.is_some() {
            // console FFT view: a setup change
            self.centre_remote(RemoteEvent::SetupChange);
            return true;
        }
        false
    }
}
