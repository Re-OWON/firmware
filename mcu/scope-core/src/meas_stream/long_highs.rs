//! The high and low parts between the edges of a record, counted once per edge: which high parts are
//! long, and whether the parts change smoothly. `LongHighs::judge_edges` (`cold`) judges them.

/// The high parts longer than 1 / `NOISE_WIDTH` of the longest one so far, and the times of their
/// rising edges. Noise larger than hyst crosses mid several times at a slow edge: the parts between
/// these crossings are short, the one of each cycle is long.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct LongHighs {
    pub(super) longest: i32,
    pub(super) count: u32,
    pub(super) first: i32,
    pub(super) last: i32,
    /// Sum of the squares of the times between these edges.
    pub(super) squares: u64,
    /// The high time of the record up to `first` and up to `last`, short parts included.
    pub(super) high_to_first: i32,
    pub(super) high_to_last: i32,
    /// The shortest low [0] and high [1] part of the record (1/256 steps).
    pub(super) shortest: [i32; 2],
    /// The part before the last edge, and the jumps from one part to the next (`LongHighs::follow`).
    pub(super) part: i32,
    pub(super) jumps: u32,
}

/// See `LongHighs`. With 4 a noisy square of a few codes loses right periods: single samples that
/// noise takes to the other side split its high parts into halves and quarters.
const NOISE_WIDTH: i32 = 6;

/// The square of a time in a record (< 2^24): the squares of all times between its edges add up to
/// less than 2^48.
#[inline(always)]
pub(super) fn square(t: i32) -> u64 {
    (i64::from(t) * i64::from(t)) as u64
}

impl LongHighs {
    /// The part of `width` follows `part`: a jump when one is more than 15 / 8 of the other. The
    /// first part of a record is one. The products stay below 2^24 x 15: they fit i32.
    /// Derived: a missed cycle takes the time of three parts, so one part is 3 times its neighbours
    /// or two are twice as long; 15 / 8 leaves room for the error of the edges. The parts of a sine
    /// whose frequency varies by up to 80 % of its mean over 30 cycles stay below that.
    #[inline(always)]
    pub(super) fn follow(&mut self, width: i32) {
        let (a, b) = (width.min(self.part), width.max(self.part));
        self.jumps += u32::from(b * 8 > a * 15);
        self.part = width;
    }

    /// The high part of `width` that begins at `rise`, after the time `high` of all high parts
    /// before it (1/256 steps); once per falling edge.
    #[inline(always)]
    pub(super) fn add(&mut self, rise: i32, width: i32, high: i32) {
        // 0 with a part so long that all before it were short ones: it counts itself, below
        let count = if width > self.longest * NOISE_WIDTH { 0 } else { self.count };
        self.longest = self.longest.max(width);
        self.shortest[1] = self.shortest[1].min(width);
        if width * NOISE_WIDTH > self.longest {
            if count == 0 {
                self.first = rise;
                self.high_to_first = high;
                self.squares = 0;
            } else {
                self.squares += square(rise - self.last);
            }
            self.last = rise;
            self.high_to_last = high;
            self.count = count + 1;
        }
    }
}
