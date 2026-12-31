//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;
use crate::window::TraceStart;

/// Write `setup` (calibrated by `cal`) and start the acquisition; `trig_means` = the running mean
/// of each channel (codes, CH1 first), which place a relative trigger band. Returns the front-end
/// words it wrote (console `FE?`).
#[cfg_attr(target_os = "none", optimize(size))]
pub fn start_at_mean<B: Bus>(
    bus: &mut B,
    cal: &Cal,
    setup: &Setup,
    trig_means: [i16; 2],
) -> scope_core::fe::Fe {
    let (written, _) = write_setup(bus, cal, setup, &setup.trig(), trig_means);
    run_and_arm(bus);
    written
}

/// Where the read-out of a record that is not held finds its trace: at the crossing that the
/// display aligns it to. The running mean is read for a relative level only.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))]
pub(super) fn running_start<'a, B: Bus>(
    bus: &mut B,
    setup: &Setup,
    rec: &RecordView,
    acq: &'a scope_core::acq::Acq,
) -> TraceStart<'a> {
    let source = setup.trig_source;
    let mean = setup.trig_ac.then(|| crate::acquire::trig_mean(bus, source));
    match scope_core::trig_align::Edge::of_record(setup, rec, mean) {
        [Some(edge), other] => TraceStart::Crossing { acq, source, edge, other },
        [None, _] => TraceStart::Nominal,
    }
}

/// The settings part of `start_at_mean`; returns the front-end and the trigger words it wrote.
pub(crate) fn write_setup<B: Bus>(
    bus: &mut B,
    cal: &Cal,
    setup: &Setup,
    trig: &scope_core::acq::Trig,
    trig_means: [i16; 2],
) -> (scope_core::fe::Fe, scope_core::acq::TrigRegs) {
    // No generator writes: the generator owns its output, a restart (V/div, AUTO, Self-cal step)
    // keeps it. The fw switches it off (gen::off: power-up = output on) once per fresh
    // configuration (boot, RELOAD) before the first start.
    let written = scope_core::fe::front_end(cal, &setup.ch);
    write_fe(&written, bus, setup.bw_limit);
    let acq = setup.acq().derive();
    acq.regs.write(bus);
    // A finished sequence is held on its newest segment (the one the fill showed last)
    bus.set(regs::SEG_SEL, newest_segment(acq.segments()));
    let trig = trig.regs_within(written.top_code(), trig_means);
    trig.write(bus);
    // No window: every take writes its own (window::write).
    render(setup).write(bus);
    // Roll (scope_core::acq::ROLL_FROM_TB): the recorder fills continuously and never waits for a
    // trigger
    bus.set(regs::ROLL, u16::from(setup.roll()));
    (written, trig)
}

/// The run part of `start_at_mean`.
pub(crate) fn run_and_arm<B: Bus>(bus: &mut B) {
    bus.set(regs::STOP_REQ, 0);
    bus.set(regs::RUN, 1);
    bus.strobe(regs::CMD_RUN_HOLD); // RUN is a level, the strobe is the run/hold event
    bus.strobe(regs::CMD_ARM);
}
