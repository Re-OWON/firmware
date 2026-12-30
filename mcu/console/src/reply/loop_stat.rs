//! The replies of the `LoopCmd` commands (the list is the enum `LoopCmd`, `command.rs`): raw
//! records (reply::raw; the host text in the host decoder, pinned by its selftest).
use super::raw::{rec, words};
use crate::ReplyText;
use crate::loop_stat::LoopStat;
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

/// The underrun sightings per read-out holder as `LOOP?` prints them (slots of `events::BY_NAMES`),
/// each at most `BY_SHOWN_MAX`.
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
    /// `none` / `length` / `alignment` / `bus` / `timeout`.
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
/// last <none|length|alignment|bus|timeout> shmax .. tag .. maxsh .. ep0 zlp .. setup .. out ..
/// over5ms .. ev u/o by <holder>:<n> ..|by -`.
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
        // every field at its widest (0x8000_0000 = "-80000000") fits LINE_CAP: the `ev` tail is not
        // cut
        text(loop_status(&status(0x8000_0000, &passes(0x8000_0000, BINS - 2))));
    }
}
