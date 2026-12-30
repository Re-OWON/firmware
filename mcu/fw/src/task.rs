//! The queries every background task answers: busy (auto-off is held off), progress (the progress
//! bar 0x7D and the FRAME? end line) and exempt (the pass is left out of the LOOP? maximum). All
//! queries run over the one task list (`task_list!`); a new task implements this trait and is
//! added there. Polls keep their own arguments.
use crate::pass::selfcal::SelfCalState;
use crate::pass::state::FileState;
use scope_core::readout::{Holder, ReadOut};

/// Query side of a task. Defaults: idle, no bar, not exempt.
pub(crate) trait Task {
    /// The task is running, the auto power-off must not fire.
    fn busy(&self) -> bool {
        false
    }
    /// The task is running and does not end while a RAM loader take owns the scope: `take_pass`
    /// serves the drive only.
    fn busy_in_take(&self) -> bool {
        self.busy()
    }
    /// The progress-bar percent, None = no bar.
    fn progress(&self) -> Option<u8> {
        None
    }
    /// A pass in which the task runs is long by design: left out of the LOOP? pass maximum.
    /// Only `pass_power` reads it (`LoopStat::record` counts the pass as exempt, not in `max_us`);
    /// a save cancelled between a pass top and `pass_files` adds one extra exempt pass: one pass
    /// less in the LOOP? maximum, no effect on the auto power-off (that reads `busy`) or on any
    /// sleep.
    fn exempt(&self) -> bool {
        false
    }
}

/// The auto power-off waits for a running READ/WRITE.
impl Task for usb_disk::Disk<'_> {
    fn busy(&self) -> bool {
        usb_disk::Disk::busy(self)
    }
    fn busy_in_take(&self) -> bool {
        false
    }
}

/// The one task list: `$field: $ty` per task, in progress priority order. It defines `Tasks` (a
/// borrow of each task) and its queries, each over every task of the list (static dispatch: a
/// task's trait defaults fold away).
macro_rules! task_list {
    ($($field:ident: $ty:ty),* $(,)?) => {
        /// A borrow of every task (`list`); the queries run over all of them.
        pub(crate) struct Tasks<'a> {
            $(pub(crate) $field: &'a $ty,)*
        }

        impl Tasks<'_> {
            /// Any task is busy.
            // per pass: stays in the main loop's fast flash
            #[inline(always)]
            pub(crate) fn busy(&self) -> bool {
                false $(|| Task::busy(self.$field))*
            }
            /// Any task is busy that a RAM loader take does not let end.
            pub(crate) fn busy_in_take(&self) -> bool {
                false $(|| Task::busy_in_take(self.$field))*
            }
            /// The progress of the first task that shows a bar (list order = priority).
            #[inline(always)]
            pub(crate) fn progress(&self) -> Option<u8> {
                None $(.or_else(|| Task::progress(self.$field)))*
            }
            /// Any task is exempt.
            #[inline(always)]
            pub(crate) fn exempt(&self) -> bool {
                false $(|| Task::exempt(self.$field))*
            }
        }
    };
}

// List order = progress priority (Self-cal, then the CSV save; the others show no bar). A task's
// trait defaults (idle, no bar, not exempt) keep it out of a query it has no part in: a screenshot
// save is exempt only (no bar; not busy), as the arbiter's (`ReadOut`); the drive, the data log and
// the ARB load are busy only.
task_list!(
    selfcal: SelfCalState,
    exports: files::exports::Exports,
    readout: ReadOut,
    disk: usb_disk::Disk<'static>,
    log: files::logger::Logger,
    arb: files::arb::ArbLoad,
);

/// The task list of the owners (pass_power, pass_files, pass_draw, FRAME? and the screenshot's
/// progress).
#[inline(always)]
pub(crate) fn list<'a>(
    selfcal: &'a SelfCalState,
    files: &'a FileState,
    disk: &'a usb_disk::Disk<'static>,
    readout: &'a ReadOut,
) -> Tasks<'a> {
    Tasks { selfcal, exports: &files.exports, readout, disk, log: &files.log, arb: &files.arb }
}

/// The picture and CSV saves. The table exports hold no read-out claim: auto-off waits for them and
/// their passes are long; what a picture or a Wave csv save holds off is the arbiter's (`ReadOut`).
impl Task for files::exports::Exports {
    fn busy(&self) -> bool {
        self.table_busy()
    }
    fn progress(&self) -> Option<u8> {
        self.percent()
    }
    fn exempt(&self) -> bool {
        self.table_busy()
    }
}

/// What the read-out arbiter holds: a CSV save keeps the auto power-off off and its passes are left
/// out of the LOOP? maximum; a screenshot save leaves its passes out of the maximum only (no bar,
/// auto-off not held).
impl Task for ReadOut {
    fn busy(&self) -> bool {
        self.is_held(Holder::Csv)
    }
    fn exempt(&self) -> bool {
        self.is_held(Holder::Csv) || self.is_held(Holder::Shot)
    }
}

/// A running data log holds the auto power-off off (`pass::power` also stops it before every
/// power-off).
impl Task for files::logger::Logger {
    fn busy(&self) -> bool {
        self.active()
    }
}

/// A running arbitrary-wave file load holds the auto power-off off too.
impl Task for files::arb::ArbLoad {
    fn busy(&self) -> bool {
        self.active()
    }
}
