//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Fit {
    /// The crossing relative to k0 (1/256 steps) of the least-squares line through the episode's
    /// samples, in i128 (k, n <= 2^20: sxx <= 2^60); None with a slope of the wrong sign. A
    /// function of its own: the long episodes only (slow slopes), off `close`'s straight line.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    #[inline(never)]
    pub(super) fn rel_wide(&self, level: i16, rising: bool) -> Option<i64> {
        let n = i128::from(self.n);
        let a = n * i128::from(self.sxx) - i128::from(self.sx) * i128::from(self.sx);
        let b = n * i128::from(self.sxy) - i128::from(self.sx) * i128::from(self.sy);
        if a <= 0 || (b > 0) != rising || b == 0 {
            return None;
        }
        let s = i128::from(SUB);
        let rel =
            s * i128::from(self.sx) * b + s * (n * i128::from(level) - i128::from(self.sy)) * a;
        // the divisor's sign goes to the dividend: rounded toward 0 either way
        let rel = if b < 0 { -rel } else { rel };
        Some(crate::num::div_i128(rel, n * b.abs()) as i64)
    }
}
