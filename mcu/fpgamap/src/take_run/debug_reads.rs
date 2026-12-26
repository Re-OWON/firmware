//! What only the console's debug commands read from the take runs (feature `debug-cmds`): the
//! RAW FFT input record (SHADOW FFT .. RAW, SHADOWR?), the extents of the last compare and the REF
//! words in the free arena (SHADOW?, SHADOWC?), and whether a console run's result is still the
//! shown one.

use super::arena::{Plain, view, view_mut};
use super::*;

/// The composite extents of the last SHADOW? compare (fpgamap::glass::trace_compare `seen`), 2
/// lanes x 300 columns = 1200 B; diagnosis only (SHADOWC?). Kept in the arena right after the REF
/// words (`ref_and_seen`), not in TakeRunBufs: valid while the arena stays free; every owner of the
/// arena begins at a `start`, which drops them.
pub type SeenSpans = [[Span; SPAN_COLS]; 2];

/// First arena code (i16) of `SeenSpans`: after the REF words.
const SEEN_AT: usize = size_of::<RefWords>() / size_of::<i16>();

/// `arena` as the REF words while `owner` (the arena's owner now) lends it
/// (scope_core::take::Owner::ref_borrow).
fn ref_words(
    arena: &mut Arena,
    owner: scope_core::take::Owner,
) -> Result<&mut RefWords, &'static str> {
    ref_and_seen(arena, owner).map(|(words, _)| words)
}

// SAFETY: arrays of u16: any bits are valid, no padding.
unsafe impl Plain for RefWords {}
// SAFETY: a Span is two i8: any bits are valid, no padding.
unsafe impl Plain for SeenSpans {}

/// `arena` as the REF words (bytes 0..2400) and the compare extents (2400..3600) while `owner`
/// lends it (scope_core::take::Owner::ref_borrow): while it is free no run and no FFT state reads
/// or writes it.
fn ref_and_seen(
    arena: &mut Arena,
    owner: scope_core::take::Owner,
) -> Result<(&mut RefWords, &mut SeenSpans), &'static str> {
    owner.ref_borrow()?;
    let (words, seen) = arena.as_flattened_mut().split_at_mut(SEEN_AT);
    Ok((view_mut(words), view_mut(seen)))
}

/// RAW run: the codes of read 0 into the arena as the FFT input record for `raw_page` (8K: arena
/// point n / 2, part n % 2 = code n, as `Run::load`; 16K: code n = byte n, 16384 = ARENA_BYTES, the
/// pops of reads 1-3 are not stored).
#[inline(never)] // cold (test rows): mcu/README.md, flash placement
pub(super) fn raw_store(
    size: FftSize,
    first: usize,
    pops: &[u16],
    arena: &mut [[i16; 2]; ARENA_POINTS],
) {
    let bytes = arena.as_flattened_mut();
    for (i, &v) in pops.iter().enumerate() {
        let n = first + i;
        let code = scope_core::meas_stream::code(v);
        match size {
            FftSize::K8 => bytes[n] = i16::from(code),
            FftSize::K16 => {
                let w = &mut bytes[n / 2];
                *w = (*w as u16 & !(0xFF << (8 * (n % 2)))) as i16
                    | (i16::from(code as u8) << (8 * (n % 2)));
            }
        }
    }
}

/// What a SHADOW? compare works on (`TakeRunner::compare_bufs`): disjoint borrows of one
/// TakeRunner.
pub struct CompareBufs<'s> {
    /// The own spans of the finished run.
    pub own: &'s [[Span; SPAN_COLS]; 2],
    /// The arena as the REF words (as `TakeRunner::ref_arena`) and the extents the compare fills;
    /// Err names the owner of an arena that is not free.
    pub arena: Result<(&'s mut RefWords, &'s mut SeenSpans), &'static str>,
    /// The shown span lane 2 for the composed count (`TraceCompare::with_lane2`): Some only while
    /// the whole last upload is held (`shown_lane2_valid`).
    pub lane2: Option<&'s [Span; SPAN_COLS]>,
}

impl TakeRunner<'_> {
    /// The ended run's result still belongs to the shown record: its spans are `current`, or it
    /// failed / waited (no record generation kept) while the record stays held (`held`, read only
    /// then). False while a run is in flight or none ended. The fw take loop keeps a console
    /// SHADOW run's result while this holds (app take_loop LoopRunner::console).
    pub fn result_current(
        &self,
        setup: Option<&Setup>,
        rec: RecordView,
        held: impl FnOnce() -> bool,
    ) -> bool {
        match self.outcome {
            Outcome::Spans { .. } => self.current(setup, rec).is_some(),
            Outcome::Failed(_) | Outcome::Waiting => !self.active() && held(),
            Outcome::Idle | Outcome::Running => false,
        }
    }

    /// The buffers of the SHADOW? compare of record `gen`. While the arena is free the extents are
    /// marked as that generation's (`start` invalidates them); while it is owned no extents are
    /// kept (SHADOWC? answers '-').
    #[inline(never)] // never a part of a hot caller
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn compare_bufs(&mut self, gen: u32) -> CompareBufs<'_> {
        let owner = self.res.arena_owner(self.active());
        self.res.seen_gen = owner.ref_borrow().ok().map(|()| gen);
        let lane2 = self.bufs.frame.shown_lane2_valid().then(|| self.bufs.frame.shown_lane2());
        CompareBufs {
            own: self.bufs.frame.cur(),
            arena: ref_and_seen(&mut *self.arena, owner),
            lane2,
        }
    }

    /// The extents of the last compare when it belongs to record `gen` and the arena is still free
    /// (its owners begin at a `start`, which drops them; the free check guards the arena bytes all
    /// the same).
    pub fn seen(&self, gen: u32) -> Option<&SeenSpans> {
        let free = self.res.arena_owner(self.active()).ref_borrow().is_ok();
        (free && self.res.seen_gen == Some(gen))
            .then(|| view(&self.arena.as_flattened()[SEEN_AT..]))
    }

    /// FFT input codes 128p..128p+127 of the last finished RAW run (8K: arena point n/2, part n%2 =
    /// code n, p < 64; 16K: arena byte n, p < 128; `raw_store`), 0 after a short record; None = no
    /// finished RAW run (main loop only).
    #[inline(never)] // cold, as raw_store
    pub fn raw_page(&self, p: usize) -> Option<[i8; 128]> {
        if self.res.arena_owner(self.active()) != scope_core::take::Owner::RawFft {
            return None;
        }
        // the RAW result owns the arena until the next `start` (checked above)
        let f = self.res.fft.as_ref()?;
        if !(f.done && p < f.asked.take.size.n() as usize / 128) {
            return None;
        }
        let samples = f.asked.take.size.samples_of(f.setup.depth.samples()).map_or(0, usize::from);
        let arena = &*self.arena;
        Some(core::array::from_fn(|i| {
            let n = p * 128 + i;
            if n >= samples {
                return 0;
            }
            match f.asked.take.size {
                FftSize::K8 => arena[n / 2][n % 2] as i8,
                FftSize::K16 => (arena[n / 4][n / 2 % 2] >> (8 * (n % 2))) as i8,
            }
        }))
    }
    /// REF: the arena as the 4 REF slots x 300 words (fw ref_io::ref_words_into_arena, 2400 of
    /// 16384 B), for a SHADOW? compare. Only while the arena is free
    /// (scope_core::take::arena_owner); a non-RAW finished FFT keeps its spectrum in its Run, not
    /// the arena. The borrow holds `self`: no run starts while it lives (the next run overwrites
    /// the words; no REF copy kept).
    pub fn ref_arena(&mut self) -> Result<&mut RefWords, &'static str> {
        let owner = self.res.arena_owner(self.active());
        ref_words(&mut *self.arena, owner)
    }
}
