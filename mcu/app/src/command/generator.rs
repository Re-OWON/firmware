//! The generator commands of `App`: the settings change that a key, SCPI or the console asked for,
//! its write to the engine and the screen note of a refused write.
use super::{App, GenError, Ports};
use scope_core::gen::{Gen, GenRegs};
use scope_core::gen_mod::{ModField, ModMode};
use scope_core::gen_settings::{Field, GenSettings, LoadGate, load_gate, type_fallback};
use ui::gen_screen::{GenNote, GenUi};
use ui::menu::Key;

/// The generator write of a GEN change `before` -> `now`: output off (`None`), a retune on the same
/// table, or a new configuration. A file slot is not rendered: the write hands it to the fw pass,
/// which loads it (also with the output off: the table loads, the output stays off); a running file
/// load is ended by any write of the output off or a new table.
fn gen_write<P: Ports>(
    ports: &mut P,
    before: &GenSettings,
    now: &GenSettings,
) -> Result<(), GenError> {
    let g = now.gen();
    let same = scope_core::gen::same_table(&before.gen(), &g);
    if now.on {
        if before.on && same { ports.retune_gen(&g) } else { ports.set_gen(Some(&g)).map(|_| ()) }
    } else if before.on {
        ports.set_gen(None).map(|_| ())
    } else if now.file_slot().is_some() && !same {
        ports.set_gen(Some(&g)).map(|_| ())
    } else if ports.arb_loading() && !same {
        ports.set_gen(None).map(|_| ())
    } else {
        Ok(())
    }
}

/// A failed generator write: output off + the screen note; the SCPI error for a remote set (-200 no
/// generator calibration, -241 an image without the generator).
pub(crate) fn gen_result(
    s: &mut GenSettings,
    g: &mut GenUi,
    result: Result<(), GenError>,
) -> Option<scpi::Error> {
    let why = result.err()?;
    s.on = false;
    let (note, error) = match why {
        GenError::NoCalibration => (GenNote::NoCal, scpi::Error::EXECUTION),
        GenError::OtherImage { .. } => (GenNote::OtherImage, scpi::Error::HARDWARE_MISSING),
    };
    g.set_note(note);
    Some(error)
}

/// The carrier frequency and the sweep stop / FM deviation (`f2`: the field of the mode the change
/// ends in) of the settings before a Type change, and what the Type change alone leaves of them
/// (the same mode): a failed file selection puts the first back (the shape's limit cut them) unless
/// the user changed one since. A value that differs from the second already when the change is made
/// was set by it, in the same SCPI message (one `Command::Gen`): that one stays.
#[derive(Clone, Copy)]
pub(crate) struct TypeCut {
    before: (u64, u32),
    after: (u64, u32, ModMode),
    /// What the message set itself: no cut.
    set: SetByMessage,
}

/// What the SCPI message of a `Command::Gen` set itself, whatever the value: a value set to the
/// file limit looks like a cut of it (`TypeCut`).
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SetByMessage {
    /// The carrier frequency or period.
    pub(crate) freq: bool,
    /// The sweep stop or the FM deviation.
    pub(crate) f2: bool,
}

/// The deviation in FM, else the sweep stop, of `m` (the value it holds, cut or not).
fn f2_hz(m: &scope_core::gen_mod::GenMod, mode: ModMode) -> u32 {
    if mode == ModMode::Fm { m.dev_hz() } else { m.stop_hz() }
}

impl TypeCut {
    /// `now`: the settings after the change (its Type and mode); `before`: those before it.
    pub(crate) fn new(before: &GenSettings, now: &GenSettings, set: SetByMessage) -> Self {
        // the Type change alone: the shape's limit on the carrier, then the mode's start cut
        let mut only = *before;
        only.set_type_pair(now.type_pair());
        only.set_mod_mode(now.modulation().mode());
        let (b, n) = (before.modulation(), only.modulation());
        let mode = n.mode();
        Self {
            before: (before.f_uhz(), f2_hz(b, mode)),
            after: (only.f_uhz(), f2_hz(n, mode), mode),
            set,
        }
    }

    /// Which of the frequency and the f2 (with its mode) `s` still holds as the Type change left
    /// them: the user set neither since.
    fn kept(&self, s: &GenSettings) -> (bool, bool) {
        let m = s.modulation();
        let (f, f2, mode) = self.after;
        (!self.set.freq && s.f_uhz() == f, !self.set.f2 && f2_hz(m, mode) == f2 && m.mode() == mode)
    }

    /// The frequency and / or the f2 of `before` into `s` (clamped to its shape), as `kept` says;
    /// a value that was not cut stays as it is (an exact period).
    fn give_back(&self, s: &mut GenSettings, (freq, f2): (bool, bool)) {
        if freq && s.f_uhz() != self.before.0 {
            s.set(Field::Freq, self.before.0 as i64);
        }
        let field = match s.modulation().mode() {
            ModMode::Sweep => ModField::Stop,
            ModMode::Fm => ModField::Dev,
            _ => return,
        };
        if f2 {
            s.set_mod(field, i64::from(self.before.1));
        }
    }
}

impl App {
    /// The GEN screen's state takes the console's setting (limits = the generator calibration's),
    /// so
    /// the screen shows what was last set by any path; a file load that runs refuses a settings
    /// edit.
    pub(crate) fn gen_take<P: Ports>(
        &mut self,
        ports: &mut P,
        next: Option<Gen>,
    ) -> Result<(), scpi::Error> {
        if let Some(c) = ports.gen_cal() {
            self.gen.set_cal(&c); // the screen limits are the record's, also outside the GEN mode
        }
        let (before, ui_before) = (*self.gen, self.gen_ui);
        self.gen_ui.take(&mut self.gen, next.as_ref());
        // GEN OFF always goes through (it ends a running load); a setting that only writes settings
        // waits
        if next.is_some() && load_gate(ports.arb_loading(), &before, &self.gen) == LoadGate::Refuse
        {
            (*self.gen, self.gen_ui) = (before, ui_before);
            return Err(scpi::Error::SETTINGS_CONFLICT);
        }
        self.gen_edited(&before, false);
        Ok(())
    }

    /// Console `GEN`: `gen_take`, then the generator write of what the screen then
    /// holds. The registers written (None = off) or why the write failed (the output is then off on
    /// the screen too, with its note); Err = a file
    /// load runs, nothing taken or written. Not a `Command`: its result is only for this caller.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a console command
    pub fn gen_console<P: Ports>(
        &mut self,
        ports: &mut P,
        next: Option<Gen>,
    ) -> Result<Result<Option<GenRegs>, GenError>, scpi::Error> {
        self.gen_take(ports, next)?;
        let shown = self.gen.gen();
        let written = ports.set_gen(next.as_ref().map(|_| &shown));
        if let Err(why) = written {
            let _ = gen_result(&mut self.gen, &mut self.gen_ui, Err(why));
        }
        Ok(written)
    }

    /// `Command::Gen`: the settings become `next` and the generator follows; the SCPI error of a
    /// refused edit or a failed write.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a remote command
    pub(super) fn gen_change<P: Ports>(
        &mut self,
        ports: &mut P,
        next: GenSettings,
    ) -> Result<(), scpi::Error> {
        let before = *self.gen;
        let result = self.gen_put(ports, &before, next);
        self.gen_edited(&before, false);
        result
    }

    /// The settings `before` become `next` and the generator follows (`gen_change`, a step of the
    /// Bode sweep: no edit of the user).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a remote command, a sweep point
    pub(crate) fn gen_put<P: Ports>(
        &mut self,
        ports: &mut P,
        before: &GenSettings,
        next: GenSettings,
    ) -> Result<(), scpi::Error> {
        if load_gate(ports.arb_loading(), before, &next) == LoadGate::Refuse {
            // a file load runs: settings-only writes wait
            return Err(scpi::Error::SETTINGS_CONFLICT);
        }
        *self.gen = next;
        // a changed mode / sweep stop / FM deviation moves the amplitude limit
        self.gen.reclamp_levels();
        self.gen_ui.clamp_sel(&self.gen);
        let result = gen_write(ports, before, &self.gen);
        match gen_result(&mut self.gen, &mut self.gen_ui, result) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// `Command::GenKey`: one key on the GEN screen, with its generator write; the screen note is
    /// the report of a refused one. true = a GEN key.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a key press
    pub(super) fn gen_screen_key<P: Ports>(&mut self, ports: &mut P, key: Key) -> bool {
        use ui::gen_screen::GenEvent;
        let before = *self.gen;
        if self.gen.type_pair() != self.arb_prev {
            // the Type changed since the failed file selection's revert
            self.gen_ui.type_from_end();
        }
        let ui_before = self.gen_ui;
        let result = match self.gen_ui.key(&mut self.gen, key) {
            GenEvent::Ignored => return false,
            GenEvent::Redraw => Ok(()),
            GenEvent::Changed | GenEvent::Output(_) => {
                if load_gate(ports.arb_loading(), &before, &self.gen) == LoadGate::Refuse {
                    // a file load runs: nothing written, the screen as before, the note says so
                    (*self.gen, self.gen_ui) = (before, ui_before);
                    self.gen_ui.set_note(GenNote::Busy);
                    return true;
                }
                self.gen_edited(&before, true);
                gen_write(ports, &before, &self.gen)
            }
        };
        let _ = gen_result(&mut self.gen, &mut self.gen_ui, result);
        true
    }

    /// `Command::GenArbRevert`: the Type goes back to the one before the failed file selection,
    /// with the frequency and the sweep stop / FM deviation the selection cut (`TypeCut`).
    #[cfg_attr(target_os = "none", optimize(size))] // cold: a failed file selection
    pub(super) fn gen_type_revert(&mut self) {
        let failed = self.gen.type_pair();
        if failed != self.arb_prev && self.arb_by_key {
            // the next Type key steps on from the failed slot (no trap); a revert of a revert (the
            // landing fails on its replay: failed = arb_prev) keeps the user's first failed slot
            self.gen_ui.type_failed(self.gen.arb());
        }
        // a shape without a Type row: its remembered Type value (a failed file slot) would be the
        // next
        // F1's landing on Arb (the same failure again); without it that F1 lands on built-in 0
        let to = type_fallback(self.arb_prev, failed).forget_hidden_type();
        let kept = self.arb_cut.kept(&self.gen);
        self.gen.set_type_pair(to);
        self.arb_cut.give_back(&mut self.gen, kept);
        self.arb_prev = to; // a second failure lands on built-in 0
        self.arb_cut = TypeCut::new(&self.gen, &self.gen, SetByMessage::default());
        self.gen_ui.clamp_sel(&self.gen);
    }

    /// The (kind, Type) the last change left (a file selection that fails goes back to it), with
    /// what it cut; `by_key` = a generator key made the change. A running Bode sweep keeps what the
    /// edit set.
    fn gen_edited(&mut self, before: &GenSettings, by_key: bool) {
        self.bode.edited(before, &self.gen);
        let set = core::mem::take(&mut self.gen_set_by);
        if before.type_pair() != self.gen.type_pair() {
            self.arb_prev = before.type_pair();
            self.arb_cut = TypeCut::new(before, &self.gen, set);
            self.arb_by_key = by_key;
        }
    }

    /// The drive's content changed under the generator (the USB host wrote it: a copied
    /// ARB<n>.CSV): a failed file selection does not steer the next Type key, so the next one steps
    /// from the shown slot and reaches the new file.
    pub fn drive_changed(&mut self) {
        self.gen_ui.type_from_end();
    }

    /// The last slice of a built-in table's render failed to finish (fw pass `render_step`:
    /// `arb_finish` refused with reason `id`: the calibration record is gone, the image has no
    /// generator): the output goes off in the engine (`gen_off`: the write the stopped output
    /// needs,
    /// the live setting dropped) and on the screen with the note of a failed generator write
    /// (`gen_result`).
    pub fn gen_render_failed<P: Ports>(&mut self, why: GenError, ports: &mut P) {
        self.gen_off(ports);
        let _ = gen_result(&mut self.gen, &mut self.gen_ui, Err(why));
    }

    /// The generator output goes off with the GEN screen in step (a fresh FPGA configuration powers
    /// up with the output on; Self-cal needs idle inputs). An image without the generator: nothing
    /// written.
    #[cfg_attr(target_os = "none", optimize(size))] // cold: an image load, a Self-cal start
    pub(crate) fn gen_off<P: Ports>(&mut self, ports: &mut P) {
        let _ = ports.set_gen(None);
        self.gen.on = false;
    }
}
