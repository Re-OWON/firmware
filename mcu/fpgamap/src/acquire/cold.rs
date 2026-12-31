//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::acq::{trig_levels_moved, write_trig_levels};
use scope_core::acq::{RecordHeight, Sweep};
use scope_core::measure::Update;
use scope_core::readout::HOLDERS;
use scope_core::setup::stops_by_itself;

/// The input of the ADC still moves after a write of the front-end words: a step of 4 div (offset)
/// or of one range (gain) is within 1 code of its end after about 200 ms, with the attenuator relay
/// it is still 7 codes off after 240 ms.
const ANALOG_SETTLE_MS: u16 = 250;
const RELAY_SETTLE_MS: u16 = 400;

/// TRIG_TYPE code without a signal event (`fpga/scope` module `trigger`, `TrigType`). With a
/// sweep that is not auto, which would force events, an armed recorder takes only a Force.
const TYPE_NO_EVENT: u16 = 7;

/// The analog side moves since a start wrote a change of its words.
#[derive(Clone, Copy, Debug)]
pub(super) struct Settling {
    /// `ScanHost::stamp` of a start, and the time to the end of the move from there.
    since: u32,
    wait_ms: u16,
    /// The acquisition runs without trigger events until then: the trigger of its setup.
    held: Option<HeldTrigger>,
}

/// The sweep and the TRIG_TYPE word (6 bits) that a wait replaced.
#[derive(Clone, Copy, Debug)]
struct HeldTrigger {
    sweep: Sweep,
    kind: u8,
}

impl Settling {
    fn left_ms(&self, host: &dyn ScanHost) -> u16 {
        let gone = u16::try_from(host.ms_since(self.since)).unwrap_or(u16::MAX);
        self.wait_ms.saturating_sub(gone)
    }

    pub(super) fn holds_trigger(&self) -> bool {
        self.held.is_some()
    }
}

impl HeldTrigger {
    fn write<B: Bus>(self, bus: &mut B) {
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

/// The longest wait of RUN/STOP for a finished deep record: beyond it the key seems dead (Normal
/// without a trigger, slow time bases).
pub const STOP_WAIT_MS: u16 = 500;

impl Acquire {
    /// The start that is due is one of a stopped acquisition (RUN/STOP or a finished Single), not
    /// the restart of a running one.
    pub(super) fn starts_from_stop<B: Bus>(&self, bus: &mut B) -> bool {
        match self.run {
            RunState::Stopped { .. } => true,
            RunState::ShotHold => false,
            RunState::Running | RunState::Stopping { .. } => {
                bus.read_row(regs::STATUS) & regs::status::STOPPED != 0
            }
        }
    }

    /// Before the writes of a start: the running acquisition ends (RUN 0 drops the record in
    /// flight), so a record that finished is one of it, and an event from here on is one of the
    /// acquisition that starts.
    #[inline(never)]
    pub(super) fn end_records<B: Bus>(&mut self, bus: &mut B) {
        bus.set(regs::RUN, 0);
        if bus.read_events(regs::EVENTS) & regs::events::RECORD_DONE != 0 {
            bus.clear_events(regs::EVENTS, regs::events::RECORD_DONE);
            self.record_finished();
        }
    }

    /// The register writes of `start::start_at_mean`; own frame: inlined into start() the frame
    /// would pass the 1 KB limit of the stack guard of the firmware (no frame above 1 KB).
    ///
    /// A start from STOP, and every start that ends by itself (Single, segments), waits for the
    /// analog side while it moves, also from a change that an earlier start wrote (`before`: a knob
    /// turned in Auto, then Single). A changed restart of a running Auto or Normal acquisition does
    /// not (the picture follows the knob), an unchanged one keeps a wait that runs. A roll has no
    /// trigger and does not wait.
    #[inline(never)]
    pub(super) fn write_start<B: Bus>(
        &mut self,
        bus: &mut B,
        cal: &Cal,
        setup: &Setup,
        host: &dyn ScanHost,
        (from_stop, before): (bool, Option<Settling>),
    ) {
        let trig = setup.trig_at(self.heights);
        self.placed_hyst = trig.hyst[trig.source.index()];
        let (fe, trig) = crate::start::write_setup(bus, cal, setup, &trig, self.placed_means);
        let changed = settle_ms(self.last_fe.as_ref(), &fe);
        let wait_ms = changed.max(before.map_or(0, |b| b.left_ms(host)));
        self.last_fe = Some(fe);
        let waits = from_stop
            || stops_by_itself(setup)
            || changed == 0 && before.is_some_and(|b| b.holds_trigger());
        let held = (waits && wait_ms != 0 && !setup.roll())
            .then_some(HeldTrigger { sweep: setup.sweep, kind: trig.kind as u8 });
        self.settling = (wait_ms != 0).then(|| Settling { since: host.stamp(), wait_ms, held });
        if held.is_none() {
            crate::start::run_and_arm(bus);
            return;
        }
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

    /// A new record of the started `setup` with its measured values: the hysteresis follows its
    /// height with the next `follow_trig`, at once after a Trigger Force. Without records (Normal,
    /// no trigger) it stays.
    #[inline(never)]
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn see_heights(&mut self, setup: &Setup, meas: &[Option<Update>; 2]) {
        let Some(top) = self.last_fe.as_ref().map(Fe::top_code) else { return };
        let forced = core::mem::take(&mut self.forced);
        let rate = setup.acq().derive().rate_milli_sps();
        for (c, u) in meas.iter().enumerate() {
            if !setup.ch[c].on {
                self.heights[c] = None;
            } else if let Some(seen) = u.as_ref().and_then(|u| {
                let clipped = i16::from(u.levels.max).max(-i16::from(u.levels.min)) >= top;
                RecordHeight::of(setup.ch[c].range, setup.bw_limit[c], u.height(rate)?, clipped)
            }) {
                self.heights[c] = Some(Height::after(self.heights[c], seen, forced));
            }
        }
    }

    /// Place the trigger thresholds of the started `setup` for the heights last seen
    /// (`see_heights`) and, relative ones, for the mean last read (`read_trig_means`): the
    /// thresholds are written again only when a channel's words move by more than `MEAN_DEAD_BAND`
    /// (the source channel; with I2C / SPI or a qualifier also the other one, which has its own
    /// mean), and not into a stopped or held acquisition. Clear of the ends of the codes they do
    /// not depend on the mean, so nothing is written.
    #[inline(never)]
    pub fn follow_trig<B: Bus>(&mut self, bus: &mut B, setup: &Setup) {
        let Some(fe) = &self.last_fe else { return };
        let (trig, top, means) = (setup.trig_at(self.heights), fe.top_code(), self.means());
        let moved = trig.hyst[trig.source.index()] != self.placed_hyst
            || trig_levels_moved(&trig, top, self.placed_means, means);
        if !moved || !self.run.records() || self.held(&mut *bus, setup) {
            return;
        }
        write_trig_levels(bus, &trig, top, means);
        (self.placed_means, self.placed_hyst) = (means, trig.hyst[trig.source.index()]);
    }

    /// End of the move (`is_settling`). An acquisition that waited for it gets the trigger of its
    /// setup and CMD_ARM, so that no element of the record is older than this. `own_wait` = the
    /// caller's sequence (Self-cal) waits by itself: at once. CMD_ARM withdraws a take
    /// that waits for the record: it is asked again, with the window rows it wrote (nothing
    /// finished since the start, so no take is ready).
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
        let Some(held) = s.held else { return };
        held.write(bus);
        bus.strobe(regs::CMD_ARM);
        if HOLDERS.into_iter().any(|h| port.readout().is_held(h)) {
            bus.strobe_word(regs::CMD_TAKE, 1);
        }
    }

    /// Trigger Force (`start::force`). It ends a wait for the analog side: the user wants the
    /// record now.
    pub fn force<B: Bus>(&mut self, bus: &mut B) {
        if self.run.records() {
            self.forced = true;
            if let Some(held) = self.settling.as_mut().and_then(|s| s.held.take()) {
                held.write(bus);
            }
        }
        crate::start::force(bus);
    }
}
