//! The scale of a run: which view columns its bins fall into and where the level of a bin power
//! stands in the power codes of the columns.

use super::bins::log2_q16;
use super::{Columns, FftSize, LOG2_M, Run};

/// Left shift of the load into the scratch for the 8K path's bins (the 8K take, the 16K read 0).
pub(super) const LOAD_SHIFT_8K: i32 = 8;
/// The same for the 16K read 1 (its y sums are 2 bits coarser, `dif4_add`).
pub(super) const LOAD_SHIFT_16K_READ1: i32 = 10;
/// log2 of the half amplitude 64 of a full-scale sine in the loaded record (the 0 dBFS bin).
const HALF_AMPLITUDE_LOG2: i32 = 6;
/// Level offset (octaves of power) of a record loaded with `load_shift` left shift bits: the power
/// scales as the amplitude squared, and a full-scale sine's half amplitude is 2^6.
pub(super) const fn level_offset(load_shift: i32) -> i32 {
    2 * (load_shift - HALF_AMPLITUDE_LOG2)
}

/// `ZERO_DBFS_CODE` as a Q16 log2 level (1 code = 2^10): the fold adds it to the columns and the
/// peak, `Run::peak_dbfs` removes it again.
pub(super) const ZERO_DBFS_Q16: i32 = (crate::fft::ZERO_DBFS_CODE as i32) << 10;

impl Run {
    /// The view columns of the run's bins.
    pub(super) fn shown_columns(&self) -> Columns {
        let bins_of_16k = self.size == FftSize::K16 || self.half_bins();
        self.fold.columns(LOG2_M + u32::from(bins_of_16k) - u32::from(self.fold_shift()))
    }

    /// The Q16 level of the bin power 1 in the scale of the columns, for a read of `load_shift`.
    pub(super) fn level_base(&self, load_shift: i32) -> i32 {
        // log2_q16 < 64 << 16 = 2^22; exp is a sum of a few shift counts (|exp| < 2^8), so the
        // base is below 2^26 and no level reaches 2^27
        let octaves = 2 * i32::from(self.exp) + level_offset(load_shift);
        (octaves << 16) - 2 * log2_q16(self.sum_w.max(1) as u64) + ZERO_DBFS_Q16
    }
}
