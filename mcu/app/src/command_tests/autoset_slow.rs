//! AUTO on a signal of 2 Hz: `App` and `CounterHold` read a model of the FPGA stats block
//! (docs/developer/37-stats.md), in every phase of the signal and of its level blocks.
use super::*;
use crate::autoset::{Look, Next};
use crate::readout_view::CounterHold;
use scope_core::autoset::{DEADLINE_MS, Found};
use scope_core::channel::ChannelId;
use scope_core::fe::{Channel, PX_PER_DIV, vdiv_uv};
use scope_core::measure::{Extremes, StatsRaw};
use scope_core::timebase::Tb;

/// The model runs in steps of 2^16 clocks, 64 to a tick of the block.
const STEP_CLOCKS: u64 = 1 << 16;
const STEP_MS: f64 = 65_536.0 / 125_000.0;
const TICK: u32 = 64;
const LEVEL_BLOCK: u32 = 8 * TICK;
const SPAN: u32 = 16 * TICK;
/// The key comes this long after the start of the model (ms, without the phase of the block).
const BEFORE_MS: u32 = 3300;

/// One channel of the stats block.
#[derive(Default)]
struct Block {
    max: i32,
    min: i32,
    /// Upper and lower edge level; None = the block before was less than 16 codes tall.
    levels: Option<(i32, i32)>,
    high: bool,
    event_in_span: bool,
    /// The step of the first event of the running count.
    first: Option<u32>,
    events: u32,
    last_ticks: u32,
    read: StatsRaw,
    latches: u8,
}

impl Block {
    fn step(&mut self, n: u32, code: i32) {
        let was_high = self.high;
        self.high = match self.levels {
            None => true,
            Some((hi, lo)) => code > hi || (self.high && code >= lo),
        };
        let event = self.levels.is_some() && self.high && !was_high;
        self.event_in_span |= event;
        let ticks = self.first.map_or(0, |first| n - first);
        match self.first {
            None if event => self.first = Some(n),
            Some(_) if event && ticks <= SPAN => {
                self.events += 1;
                self.last_ticks = ticks * STEP_CLOCKS as u32;
            }
            _ => {}
        }
        (self.max, self.min) = (self.max.max(code), self.min.min(code));
        let end = n + 1;
        if end.is_multiple_of(2 * TICK) {
            let empty_span = end.is_multiple_of(SPAN) && !self.event_in_span;
            if self.events > 0 || ticks >= SPAN || empty_span {
                (self.read.events, self.read.ticks) = (self.events, self.last_ticks);
                self.latches = (self.latches + 1) % 16;
                (self.first, self.events, self.last_ticks) = (None, 0, 0);
            }
            self.event_in_span &= !end.is_multiple_of(SPAN);
        }
        if end.is_multiple_of(LEVEL_BLOCK) {
            let (tall, mid) = (self.max - self.min, (self.max + self.min) >> 1);
            self.levels = (tall >= 16).then_some((mid + (tall >> 2), mid - (tall >> 2)));
            let [min, max] = [self.min, self.max].map(|c| c as i8);
            self.read.extremes = Some(Extremes { min, max });
            (self.max, self.min) = (-128, 127);
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Case {
    square: bool,
    /// V/div of both channels before the key.
    range: u8,
    /// Of the signal, and of the level block, at the key.
    phase: f64,
    block: f64,
}

/// 2 Vpp, 2 Hz at `ch`, codes; `off` = what the position is still away from its place.
fn code(case: Case, ch: &Channel, off: f64, ms: f64, n: u32) -> i32 {
    let at = (ms * 0.002 + case.phase).rem_euclid(1.0);
    let sine = (at * core::f64::consts::TAU).sin();
    let wave = if case.square { if at < 0.5 { 1.0 } else { -1.0 } } else { sine };
    let px = wave * 1e6 * f64::from(PX_PER_DIV) / f64::from(vdiv_uv(ch.range));
    let noise = [0, 1, -1, 1, 0, -1][n as usize % 6];
    ((px + f64::from(ch.pos) + off).round() as i32 + noise).clamp(-120, 119)
}

/// The last look of a first press and the timebase it leaves.
fn press(case: Case) -> (Look, Tb) {
    let mut u = Unit::boot();
    for ch in &mut u.app.user.ch {
        (ch.range, ch.pos, ch.on) = (case.range, 0, true);
    }
    let mut hold = CounterHold::NEW;
    let mut blocks = [Block::default(), Block::default()];
    let key_step = (f64::from(BEFORE_MS) / STEP_MS + case.block * f64::from(SPAN)) as u32;
    let (mut setup, mut moved_ms, mut off) = (*u.app.user, 0.0, [0.0; 2]);
    let (mut pass_ms, mut read_ms, mut begun) = (0.0, 0.0, false);
    hold.track(&setup, &u.app.settings, 0);
    for n in 0.. {
        // the time from the key on; the ms of the firmware are 10 s ahead
        let ms = (f64::from(n) - f64::from(key_step)) * STEP_MS;
        for (c, block) in blocks.iter_mut().enumerate() {
            // the offset path settles to 89 % in 0.2 s
            let off = off[c] * (-(ms - moved_ms) / 90.0).exp();
            block.step(n, code(case, &setup.ch[c], off, ms, n));
        }
        if ms < pass_ms {
            continue;
        }
        pass_ms = ms + 5.0;
        let now = 10_000 + ms as u32;
        if !begun {
            begun = true;
            assert_eq!(u.app.apply(Command::Autoset { ms: now }, &mut u.engine), Ok(true));
        }
        hold.track(&setup, &u.app.settings, now);
        if ms >= read_ms {
            read_ms = ms + 100.0;
            for ch in ChannelId::BOTH {
                let block = &blocks[ch.index()];
                hold.filter(ch, block.read, Some(block.latches), now);
            }
            if !ChannelId::BOTH.iter().any(|c| hold.held(*c)) {
                u.app.autoset_stats(hold.last());
            }
        }
        let (last, changed_ms) = (hold.last(), hold.changed_ms());
        let look = u.app.autoset_step(&mut u.engine, &mut u.note, last, changed_ms, now);
        let next = u.app.acq_setup.unwrap();
        if next.ch != setup.ch {
            off = [0, 1].map(|c| f64::from(setup.ch[c].pos - next.ch[c].pos));
            moved_ms = ms;
        }
        setup = next;
        if let Some(look) = look.filter(|l| l.next != Next::Look) {
            return (look, setup.tb);
        }
    }
    unreachable!()
}

/// Fault: AUTO on 2 Hz ends without its frequency, or with one of a false edge of the range change,
/// in some phases of the signal: a rolling trace without a trigger, or a timebase that shows a part
/// of a period.
#[test]
fn auto_finds_two_hertz_in_every_phase_from_near_and_far_ranges() {
    let mut wrong = std::vec::Vec::new();
    for square in [true, false] {
        for range in [4, 10, 13] {
            let (mut bad, mut longest_ms) = (0, 0);
            for i in 0..200 {
                let (phase, block) = (f64::from(i % 20) / 20.0, f64::from(i) / 200.0);
                let (look, tb) = press(Case { square, range, phase, block });
                let hz = look.seen[0].and_then(|s| s.milli_hz).unwrap_or(0);
                let right = look.next == Next::End(Found::Signal)
                    && tb == Tb::Ms100
                    && (1760..=2240).contains(&hz)
                    && look.elapsed_ms <= DEADLINE_MS;
                bad += u32::from(!right);
                longest_ms = longest_ms.max(look.elapsed_ms);
            }
            std::println!(
                "square {square} from range {range}: {bad} of 200 wrong, {longest_ms} ms"
            );
            if bad != 0 {
                wrong.push((square, range, bad));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}
