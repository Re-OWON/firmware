//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl SelfCal {
    /// One step: `m` = both channels' results (averaged over AVG_UPDATES, see Acc) measured with
    /// `setup()` and the master corrected by `current()`. Own frame (stack frame limit of the flash
    /// toolchain's check).
    #[inline(never)]
    // Use: Self-cal only, once per measurement update.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> Progress {
        if self.point.is_half() {
            return self.half_step(master, m);
        }
        let (r, p) = (self.range as usize, self.point.cell());
        let before = ChannelId::each(|c| self.corr.cell(c, r, p));
        let mut fail = None;
        for c in ChannelId::BOTH {
            if let Err(f) = self.channel(master, c, m[c.index()]) {
                fail = Some((f, c));
                break;
            }
        }
        self.note_step(m, before, ChannelId::each(|c| self.corr.cell(c, r, p)));
        if let Some((f, c)) = fail {
            return Progress::Failed(f, c);
        }
        if self.done() != [true; 2] {
            return Progress::Again;
        }
        self.iter = [0; 2];
        self.job.done = [false; 2];
        self.below = [None; 2];
        self.above = [None; 2];
        if let Some(next) = self.point.next_of_range() {
            self.point = next;
        } else if self.range < RANGE_MAX {
            self.point = Point::Lo;
            self.range += 1;
        } else {
            self.range = HALF_RANGE;
            self.point = Point::HalfCh1;
            self.corr.halves = [HalfMatch::Probe; 2];
        }
        Progress::Again
    }
}
