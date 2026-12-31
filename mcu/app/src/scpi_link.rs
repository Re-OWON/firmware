//! The SCPI front-end: a message's queued `Op`s -> `Command`s in message order, each the way the
//! key path does it (cold: mcu/README.md, flash placement).
use crate::command::{App, Command, Ports};
use crate::scpi_tree::{Instrument, Mode, Op};
use ui::menu::{Menu, UserSettings};
use ui::note::Message;
use ui::refs::RefMenuWrite;

/// What the fw does after the App ops of a message.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Applied {
    /// The first SCPI error of an op.
    pub failed: Option<scpi::Error>,
    /// A self-cal start is queued (fw: the System menu action).
    pub selfcal: bool,
    /// Manual burst triggers the message asked (`*TRG`, `:FUNCtion:BURSt:TRIGger`; fw: one
    /// gen_mode[3] toggle each, after the generator op of the message applied).
    pub gen_trigs: u8,
    /// A `:DMM` handler changed the DMM state / plan (fw: DMM_UI, DMM_PENDING).
    pub dmm: bool,
    /// The note line of the message's changes (a setting waits for RUN, a refused start).
    pub start_note: Option<Message<'static>>,
}

/// The ops of the message `i` just ran, in message order: a running autoset ends first (back to the
/// user's setup unless the message carries a SetUser; a stop holds the record of its pass); Mode
/// like the Mode key; a pending Trigger Center chord ends silently on a remote stop or the first
/// setup / menu change; menu values (`menu_synced` = the fw's follow-ups of a menu change); a
/// SetUser restarts a running acquisition; the FFT view as the console sets it; the generator
/// through `Command::Gen` (same table = retune); Run/Stop to the asked state; Autoset (scope mode
/// at that point of the message) like AUTO. The fw handles a running self-cal before and the
/// self-cal start and the DMM state after (`Applied`).
pub fn apply_ops<P: Ports>(
    app: &mut App,
    ports: &mut P,
    menu: &mut Menu,
    i: &mut Instrument,
    mut menu_synced: impl FnMut(&UserSettings) -> RefMenuWrite,
    ms: u32,
) -> Applied {
    let dmm = core::mem::take(&mut i.dmm_changed);
    let mut done = Applied { failed: None, selfcal: false, gen_trigs: 0, dmm, start_note: None };
    app.start_note = None;
    // the tags walked in place, each state tag applying its kind's staged payload (no copy of the
    // queue)
    let p = i.pending();
    if p.ops().is_empty() {
        return done;
    }
    if p.choices_reset() {
        let _ = app.apply(Command::ResetChoices, ports);
    }
    // the message staged its generator edit on this one, the point of a running sweep
    let swept = app.bode.active().then_some(*app.gen);
    let mut setup_change_sent = false;
    let mut fft_restarted = false;
    for (k, &op) in p.ops().iter().enumerate() {
        // every op ends a running autoset, also one started earlier in this message
        let setup = p.ops()[k..].contains(&Op::User);
        app.autoset_end_remote(ports, setup || op == Op::RunStop(true));
        if matches!(op, Op::Menu | Op::User | Op::Autoset) && !setup_change_sent {
            setup_change_sent = true;
            app.centre.clear();
        }
        match op {
            Op::Menu => {
                let _ = app.apply(Command::MenuValues(p.menu()), ports);
                let w = menu_synced(app.settings());
                app.apply_ref_menu(w);
            }
            Op::SelfCal => done.selfcal = true,
            Op::GenTrig => done.gen_trigs = done.gen_trigs.saturating_add(1),
            Op::RunStop(stop) => {
                let e = app.apply(Command::RunStop { stop }, ports).err();
                done.failed = done.failed.or(e);
                if stop {
                    app.centre.clear(); // a resume keeps it: its record still comes
                }
            }
            Op::Autoset => {
                if app.mode() == Mode::Osc {
                    let e = app.apply(Command::Autoset { ms }, ports).err();
                    done.failed = done.failed.or(e);
                }
            }
            Op::Mode(m) => {
                let e = app.apply(Command::Mode(m), ports).err();
                done.failed = done.failed.or(e);
            }
            Op::Fft => fft_restarted = app.apply_fft_view(ports, menu, p.fft()),
            // the FFT view took this Setup already: one restart, as its key
            Op::User if fft_restarted && *app.user() == *p.user() => {}
            Op::User => {
                let _ = app.apply(Command::SetUser(*p.user()), ports);
            }
            Op::Decode => {
                let _ = app.apply(Command::SetDecode(p.decode()), ports);
            }
            Op::Measures => {
                let _ = app.apply(Command::ChooseMeasures(p.measures()), ports);
            }
            Op::Segment(k) => {
                let e = app.apply(Command::SelectSegment { k }, ports).err();
                done.failed = done.failed.or(e);
            }
            Op::Gen => {
                app.gen_set_by = p.set_by();
                let mut gen = *p.gen();
                if let Some(before) = swept.filter(|_| !app.bode.active()) {
                    app.bode.edited_after_end(&before, &mut gen);
                }
                let e = app.apply(Command::Gen(gen), ports).err();
                done.failed = done.failed.or(e);
            }
        }
    }
    // no Self-cal outside scope mode (tree: -221): one asked before a `:MODe` goes
    done.selfcal &= app.mode() == Mode::Osc;
    i.clear_pending();
    done.start_note = app.take_start_note();
    done
}
