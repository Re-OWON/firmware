//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use scope_core::acq::Sweep;
use scope_core::readout::HOLDERS;
use scope_core::setup::stops_by_itself;

/// The input of the ADC still moves after a write of the front-end words: a step of 4 div (offset)
/// or of one range (gain) is within 1 code of its end after about 200 ms, with the attenuator relay
/// it is still 7 codes off after 240 ms.
const ANALOG_SETTLE_MS: u16 = 250;
const RELAY_SETTLE_MS: u16 = 400;

/// TRIG_TYPE code without a signal event (`fpga/hds307s` module `trigger`, `TrigType`). With a
/// sweep that is not auto, which would force events, an armed recorder takes only a Force.
const TYPE_NO_EVENT: u16 = 7;

/// An acquisition that runs without trigger events until the analog side has settled.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settling {
    /// `ScanHost::stamp` of the start, and the wait from there.
    since: u32,
    wait_ms: u16,
    /// The trigger of the setup that the wait replaced: the sweep and the TRIG_TYPE word (6 bits).
    sweep: Sweep,
    kind: u8,
}

impl Settling {
    fn left_ms(&self, host: &dyn ScanHost) -> u16 {
        let gone = u16::try_from(host.ms_since(self.since)).unwrap_or(u16::MAX);
        self.wait_ms.saturating_sub(gone)
    }

    fn write_trigger<B: Bus>(&self, bus: &mut B) {
        bus.set(regs::TRIG_SWEEP, self.sweep as u16);
        bus.set(regs::TRIG_TYPE, u16::from(self.kind));
    }
}

/// How long the analog side moves after the change `before` -> `now` (None = not known).
fn settle_ms(before: Option<&Fe>, now: &Fe) -> u16 {
    match before {
        Some(b) if b.atten == now.atten => {
            let same = (b.offset, b.gain_code, b.coupling_code)
                == (now.offset, now.gain_code, now.coupling_code);
            if same { 0 } else { ANALOG_SETTLE_MS }
        }
        _ => RELAY_SETTLE_MS,
    }
}

impl Acquire {
    /// The start that is due is one of a stopped acquisition (RUN/STOP or a finished Single), not
    /// the restart of a running one.
    pub(super) fn starts_from_stop<B: Bus>(&self, bus: &mut B) -> bool {
        match self.run {
            RunState::Stopped { .. } => true,
            RunState::ShotHold => false,
            RunState::Running => bus.read_row(regs::STATUS) & regs::status::STOPPED != 0,
        }
    }

    /// The register writes of `start::start_at_mean`; own frame: inlined into start() the frame
    /// would pass the 1 KB limit of the stack guard of the firmware (no frame above 1 KB).
    ///
    /// A start from STOP, and every start that ends by itself (Single, segments), waits for the
    /// analog side when it changed; the restart of a running Auto or Normal acquisition does not
    /// (the picture follows the knob), it only keeps the rest of a wait that runs (`before`). A
    /// roll has no trigger and does not wait.
    #[inline(never)]
    pub(super) fn write_start<B: Bus>(
        &mut self,
        bus: &mut B,
        cal: &Cal,
        setup: &Setup,
        host: &dyn ScanHost,
        (from_stop, before): (bool, Option<Settling>),
    ) {
        let (fe, trig) = crate::start::write_setup(bus, cal, setup, self.placed_means);
        let changed = if from_stop || stops_by_itself(setup) {
            settle_ms(self.last_fe.as_ref(), &fe)
        } else {
            0
        };
        let wait_ms = changed.max(before.map_or(0, |b| b.left_ms(host)));
        self.last_fe = Some(fe);
        if wait_ms == 0 || setup.roll() {
            crate::start::run_and_arm(bus);
            return;
        }
        self.settling = Some(Settling {
            since: host.stamp(),
            wait_ms,
            sweep: setup.sweep,
            kind: trig.kind as u8,
        });
        if setup.sweep == Sweep::Auto {
            bus.set(regs::TRIG_SWEEP, Sweep::Normal as u16);
        }
        bus.set(regs::TRIG_TYPE, TYPE_NO_EVENT);
        // RUN 0 -> 1 is a record start: the old records are no answer to a take any more, a take
        // waits as on every armed run
        bus.set(regs::RUN, 0);
        bus.set(regs::STOP_REQ, 0);
        bus.set(regs::RUN, 1);
        bus.strobe(regs::CMD_RUN_HOLD);
    }

    /// End of the wait (`is_settling`): the trigger of the setup and CMD_ARM, so that no element of
    /// the record is older than this. `own_wait` = the caller's sequence (Self-cal, autoset) waits
    /// by itself: at once. CMD_ARM withdraws a take that waits for the record: it is asked again,
    /// with the window rows it wrote (nothing finished since the start, so no take is ready).
    pub fn arm_settled<B: Bus, P: StartPort + ?Sized>(
        &mut self,
        bus: &mut B,
        port: &P,
        own_wait: bool,
    ) {
        let Some(s) = self.settling.filter(|s| own_wait || s.left_ms(port.host()) == 0) else {
            return;
        };
        self.settling = None;
        s.write_trigger(bus);
        bus.strobe(regs::CMD_ARM);
        if HOLDERS.into_iter().any(|h| port.readout().is_held(h)) {
            bus.strobe_word(regs::CMD_TAKE, 1);
        }
    }

    /// Trigger Force (`start::force`). It ends a wait for the analog side: the user wants the
    /// record now.
    pub fn force<B: Bus>(&mut self, bus: &mut B) {
        if self.is_settling() {
            if let Some(s) = self.settling.take() {
                s.write_trigger(bus);
            }
        }
        crate::start::force(bus);
    }
}
