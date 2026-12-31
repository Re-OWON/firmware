//! The key front-end of the scope screen: `App::key_after_menu` (a key after the menu took it) and
//! the Trigger Center wait.
use super::{App, Command, Ports};
use crate::controls::{
    self, CentreTick, Chord, Means, arrow_of, chord_of_key, fft_item_store, fft_key,
    fft_math_guard, focus, source_extremes,
};
use crate::keyrep::Press;
use core::fmt;
use scope_core::acq::OtherLevel;
use scope_core::channel::ChannelId;
use scope_core::focus::Focus;
use scope_core::user::Setting;
use ui::cursor::{Kind, PeakStep, ScaledPeaks};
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
    press: Press,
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
            Chord::CursorCentre | Chord::FftRefDefault | Chord::FftStartZero => false,
        }
    }

    /// Trigger Center, the menu item and the Up+Down chord in the Trigger focus alike: the level to
    /// the middle of the source's record now; none yet while the acquisition runs (a level step
    /// before the chord, or a setting before the item, restarted it) = centre on the next record
    /// (`CentreWait`), or without a trigger on the FPGA's level blocks; source off / nothing
    /// running = red "No signal" on the note line.
    pub(crate) fn trigger_centre_chord<P: Ports>(
        &mut self,
        ports: &mut P,
        note: &mut Note,
        ms: u32,
    ) -> bool {
        let running = self.acq_setup.is_some();
        let live = running && self.user.ch[self.user.trig_channel().index()].on;
        self.centre.start(&self.user, live, ms);
        self.centre_level(ports, note, ms)
    }

    /// `CentreWait::tick` on the source's last record or its level blocks, with its note; true =
    /// the level changed.
    fn centre_level<P: Ports>(&mut self, ports: &P, note: &mut Note, ms: u32) -> bool {
        let means = ports.trig_means();
        let shown = self.acq_setup.unwrap_or(*self.user);
        let range = shown.ch[self.user.trig_channel().index()].range;
        let blocks = self.centre.due_blocks(range, ms);
        let ext = source_extremes(&self.user, &shown, &self.meas_last, blocks, means);
        let tick = self.centre.tick(&mut self.user, ext, ms, means);
        if tick == CentreTick::NoSignal {
            note.show(ms, Message::NoSignal);
        }
        tick == CentreTick::Centred(true)
    }

    /// Main loop, while the Trigger Center wait is pending: the source's record arrived, or its
    /// level blocks are due -> the level centred now; no signal by the deadline -> red "No signal"
    /// note. true = restarted (redraw).
    pub fn centre_tick<P: Ports>(&mut self, ports: &mut P, note: &mut Note, ms: u32) -> bool {
        let changed = self.centre_level(ports, note, ms);
        if changed {
            self.restart_with(ports);
            self.show_start_note(note, ms);
        }
        changed
    }

    /// The scope-mode key after the menu took it (`result` = `Menu::key`), in this order:
    /// the cursor lines or the FFT view (Cursor / FFT focus), the user Setup (a change restarts a
    /// running acquisition, as a settings recall does), then AUTO, the end of a running autoset and
    /// RUN/STOP. `redraw` = the main screen needs a redraw; `did` = which of the keys the menu
    /// ignored acted here (the console KEY reply, `KeyReply`).
    pub fn key_after_menu<P: Ports>(
        &mut self,
        ports: &mut P,
        menu: &mut Menu,
        cursors: &mut ui::cursor::Cursors,
        note: &mut Note,
        press: Press,
        result: KeyResult,
        ms: u32,
    ) -> AfterMenu {
        let KeyResult { event, redraw: menu_redraw } = result;
        self.start_note = None;
        let focus = focus(menu, &self.settings);
        let ignored = event == Event::Ignored;
        let chord =
            chord_of_key(press.key).filter(|_| ignored).and_then(|k| controls::chord(focus, k));
        let k = ScopeKey { press, event, focus, chord, ms };
        let moved = ignored && self.cursor_key(ports, cursors, &k);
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
    /// centres them. On the spectrum a press of Down goes to the next weaker peak, of Up to the
    /// next stronger. true = a line moved. The stored focus decides, not the open menu: the lines
    /// keep moving after the menu closes or times out.
    fn cursor_key<P: Ports>(
        &self,
        ports: &P,
        cursors: &mut ui::cursor::Cursors,
        k: &ScopeKey,
    ) -> bool {
        if k.focus != Focus::Cursor {
            return false;
        }
        let kind = Kind::from_menu(&self.settings);
        let active = ui::cursor::Active::from_menu(&self.settings);
        let step = match k.press {
            Press { key: Key::Down, repeat: 0 } => Some(PeakStep::Weaker),
            Press { key: Key::Up, repeat: 0 } => Some(PeakStep::Stronger),
            _ => None,
        };
        if let Some(step) = step.filter(|_| kind == Kind::Freq) {
            let Some(live) = &self.acq_setup else { return false };
            let (f, shown, peaks) = ports.drawn_peaks(live);
            return ports.fft_view().is_some_and(|f| f.on)
                && cursors.next_peak(
                    active,
                    step,
                    &ScaledPeaks::of(peaks, &f, shown, &self.settings),
                );
        }
        cursors.key_repeat(kind, active, k.press.key, k.press.repeat)
            || (matches!(k.chord, Some(Chord::CursorCentre)) && cursors.centre(kind, active))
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
        let event = match k.event {
            Event::Do(Act::BodeGo) => {
                if let Some(why) = self.bode_refused(ports) {
                    note.show(k.ms, Message::Bode(why));
                    return false;
                }
                menu.bode_go(&mut self.settings, controls::fft_options(ports))
            }
            event => event,
        };
        let means = ports.trig_means();
        let held = self.held_record(ports);
        let math_on = self.settings.math() != 0;
        // the item is pressed, or the change (a channel or Math off) ended a set qualifier
        let qualifier = matches!(event, Event::Set(Setting::TriggerQualifier, _))
            || self.user.trig_qual.other != OtherLevel::Any;
        if let Some(cause) = self.settings.qualifier_refused().filter(|_| qualifier) {
            note.show(k.ms, Message::Qualifier(cause));
        }
        // the item is pressed, or the change moved the source; a qualifier that ended with it is
        // the smaller news
        let source = ChannelId::of(self.settings.get(Setting::TriggerSource) == 1);
        let named = matches!(event, Event::Set(Setting::TriggerSource, _))
            || self.user.trig_source != source;
        if let Some(off) = self.settings.source_refused().filter(|_| named) {
            note.show(k.ms, Message::SourceOff(off));
        }
        match event {
            Event::Set(..) | Event::Reapply => {
                fft_math_guard(math_on, ports); // Math off takes the FFT's Math source with it
                self.menu_apply(ports, means, held.as_ref())
            }
            // Measure > FFT item: the same config path as the console FFT command (set_fft_view),
            // then the menu apply (Peak -> Sample while the view is on)
            Event::Fft(item) | Event::FftBack(item) => {
                let back = matches!(event, Event::FftBack(_));
                fft_item_store(item, back, math_on, ports);
                fft_math_guard(math_on, ports);
                self.menu_apply(ports, means, held.as_ref())
            }
            Event::Do(Act::HorCenter) => controls::hor_centre(&mut self.user),
            // HOR page 3 Segments: the choice (`UserSettings::seg_choice`) like any menu value
            Event::Do(Act::Segments) => self.menu_apply(ports, means, held.as_ref()),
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
                let held = self.held_record(ports);
                controls::arrow(&mut self.user, k.focus, a, means, held.as_ref(), k.press.repeat)
            }),
        }
    }

    /// AUTO starts the autoset passes; any other key ends a running autoset (`autoset_end_key`).
    /// RUN/STOP holds or resumes a started acquisition; during an autoset it holds the record of
    /// the pass (`run_stop_shown`). Both act only when the menu ignored them. Returns what the key
    /// did and whether the end of an autoset restarted the acquisition.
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
}
