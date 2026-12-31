//! The table points the FPGA plays and their clean-jump values.
use super::TABLE_LEN;

/// Table samples from one played point to the next.
pub const POINT_SAMPLES: usize = 8;

/// Table points the FPGA plays (the uploaded table): every 8th sample, 1024 uniform segments, the
/// last one interpolating to point 0 (the periodic signal).
pub const POINTS: usize = TABLE_LEN / POINT_SAMPLES;

/// Clean-jump rule: a segment has a clean jump when exactly one step is >= JUMP_BIG codes and every
/// other step is < JUMP_QUIET. A fall counts one code less, the one's-complement magnitude: the DAC
/// stream depends on it.
pub const JUMP_BIG: i32 = 64;
pub const JUMP_QUIET: i32 = 16;

/// Point k (= sample 8k) and its value of `regs::GEN_JUMP` (written just before the point's
/// `regs::GEN_DATA`):
/// [3] clean jump, [2:0] the jump's step position 0..7 in the segment ENDING at point k (k = 0: the
/// last segment, point 1023 -> 0). `s(i)` = table sample i, i < TABLE_LEN (no table in RAM: 9
/// samples per point).
pub fn point(s: impl Fn(usize) -> u16, k: usize) -> (u16, u8) {
    let start = (k + POINTS - 1) % POINTS * 8;
    let (mut big, mut mid, mut pos) = (0u8, false, 0u8);
    let mut prev = s(start);
    for j in 1..=8 {
        let cur = s((start + j) % TABLE_LEN);
        let d = i32::from(cur) - i32::from(prev);
        let mag = if d < 0 { -d - 1 } else { d };
        if mag >= JUMP_BIG {
            if big == 0 {
                pos = (j - 1) as u8;
            }
            big = big.saturating_add(1);
        } else if mag >= JUMP_QUIET {
            mid = true;
        }
        prev = cur;
    }
    (prev, if big == 1 && !mid { 8 | pos } else { 0 })
}
