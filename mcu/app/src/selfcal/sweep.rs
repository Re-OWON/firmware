//! The halves sweep of the console `SCAL HALF? .. SWEEP` (a debug command: the `debug-cmds` feature
//! only): the position steps over the Self-cal run of the parent module.
use super::{NoStart, SWEEP_READ_MS, SelfCalState, SweepEvent};
use crate::command::{App, Ports};
use crate::timers::reached;
use scope_core::selfcal::{Correction, Fail, SWEEP_POINTS, SelfCal, SweepStep};

mod cold;
