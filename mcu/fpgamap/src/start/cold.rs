//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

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
    // No generator writes: the generator owns its output, a restart (V/div, AUTO, Self-cal step)
    // keeps it. The fw switches it off (gen::off: power-up = output on) once per fresh
    // configuration (boot, RELOAD) before the first start.
    let written = scope_core::fe::front_end(cal, &setup.ch);
    write_fe(&written, bus, setup.bw_limit);
    let acq = setup.acq().derive();
    acq.regs.write(bus);
    // A finished sequence is held on its newest segment (the one the fill showed last)
    bus.set(regs::SEG_SEL, newest_segment(acq.segments()));
    setup.trig().regs_within(written.top_code(), trig_means).write(bus);
    // No window: every take writes its own (window::write).
    render(setup).write(bus);
    // Roll (scope_core::acq::ROLL_FROM_TB): the recorder fills continuously and never waits for a
    // trigger
    bus.set(regs::ROLL, u16::from(setup.roll()));
    bus.set(regs::STOP_REQ, 0);
    bus.set(regs::RUN, 1);
    bus.strobe(regs::CMD_RUN_HOLD); // RUN is a level, the strobe is the run/hold event
    bus.strobe(regs::CMD_ARM);
    written
}
