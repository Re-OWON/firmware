//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl CounterHold {
    /// Each pass: a changed channel (re)starts its hold; a hold that is over ends. When the input
    /// of a lane changes, the rows of a channel can hold a steady reading of the other channel's
    /// signal until `COUNTER_CLEAR_MS`, so the hold lasts that long. A later change does not end it
    /// earlier.
    #[inline(never)]
    pub fn track(&mut self, setup: &Setup, s: &UserSettings, ms: u32) {
        let regs = setup.acq().derive().regs;
        let joined = regs.interleave.then_some(regs.ch_enable);
        for id in ChannelId::BOTH {
            let ch = id.index();
            let now = Some(InputSetup {
                front_end: setup.ch[ch],
                bw_limit: setup.bw_limit[ch],
                probe_factor: u64::from(s.probe(id).factor()),
                joined,
            });
            if self.seen[ch] != now {
                let new_input = self.seen[ch].is_some_and(|seen| seen.joined != joined);
                let clear_ms = if new_input { measure::COUNTER_CLEAR_MS } else { 0 };
                let left_ms = self.hold_ms[ch].saturating_sub(ms.wrapping_sub(self.since[ch]));
                self.seen[ch] = now;
                self.since[ch] = ms;
                (self.read_ms[ch], self.replaced[ch]) = (ms, false);
                self.levels[ch].restart(self.period_ms[ch]);
                self.hold_ms[ch] = measure::COUNTER_HOLD_MS.max(clear_ms).max(left_ms);
            } else if ms.wrapping_sub(self.since[ch]) >= self.hold_ms[ch] {
                self.hold_ms[ch] = 0;
            }
        }
    }
}
