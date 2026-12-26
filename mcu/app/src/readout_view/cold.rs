//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl CounterHold {
    /// Each pass: a changed channel (re)starts its hold; a hold that is over ends.
    #[inline(never)]
    pub fn track(&mut self, setup: &Setup, s: &UserSettings, ms: u32) {
        let interleave = setup.acq().derive().regs.interleave;
        for id in ChannelId::BOTH {
            let ch = id.index();
            let now = Some((
                setup.ch[ch],
                setup.bw_limit[ch],
                u64::from(s.probe(id).factor()),
                interleave,
            ));
            if self.seen[ch] != now {
                let period = self.period_ms[ch];
                self.seen[ch] = now;
                self.since[ch] = ms;
                self.hold_ms[ch] =
                    COUNTER_HOLD_MS + if period > COUNTER_TICK_MS { 3 * period } else { 0 };
            } else if ms.wrapping_sub(self.since[ch]) >= self.hold_ms[ch] {
                self.hold_ms[ch] = 0;
            }
        }
    }
}
