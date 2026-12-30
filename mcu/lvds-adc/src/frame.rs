//! The frames of a serial set-up bus, as the chip at its end takes them: select low, the high bit
//! first, a bit at each rising clock edge.

#[derive(Clone, Copy, Debug)]
pub(crate) struct BusLevels {
    pub(crate) select_n: bool,
    pub(crate) clock: bool,
    pub(crate) data: bool,
}

/// `word` holds the last 32 bits, the last one lowest.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Frame {
    pub(crate) word: u32,
    pub(crate) bits: u32,
}

/// None = no frame runs.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FrameReceiver(Option<Frame>);

impl FrameReceiver {
    /// One change of the levels; gives the frame that ends with it. A bit is taken with the levels
    /// that stood before the clock edge.
    pub(crate) fn step(&mut self, before: BusLevels, now: BusLevels) -> Option<Frame> {
        if before.select_n {
            if !now.select_n {
                self.0 = Some(Frame::default());
            }
            return None;
        }
        if let (Some(frame), false, true) = (self.0.as_mut(), before.clock, now.clock) {
            frame.word = frame.word << 1 | u32::from(before.data);
            frame.bits += 1;
        }
        if now.select_n { self.0.take() } else { None }
    }
}
