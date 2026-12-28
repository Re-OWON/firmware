//! The signal generator of the timing decoders' tests.

/// The sample codes of the high and the low level.
pub(crate) const HI: i8 = 50;
pub(crate) const LO: i8 = -40;

/// Level runs -> FIFO pops, one sample every `sample` (run lengths and `sample` in one unit):
/// sample k is the level at time k x `sample`, so a run off the sample grid is one sample longer or
/// shorter by its phase. A little deterministic noise lies on both levels.
pub(crate) fn pops(runs: &[(bool, u32)], sample: u32) -> Vec<u16> {
    let (mut out, mut end) = (Vec::new(), 0);
    for &(high, len) in runs {
        end += len as usize;
        while out.len() * (sample as usize) < end {
            let noise = ((out.len() * 7919) % 7) as i8 - 3;
            out.push(i16::from(if high { HI } else { LO } + noise) as u16);
        }
    }
    out
}
