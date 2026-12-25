//! `LOOP?`, `LOOP STEPS?` / `NS?` / `SUMS?` / `BINS?` / `SWEEP?` / `READY?` / `EV?` replies: raw
//! records (reply::raw; the host text in the host decoder, pinned by its selftest).
use super::raw::{Rec, put_words, rec, words};
use crate::loop_stat::LoopStat;
use crate::{Line, ReplyText};
use fpgamap::events::{BY_SLOTS, EventCounts};

/// Largest count `LOOP?` prints per event counter (5 digits: the reply line is nearly full,
/// `LINE_CAP`); a counter at this value means 'at least'.
const SHOWN_MAX: u32 = 99_999;

/// Largest count `LOOP?` prints per holder of the underrun attribution (2 digits: the reply line
/// has no room for five digits per holder, `LINE_CAP`); a count at this value means 'at least'.
const BY_SHOWN_MAX: u32 = 99;

/// (underrun, overrun) as `LOOP?` prints them, each at most `SHOWN_MAX`.
fn shown(e: &EventCounts) -> (u32, u32) {
    (e.fifo_underrun.min(SHOWN_MAX), e.stream_overrun.min(SHOWN_MAX))
}

/// The underrun sightings per read-out holder as `LOOP?` prints them (slots of
/// `events::BY_NAMES`), each at most `BY_SHOWN_MAX`.
fn underrun_by_shown(e: &EventCounts) -> [u32; BY_SLOTS] {
    e.underrun_by.map(|n| n.min(BY_SHOWN_MAX))
}

/// The values of the `LOOP?` line (fw: UiState sweep, DiagState, usbd Ep0Counters, FPGA events).
pub struct LoopStatus<'a> {
    /// Pass times; the loop-time gate is over5ms / count <= 1 %.
    pub passes: &'a LoopStat,
    pub stack_free: u32,
    pub stack_total: u32,
    pub sweep_us: u32,
    pub sweep_passes: u32,
    pub sweep_bands: u32,
    pub sweep_max_band_us: u32,
    pub push_errors: u32,
    /// `none` / `length` / `bus` / `timeout`.
    pub last_push_error: &'a str,
    pub sh_max_us: u32,
    pub sh_max_tag: u8,
    pub max_pass_sh_us: u32,
    pub ep0_zlp: u32,
    pub ep0_setup: u32,
    pub ep0_out: u32,
    /// The FPGA events register counts; `loop_status` prints them up to its limits.
    pub events: &'a EventCounts,
}

/// `LOOP?` as the raw record (reply::raw) `%LOOP <last> <p99 known> <count> <p99> <max> <ex>
/// <exmax> <stack free> <of> <sweep us> <passes> <bands> <band max> <push errors> <shmax> <tag>
/// <maxsh> <zlp> <setup> <out> <over5ms> <ev u> <ev o> <by per holder ...>` (`last` a string token,
/// `p99 known` 0 = the open last bin); the host decoder shows it as the text `LOOP n <count> p99
/// <us|open> max .. stack free <f> of <t> sweep us .. passes .. bands .. band max .. push errors ..
/// last <none|length|bus|timeout> shmax .. tag .. maxsh .. ep0 zlp .. setup .. out .. over5ms .. ev
/// u/o by <holder>:<n> ..|by -`.
pub fn loop_status<'a>(v: &'a LoopStatus<'a>) -> impl ReplyText + 'a {
    let (p, p99_us) = (v.passes, v.passes.percentile_bound_us(990));
    let (underrun, overrun) = shown(v.events);
    rec("LOOP", move |r| {
        r.tok(v.last_push_error);
        r.ws(&words![
            p99_us.is_some(),
            p.count,
            p99_us.unwrap_or(0),
            p.max_us,
            p.exempt,
            p.exempt_max_us,
            v.stack_free,
            v.stack_total,
            v.sweep_us,
            v.sweep_passes,
            v.sweep_bands,
            v.sweep_max_band_us,
            v.push_errors,
            v.sh_max_us,
            v.sh_max_tag,
            v.max_pass_sh_us,
            v.ep0_zlp,
            v.ep0_setup,
            v.ep0_out,
            p.over5ms(),
            underrun,
            overrun,
        ]);
        r.ws(&underrun_by_shown(v.events));
    })
}

/// `%<label> <n> ...` (raw record; host text `STEPS <us per step tag>` / `NS <passes per tag>` /
/// `BINS <passes per bin>` / `BANDS <us per band>`).
pub fn numbers<'a, T: Copy + Into<u32>>(label: &'a str, values: &'a [T]) -> impl ReplyText + 'a {
    rec(label, move |r| words_of(r, &mut values.iter().map(|&n| n.into())))
}

/// The one copy of the word loop of `numbers`, whatever the element type.
#[inline(never)]
fn words_of(r: &mut Rec, values: &mut dyn Iterator<Item = u32>) {
    values.for_each(|n| r.w(n));
}

/// `%EV <n>` (raw record; host text `EV rec <n>`): the record-done sightings of the events register poll
/// (`EventCounts::record_done`, u32 wrapping).
pub fn events_rec(n: u32) -> impl ReplyText {
    move |out: &mut Line| put_words(out, "EV", &[n])
}

/// `%READY <first us lo> <hi> <n> <max> <rewin us lo> <hi> <n> <max>` (raw record; host text
/// `READY first us <sum> n <n> max <us> rewin us <sum> n <n> max <us>`): per take kind (first, re-window) = (summed us, waits, max us).
pub fn ready(first: (u64, u32, u32), rewin: (u64, u32, u32)) -> impl ReplyText {
    move |out: &mut Line| {
        put_words(
            out,
            "READY",
            &[
                first.0 as u32,
                (first.0 >> 32) as u32,
                first.1,
                first.2,
                rewin.0 as u32,
                (rewin.0 >> 32) as u32,
                rewin.1,
                rewin.2,
            ],
        );
    }
}

/// `%SUMS <rd> <cons> <ms per step tag> ...` (raw record; host text `SUMS <ms per step tag> | rd <ms> cons <ms>`):
/// `sum_us` in us (sent in ms), `rd` / `cons` already in ms; each one word, capped at u32::MAX
/// (49 days).
pub fn sums(sum_us: &[u64], rd_ms: u64, cons_ms: u64) -> impl ReplyText + '_ {
    rec("SUMS", move |r| {
        let mut word = |ms: u64| r.w(ms.min(u64::from(u32::MAX)) as u32);
        word(rd_ms);
        word(cons_ms);
        sum_us.iter().for_each(|us| word(us / 1000));
    })
}

/// `%STAGES <us> <n> ...` (raw record; host text `STAGES <name> <us>/<n> ...`, names in the host decoder
/// `STAGE_NAMES`): per main-loop pass stage (app::diag::Stage order) the summed us + calls since LOOP CLEAR.
pub fn stages(us_n: &[(u32, u32)]) -> impl ReplyText + '_ {
    rec("STAGES", move |r| {
        for &(us, n) in us_n {
            r.ws(&[us, n]);
        }
    })
}

/// `%SWEEP <maxsw> <slowest> <band> <band us> <text us> <calls> <glyphs> <deferred> <full> <wall>` (raw record; host text
/// `SWEEP maxsw <us> slowest <us> band <index> <us> text <us> calls <n> glyphs <n> deferred <n> full <n> wall <us>`)
/// (band = the slowest band since LOOP CLEAR; text = what `Frame::text` spent in that band;
/// deferred = the total of passes that waited with a band pending, over all bands and sweeps (the fw cap
/// of 8 passes in a row is per band, so a 30-band sweep adds up to 240), full = sweeps completed with all 30 bands, wall =
/// first pending pass to the end of the last such sweep, all since LOOP CLEAR: the passes' sweep time cannot show a band
/// that waited). `deferred_full_wall` = (deferred, full, wall us).
pub fn sweep(
    maxsw_us: u32,
    slowest_us: u32,
    band: u8,
    band_us: u32,
    text: (u32, u32, u32),
    deferred_full_wall: (u32, u32, u32),
) -> impl ReplyText {
    move |out: &mut Line| {
        put_words(
            out,
            "SWEEP",
            &words![
                maxsw_us,
                slowest_us,
                band,
                band_us,
                text.0,
                text.1,
                text.2,
                deferred_full_wall.0,
                deferred_full_wall.1,
                deferred_full_wall.2,
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::loop_stat::BINS;
    use crate::reply::text;
    use fpgamap::events::BY_NONE;
    use scope_core::readout::Holder;

    /// Every count beyond its print limit.
    const FULL: EventCounts = EventCounts {
        fifo_underrun: u32::MAX,
        stream_overrun: u32::MAX,
        record_done: 0,
        underrun_by: [u32::MAX; BY_SLOTS],
    };

    /// `m` passes, all in the bin `bin` (the last one is open: no p99 bound).
    fn passes(m: u32, bin: usize) -> LoopStat {
        let mut s =
            LoopStat { count: m, max_us: m, exempt: m, exempt_max_us: m, ..LoopStat::new() };
        s.bins[bin] = m;
        s
    }

    fn status(m: u32, passes: &LoopStat) -> LoopStatus<'_> {
        LoopStatus {
            passes,
            stack_free: 65_280,
            stack_total: 65_280,
            sweep_us: m,
            sweep_passes: m,
            sweep_bands: m,
            sweep_max_band_us: m,
            push_errors: m,
            last_push_error: "timeout",
            sh_max_us: m,
            sh_max_tag: 255,
            max_pass_sh_us: m,
            ep0_zlp: m,
            ep0_setup: m,
            ep0_out: m,
            events: &FULL,
        }
    }

    #[test]
    fn shown_counts_stop_at_five_digits() {
        let c = EventCounts { fifo_underrun: 7, stream_overrun: u32::MAX, ..EventCounts::new() };
        assert_eq!(shown(&c), (7, 99_999));
    }

    #[test]
    fn by_counts_stop_at_two_digits() {
        let mut c = EventCounts::new();
        c.underrun_by[Holder::Shot as usize] = u32::MAX;
        assert_eq!(underrun_by_shown(&c)[Holder::Shot as usize], BY_SHOWN_MAX);
    }

    /// A status with a different value in every field, so that two swapped fields show.
    fn distinct_status<'a>(passes: &'a LoopStat, events: &'a EventCounts) -> LoopStatus<'a> {
        LoopStatus {
            passes,
            stack_free: 0xfe00,
            stack_total: 0xff00,
            sweep_us: 0x41,
            sweep_passes: 0x42,
            sweep_bands: 0x43,
            sweep_max_band_us: 0x44,
            push_errors: 0x45,
            last_push_error: "bus",
            sh_max_us: 0x46,
            sh_max_tag: 0x47,
            max_pass_sh_us: 0x48,
            ep0_zlp: 0x49,
            ep0_setup: 0x4a,
            ep0_out: 0x4b,
            events,
        }
    }

    // The host text of each record below: the host decoder's selftest (same raw literals).
    #[test]
    fn loop_status_record_and_worst_case() {
        let mut open = LoopStat {
            count: 0x30,
            max_us: 0x31,
            exempt: 0x32,
            exempt_max_us: 0x33,
            ..LoopStat::new()
        };
        open.bins[0] = 2;
        open.bins[BINS - 1] = 0x2e; // over5ms 0x2e, no p99 bound
        let counts = EventCounts { fifo_underrun: 3, stream_overrun: 5, ..EventCounts::new() };
        let v = distinct_status(&open, &counts);
        assert_eq!(
            text(loop_status(&v)),
            "%LOOP bus 0 30 0 31 32 33 fe00 ff00 41 42 43 44 45 46 47 48 49 4a 4b 2e 3 5 \
             0 0 0 0 0 0 0 0 0\r\n"
        );
        let mut held = counts;
        held.underrun_by[2] = 2;
        held.underrun_by[5] = 4;
        held.underrun_by[BY_NONE] = 1;
        let mut bounded = open;
        bounded.bins[BINS - 1] = 0;
        bounded.bins[BINS - 2] = 0x2e; // p99 bound 100 000 us
        let v = distinct_status(&bounded, &held);
        assert_eq!(
            text(loop_status(&v)),
            "%LOOP bus 1 30 186a0 31 32 33 fe00 ff00 41 42 43 44 45 46 47 48 49 4a 4b 2e 3 5 \
             0 0 2 0 0 4 0 0 1\r\n"
        );
        // every field at its widest (0x8000_0000 = "-80000000") fits LINE_CAP: the `ev` tail is
        // not cut
        text(loop_status(&status(0x8000_0000, &passes(0x8000_0000, BINS - 2))));
    }

    #[test]
    fn number_lists() {
        assert_eq!(text(numbers("STEPS", &[1u32, 22, 333])), "%STEPS 1 16 14d\r\n");
        assert_eq!(text(numbers("BINS", &[0u32; 12])), "%BINS 0 0 0 0 0 0 0 0 0 0 0 0\r\n");
        text(numbers("STEPS", &[0x7fff_ffffu32; 20]));
        text(numbers("NS", &[0x7fff_ffffu32; 20]));
        text(numbers("BINS", &[0x7fff_ffffu32; 12]));
        assert_eq!(text(numbers("BANDS", &[0u16, 7, 65535])), "%BANDS 0 7 ffff\r\n");
        text(numbers("BANDS", &[u16::MAX; 30]));
    }

    #[test]
    fn events_rec_record() {
        assert_eq!(text(events_rec(0)), "%EV 0\r\n");
        assert_eq!(text(events_rec(u32::MAX)), "%EV -1\r\n");
    }

    #[test]
    fn sweep_record() {
        assert_eq!(
            text(sweep(4512, 6001, 7, 3900, (1200, 14, 96), (2, 5, 61_500))),
            "%SWEEP 11a0 1771 7 f3c 4b0 e 60 2 5 f03c\r\n"
        );
        text(sweep(
            0x7fff_ffff,
            0x7fff_ffff,
            u8::MAX,
            0x7fff_ffff,
            (0x7fff_ffff, 0x7fff_ffff, 0x7fff_ffff),
            (0x7fff_ffff, 0x7fff_ffff, 0x7fff_ffff),
        ));
    }

    #[test]
    fn ready_record() {
        assert_eq!(
            text(ready((1_200_000, 300, 7900), (0, 0, 0))),
            "%READY 124f80 0 12c 1edc 0 0 0 0\r\n"
        );
        assert_eq!(
            text(ready((u64::MAX, u32::MAX, u32::MAX), (1 << 32, 1, 2))),
            "%READY -1 -1 -1 -1 0 1 1 2\r\n"
        );
    }

    #[test]
    fn sums_record() {
        assert_eq!(text(sums(&[1500, 999, 2_000_000], 12, 34)), "%SUMS c 22 1 0 7d0\r\n");
        assert_eq!(text(sums(&[u64::MAX], u64::MAX, 1 << 32)), "%SUMS -1 -1 -1\r\n");
        text(sums(&[0x7fff_ffff * 1000; 20], 0x7fff_ffff, 0x7fff_ffff)); // the longest record fits
    }

    #[test]
    fn stages_record() {
        assert_eq!(
            text(stages(&[(12, 3), (0, 0), (4096, u32::MAX)])),
            "%STAGES c 3 0 0 1000 -1\r\n"
        );
        // worst case: 14 stages x 2 words of 9 chars (-80000000) = 289 B, inside the 320-byte line
        let t = text(stages(&[(0x8000_0000, 0x8000_0000); 14]));
        assert_eq!(t.len(), 7 + 14 * 2 * 10 + 2);
        assert!(t.len() <= 320);
    }
}
