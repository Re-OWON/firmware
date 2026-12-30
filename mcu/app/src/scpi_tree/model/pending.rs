//! The ops of one SCPI message: the tags in message order and one staged payload per state kind.

use crate::command::generator::SetByMessage;
use scope_core::decode::menu::DecodeOptions;
use scope_core::fft::Fft;
use scope_core::gen_settings::GenSettings;
use scope_core::instrument::Mode;
use scope_core::setup::Setup;
use scpi::Error;
use ui::menu::{SETTINGS, UserSettings};

/// One change a handler emits, as a small tag; the payloads of the state ops (menu values, user
/// Setup, generator) are staged once per kind in `Pending`. The fw applies the tags after the
/// message in message order (app::scpi_link::apply_ops walks them in place).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Op {
    /// The staged menu values (Menu::values order; Command::MenuValues, then the fw's follow-ups).
    Menu,
    /// The staged user Setup (Command::SetUser).
    User,
    /// The staged generator settings (Command::Gen).
    Gen,
    /// Command::Mode.
    Mode(Mode),
    /// Command::RunStop to the given state (true = stop).
    RunStop(bool),
    /// Command::Autoset (its `ms` = the apply time).
    Autoset,
    /// Self-calibration start (fw: the System menu action).
    SelfCal,
    /// One manual burst trigger (`*TRG`, `:FUNCtion:BURSt:TRIGger`), after the message's generator
    /// op.
    GenTrig,
    /// Show segment k (0-based) of the held segmented record (Command::SelectSegment).
    Segment(u8),
    /// The staged Measure > Decode options (Command::SetDecode).
    Decode,
    /// The staged measurement types (Command::ChooseMeasures).
    Measures,
    /// The staged FFT view (`App::apply_fft_view`).
    Fft,
}

impl Op {
    /// A state op: its end state does not depend on its order against the other state ops.
    fn is_state(&self) -> bool {
        matches!(self, Op::Menu | Op::User | Op::Gen | Op::Decode | Op::Measures | Op::Fft)
    }

    fn same_kind(&self, other: &Op) -> bool {
        core::mem::discriminant(self) == core::mem::discriminant(other)
    }
}

/// Ops one message may queue after the state-op merge (a whole *RST = 8, and a self-calibration
/// asked before it).
pub const PENDING: usize = 12;

/// A message's ops in message order (small tags) plus one staged payload per state kind (the queue
/// holds one copy of each payload, not 12 by-value Commands).
///
/// A state op of a kind already queued replaces nothing in the order when only state ops follow its
/// tag (the same end state with one acquisition restart); after a non-state op it gets a second
/// tag, and every tag of a kind applies the kind's staged (= last) payload: the end state and the
/// order against Run/Stop / Mode / Autoset are the message's, an intermediate payload between two
/// non-state ops is not replayed (the next tag sets the last one anyway).
#[derive(Clone, Debug)]
pub struct Pending {
    pub(in crate::scpi_tree) ops: [Op; PENDING],
    pub(in crate::scpi_tree) len: u8,
    /// A *RST ran in this message: the measurements and DATALEN of the message start are void.
    pub(in crate::scpi_tree) reset: bool,
    /// The user's choices with this message's changes, a copy of the App's record: the menu values,
    /// the Decode options, the measurement types and the runtime options the rules between them
    /// read. Valid while a Menu, Decode, Measures, User or Fft op is queued. The apply takes the
    /// values, the Decode options and the types only: the App keeps its own runtime options.
    settings: UserSettings,
    pub(super) user: Setup,
    fft: Fft,
    pub(super) gen: GenSettings,
    /// What this message set itself (`TypeCut`: not a cut of the file limit).
    pub(in crate::scpi_tree) set_by: SetByMessage,
}

impl Pending {
    /// What this message set itself: the frequency or period, the sweep stop or FM deviation.
    pub(crate) fn set_by(&self) -> SetByMessage {
        self.set_by
    }

    pub fn new() -> Self {
        Pending {
            ops: [Op::SelfCal; PENDING],
            len: 0,
            reset: false,
            settings: UserSettings::default(),
            user: Setup::default(),
            fft: Fft::DEFAULT,
            gen: GenSettings::default(),
            set_by: SetByMessage::default(),
        }
    }

    pub fn ops(&self) -> &[Op] {
        &self.ops[..self.len as usize]
    }

    /// The staged menu values (valid while an `Op::Menu` is queued).
    pub fn menu(&self) -> &[u8; SETTINGS] {
        self.settings.values_ref()
    }

    /// The staged choices, None = the message changed none.
    pub(super) fn settings(&self) -> Option<&UserSettings> {
        self.ops()
            .iter()
            .any(|o| matches!(o, Op::Menu | Op::User | Op::Decode | Op::Measures | Op::Fft))
            .then_some(&self.settings)
    }

    /// The staged user Setup (valid while an `Op::User` is queued).
    pub fn user(&self) -> &Setup {
        &self.user
    }

    /// The staged FFT view (valid while an `Op::Fft` is queued).
    pub fn fft(&self) -> &Fft {
        &self.fft
    }

    /// The staged generator settings (valid while an `Op::Gen` is queued).
    pub fn gen(&self) -> &GenSettings {
        &self.gen
    }

    /// The staged Decode options (valid while an `Op::Decode` is queued).
    pub fn decode(&self) -> DecodeOptions {
        self.settings.decode()
    }

    /// The staged measurement types (valid while an `Op::Measures` is queued).
    pub fn measures(&self) -> u32 {
        self.settings.measures()
    }

    /// A *RST ran in this message: the App's runtime options go to their defaults too
    /// (`Command::ResetChoices`).
    pub fn choices_reset(&self) -> bool {
        self.reset
    }

    pub(in crate::scpi_tree) fn has(&self, op: Op) -> bool {
        self.ops().iter().any(|o| o.same_kind(&op))
    }

    /// The last queued op of `op`'s kind.
    pub(in crate::scpi_tree) fn last(&self, op: Op) -> Option<Op> {
        self.ops().iter().rev().find(|o| o.same_kind(&op)).copied()
    }

    /// Empty (after the fw applied the ops).
    pub fn clear(&mut self) {
        self.len = 0;
        self.reset = false;
        self.set_by = SetByMessage::default();
    }

    /// Queue `op` (see the type). The one overflow place: more than PENDING ops in a message = -223
    /// (Too much data), `op` dropped (its payload is not staged: `stage_*` check here first).
    pub fn push(&mut self, op: Op) -> Result<(), Error> {
        let n = self.len as usize;
        if op.is_state() {
            if let Some(j) = self.ops[..n].iter().rposition(|o| o.same_kind(&op)) {
                if self.ops[j + 1..n].iter().all(Op::is_state) {
                    return Ok(());
                }
            }
        }
        if n == PENDING {
            return Err(Error::TOO_MUCH_DATA);
        }
        self.ops[n] = op;
        self.len += 1;
        Ok(())
    }

    /// Queue `tags` with the choices, the FFT view and the user Setup they carry; a queue without
    /// room for all of them takes none.
    pub(super) fn stage(
        &mut self,
        tags: [Option<Op>; 5],
        settings: &UserSettings,
        fft: &Fft,
        user: &Setup,
    ) -> Result<(), Error> {
        let before = self.len;
        for op in tags.into_iter().flatten() {
            if let Err(e) = self.push(op) {
                self.len = before;
                return Err(e);
            }
        }
        (self.settings, self.fft, self.user) = (*settings, *fft, *user);
        // Decode ahead of a Menu op of the same run: the App checks Mode Serial of the values
        // against its Decode options
        let ops = &mut self.ops[..self.len as usize];
        let at = |ops: &[Op], op| ops.iter().rposition(|o| *o == op);
        if let (Some(m), Some(d)) = (at(ops, Op::Menu), at(ops, Op::Decode)) {
            if m < d && ops[m..d].iter().all(Op::is_state) {
                ops[m..=d].rotate_right(1);
            }
        }
        // the FFT view ahead of the other state ops of its run: its apply builds the user Setup
        // from the App's choices, the message's own Setup comes after it
        if let Some(f) = at(ops, Op::Fft) {
            let run = ops[..f].iter().rposition(|o| !o.is_state()).map_or(0, |k| k + 1);
            ops[run..=f].rotate_right(1);
        }
        Ok(())
    }

    pub(super) fn stage_gen(&mut self, g: &GenSettings) -> Result<(), Error> {
        self.push(Op::Gen)?;
        self.gen = *g;
        Ok(())
    }
}

impl Default for Pending {
    fn default() -> Self {
        Self::new()
    }
}
