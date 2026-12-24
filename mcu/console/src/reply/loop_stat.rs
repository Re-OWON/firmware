//! `LOOP?`, `LOOP STEPS?` / `NS?` / `SUMS?` / `BINS?` / `SWEEP?` / `READY?` / `EV?` replies: raw
//! records (reply::raw; the host text in the host decoder, pinned by its selftest).
use super::raw::{Rec, put_words, rec};
use crate::loop_stat::LoopStat;
use crate::{Line, ReplyText};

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
    /// FPGA events register error bits shown (`Events::shown`): fifo underrun / stream overrun.
    pub ev: (u32, u32),
    /// The fifo underrun sightings by read-out holder (`Events::underrun_by_shown`, names `events::BY_NAMES`).
    pub ev_by: [u32; fpgamap::events::BY_SLOTS],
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
    rec("LOOP", move |r| {
        r.tok(v.last_push_error);
        r.ws(&[
            u32::from(p99_us.is_some()),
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
            u32::from(v.sh_max_tag),
            v.max_pass_sh_us,
            v.ep0_zlp,
            v.ep0_setup,
            v.ep0_out,
            p.over5ms(),
            v.ev.0,
            v.ev.1,
        ]);
        r.ws(&v.ev_by);
    })
}

/// `%<label> <n> ...` (raw record; host text `STEPS <us per step tag>` / `NS <passes per tag>` /
/// `BINS <passes per bin>` / `BANDS <us per band>`).
#[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
pub fn numbers<'a, T: Copy + Into<u32>>(label: &'a str, values: &'a [T]) -> impl ReplyText + 'a {
    rec(label, move |r| words_of(r, &mut values.iter().map(|&n| n.into())))
}

/// The one copy of the word loop of `numbers`, whatever the element type.
#[cfg_attr(target_os = "none", optimize(size))]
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

/// `%SUMS <rd lo> <hi> <cons lo> <hi> <ms per step tag> ...` (raw record; host text `SUMS <ms per step tag> | rd <ms> cons <ms>`):
/// `sum_us` in us (sent in ms, capped at u32::MAX), `rd` / `cons` already in ms.
pub fn sums(sum_us: &[u64], rd_ms: u64, cons_ms: u64) -> impl ReplyText + '_ {
    rec("SUMS", move |r| {
        r.ws(&[rd_ms as u32, (rd_ms >> 32) as u32, cons_ms as u32, (cons_ms >> 32) as u32]);
        for us in sum_us {
            r.w((us / 1000).min(u64::from(u32::MAX)) as u32);
        }
    })
}

/// `%STAGES <us> <n> ...` (raw record; host text `STAGES <name> <us>/<n> ...`, names in the host decoder
/// `STAGE_NAMES`): per main-loop pass stage (app::diag::Stage order) the summed us + calls since LOOP CLEAR.
#[cfg_attr(target_os = "none", optimize(size))]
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
            &[
                maxsw_us,
                slowest_us,
                u32::from(band),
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
            ev: (fpgamap::events::SHOWN_MAX, fpgamap::events::SHOWN_MAX),
            ev_by: [fpgamap::events::BY_SHOWN_MAX; fpgamap::events::BY_SLOTS],
        }
    }

    // The host text of each record below: the host decoder's selftest (same raw literals).
    #[test]
    fn loop_status_record_and_worst_case() {
        let open = passes(7, BINS - 1);
        let mut v = status(7, &open);
        v.last_push_error = "none";
        v.ev = (0, 1);
        v.ev_by = [0; fpgamap::events::BY_SLOTS];
        assert_eq!(
            text(loop_status(&v)),
            "%LOOP none 0 7 0 7 7 7 ff00 ff00 7 7 7 7 7 7 ff 7 7 7 7 7 0 1 0 0 0 0 0 0 0 0 0\r\n"
        );
        v.ev_by[2] = 2;
        v.ev_by[fpgamap::events::BY_NONE] = 1;
        let bounded = passes(7, BINS - 2); // p99 bound 100 000 us
        v.passes = &bounded;
        assert_eq!(
            text(loop_status(&v)),
            "%LOOP none 1 7 186a0 7 7 7 ff00 ff00 7 7 7 7 7 7 ff 7 7 7 7 7 0 1 0 0 2 0 0 0 0 0 1\r\n"
        );
        // every field at its widest fits LINE_CAP (the `ev` tail is not cut)
        text(loop_status(&status(0x7fff_ffff, &passes(0x7fff_ffff, BINS - 2))));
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
        assert_eq!(text(sums(&[1500, 999, 2_000_000], 12, 34)), "%SUMS c 0 22 0 1 0 7d0\r\n");
        text(sums(&[0x7fff_ffff * 1000; 20], 0x7fff_ffff_7fff_ffff, 0x7fff_ffff_7fff_ffff));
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
