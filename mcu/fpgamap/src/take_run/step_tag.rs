//! The LOOP? step tags: what a step of a main-loop pass was, for its time statistic and for the
//! scheduler (app::take_loop).

use scope_core::take::{ComputeStep, FFT_COMPUTE_STEPS};

/// A step of the take-run, with its number in `LOOP?`, `LOOP STEPS?`, `LOOP NS?` and `LOOP SUMS?`
/// (1 and 6 have no step).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u8)]
pub enum StepTag {
    /// No run.
    Idle = 0,
    /// CMD_TAKE / CMD_REWINDOW.
    Take = 2,
    WaitReady = 3,
    /// A Pop step of the display or the FFT read.
    Pop = 4,
    Release = 5,
    Done = 7,
    /// Measure read 0.
    LevelHistogram = 8,
    /// Measure FIFO read 1 or the replay of the kept codes.
    Timing = 9,
    Compute0 = 10,
    Compute1 = 11,
    Compute2 = 12,
    Compute3 = 13,
    Compute4 = 14,
    Compute5 = 15,
    Compute6 = 16,
    Compute7 = 17,
    /// A deferred FFT compute step (not a plan step).
    Defer = 18,
    /// The trace span upload after a finished run (not a plan step, spans::FrameUpload::pass).
    SpanUpload = 19,
    /// A Pop step of the decode read (scope_core::take::Purpose::Decode).
    Decode = 20,
}

const _: () = assert!(StepTag::Compute0 as u8 + FFT_COMPUTE_STEPS == StepTag::Defer as u8);

impl StepTag {
    /// Entries of a table indexed by the tag.
    pub const COUNT: usize = StepTag::Decode as usize + 1;

    /// Every tag, in the order of its number.
    pub const ALL: [StepTag; 19] = [
        StepTag::Idle,
        StepTag::Take,
        StepTag::WaitReady,
        StepTag::Pop,
        StepTag::Release,
        StepTag::Done,
        StepTag::LevelHistogram,
        StepTag::Timing,
        StepTag::Compute0,
        StepTag::Compute1,
        StepTag::Compute2,
        StepTag::Compute3,
        StepTag::Compute4,
        StepTag::Compute5,
        StepTag::Compute6,
        StepTag::Compute7,
        StepTag::Defer,
        StepTag::SpanUpload,
        StepTag::Decode,
    ];

    /// The tag of plan Compute step `step`.
    #[inline]
    pub const fn compute(step: ComputeStep) -> StepTag {
        match step {
            ComputeStep::Pre => StepTag::Compute0,
            ComputeStep::Columns0 => StepTag::Compute1,
            ComputeStep::Columns1 => StepTag::Compute2,
            ComputeStep::Rows0 => StepTag::Compute3,
            ComputeStep::Rows1 => StepTag::Compute4,
            ComputeStep::Rows2 => StepTag::Compute5,
            ComputeStep::Rows3 => StepTag::Compute6,
            ComputeStep::Post => StepTag::Compute7,
        }
    }

    /// A Compute step of the plan: no deferred one, no span upload, no decode Pop.
    #[inline]
    pub const fn is_plan_compute(self) -> bool {
        self as u8 >= StepTag::Compute0 as u8 && self as u8 <= StepTag::Compute7 as u8
    }

    /// A plan step of a run that is no Compute step.
    #[inline]
    pub const fn is_short_plan_step(self) -> bool {
        self as u8 != StepTag::Idle as u8 && (self as u8) < StepTag::Compute0 as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_numbers_are_the_ones_of_the_loop_replies() {
        let numbers = StepTag::ALL.map(|t| t as u8);
        let wire = [0, 2, 3, 4, 5, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20];
        assert_eq!(numbers, wire);
        for step in ComputeStep::ALL {
            assert_eq!(StepTag::compute(step) as u8, 10 + step as u8);
        }
    }
}
