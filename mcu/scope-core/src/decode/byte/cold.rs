//! The set-up of the byte sampler, once per decode read: `mcu/fw/memory.x` places each module of
//! this name in the slow flash.
use super::{ByteSampler, Phase};
use crate::decode::level::{CfgError, Threshold, bit_period_q8};
use crate::decode::uart::{Bits, Config, Parity};

impl ByteSampler {
    #[inline(never)] // one copy for the four byte protocols
    #[cfg_attr(target_os = "none", optimize(size))]
    pub(crate) fn new(cfg: Config, th: Threshold) -> Result<ByteSampler, CfgError> {
        let period_q8 = bit_period_q8(cfg.sample_rate, cfg.baud)?;
        let data_bits = match cfg.bits {
            Bits::Seven => 7,
            Bits::Eight => 8,
        };
        let frame_bits = 1 + data_bits + u8::from(cfg.parity != Parity::None) + 1;
        Ok(ByteSampler {
            th,
            period_q8,
            idx: 0,
            next: 0,
            start_q8: 0,
            shift: 0,
            data_bits,
            parity: cfg.parity,
            frame_bits,
            level: None,
            phase: Phase::Idle,
        })
    }
}
