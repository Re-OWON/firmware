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
    #[expect(
        clippy::needless_range_loop,
        reason = "the index is also a value here (sample number, address, step), so an iterator over the slice would hide the pairing the loop states"
    )]
    pub fn step(&mut self, master: &Cal, m: [Option<Sample>; 2]) -> Progress {
        if self.point.is_half() {
            return self.half_step(master, m);
        }
        let (r, p) = (self.range as usize, self.point.cell());
        let before = [self.corr.cell(0, r, p), self.corr.cell(1, r, p)];
        let mut fail = None;
        for c in 0..2 {
            if let Err(f) = self.channel(master, c, m[c]) {
                fail = Some((f, c as u8));
                break;
            }
        }
        self.note_step(m, before, [self.corr.cell(0, r, p), self.corr.cell(1, r, p)]);
        if let Some((f, c)) = fail {
            return Progress::Failed(f, c);
        }
        if self.done() != [true; 2] {
            return Progress::Again;
        }
        self.iter = [0; 2];
        if let Job::SelfCal { done, .. } = &mut self.job {
            *done = [false; 2];
        }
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
