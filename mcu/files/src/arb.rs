//! The arbitrary-wave file reader (ARB1.CSV..ARB8.CSV in the drive's root) and its table load, a
//! polled job like `log::LogWriter`: each `ArbLoad::poll` reads at most one cluster through
//! `Lend::lend`. No table in RAM: pass 1 counts the values N and finds min / max, pass 2 reads the
//! file again and feeds the virtual table samples in order to `fpgamap::gen::Upload` (9-sample
//! window). Integer arithmetic only. The text rules (number forms, separators, decimal comma, byte
//! order mark, 2..=65536 values) and the mapping to table codes are in README.md, section "arb".
use crate::arb_text::{Dec, Line, Parser, code, scaling};
use crate::{FileName, FileResult, Lend, LendDeadline, NotLent};
use fat::{Entry, Sector, Volume};
use fpgamap::Bus;
use fpgamap::gen::{Applied, TableFeed, Upload};
use scope_core::gen::{Gen, GenCal, GenRegs, TABLE_LEN, TablePreview};

/// Most values a file may hold.
pub const MAX_VALUES: u32 = 65_536;
/// Fewest values.
pub const MIN_VALUES: u32 = 2;

/// The file of slot 1..8.
pub fn file_name(slot: u8) -> FileName {
    FileName::Arb(slot.saturating_sub(1))
}

/// The lowest and the highest value.
#[derive(Clone, Copy, Debug)]
struct Range {
    min: Dec,
    max: Dec,
}

impl Range {
    const ZERO: Range = Range { min: Dec::ZERO, max: Dec::ZERO };

    fn add(&mut self, v: Dec, first: bool) {
        if first || v.less(&self.min) {
            self.min = v;
        }
        if first || self.max.less(&v) {
            self.max = v;
        }
    }
}

/// The value count and range of a whole text (pass 1).
#[derive(Clone, Copy, Debug)]
struct Count {
    n: u32,
    range: Range,
}

impl Count {
    const ZERO: Count = Count { n: 0, range: Range::ZERO };

    fn add(&mut self, v: Dec) {
        self.range.add(v, self.n == 0);
        self.n = self.n.saturating_add(1);
    }

    /// The scaling of a usable file: MIN_VALUES..=MAX_VALUES values, min < max.
    fn scaling(&self) -> Option<(i32, i64, i64)> {
        if !(MIN_VALUES..=MAX_VALUES).contains(&self.n) {
            return None;
        }
        scaling(&self.range.min, &self.range.max)
    }
}

/// What the `,` is in the value lines so far (pass 1).
#[derive(Clone, Copy, Debug)]
enum Comma {
    /// No value line yet.
    Unseen,
    /// Every line is `<integer>,<digits>` and the integers rise by 1: an index column.
    Index,
    /// A decimal point fits every line (`Line::decimal`), and they are no index column.
    Decimal,
    /// It does not fit one of the lines: a separator.
    Separator,
}

/// Pass 1 beside `Count`: finds a file with decimal commas and the range of its values.
#[derive(Clone, Copy, Debug)]
struct Commas {
    /// Of the values read with a decimal comma.
    range: Range,
    /// The integer that continues an index column.
    next: i32,
    comma: Comma,
}

impl Commas {
    const NEW: Commas = Commas { range: Range::ZERO, next: 0, comma: Comma::Unseen };

    fn add(&mut self, line: &Line) {
        let Some(v) = line.decimal else {
            self.comma = Comma::Separator;
            return;
        };
        let first = matches!(self.comma, Comma::Unseen);
        self.comma = match (self.comma, line.index) {
            (Comma::Separator, _) => return,
            (Comma::Unseen, Some(_)) => Comma::Index,
            (Comma::Index, Some(index)) if index == self.next => Comma::Index,
            (Comma::Unseen | Comma::Index | Comma::Decimal, _) => Comma::Decimal,
        };
        self.next = line.index.map_or(0, |index| index + 1);
        self.range.add(v, first);
    }

    /// The end of pass 1: `count` gets the range of the reading that counts; the parser of pass 2.
    fn settle(&self, count: &mut Count, parser: &Parser) -> Parser {
        let decimal = matches!(self.comma, Comma::Decimal) && !parser.has_semicolon();
        if decimal {
            count.range = self.range;
        }
        Parser::with_decimal_comma(decimal)
    }
}

/// The table writes of pass 2 and of a render: value index j of N, next virtual sample i.
#[derive(Clone, Copy)]
struct Feed {
    j: u32,
    i: u16,
    upload: Upload,
}

impl Feed {
    const fn new() -> Feed {
        Feed { j: 0, i: 0, upload: Upload::new() }
    }

    /// Value `v` (the next one) to the sink: every virtual sample i with floor(i x N / TABLE_LEN) =
    /// j. False when all N values are in (a value beyond the count: Bad file).
    fn value(
        &mut self,
        count: &Count,
        scale: (i32, i64, i64),
        v: &Dec,
        sink: &mut impl FnMut(&mut Upload, usize, u16),
    ) -> bool {
        if self.j >= count.n {
            return false;
        }
        let mut c = None;
        while usize::from(self.i) < TABLE_LEN
            && u32::from(self.i) * count.n / TABLE_LEN as u32 == self.j
        {
            let c = *c.get_or_insert_with(|| code(v, scale));
            sink(&mut self.upload, usize::from(self.i), c);
            self.i += 1;
        }
        self.j += 1;
        true
    }

    fn complete(&self, count: &Count) -> bool {
        self.j == count.n && usize::from(self.i) == TABLE_LEN
    }
}

/// The virtual table samples of a whole text in memory, in order (host tests, the oracle
/// comparison); Err = Bad file.
#[cfg(test)]
pub fn samples_of(text: &[u8], mut sink: impl FnMut(usize, u16)) -> Result<(), FileResult> {
    let (mut parser, mut count, mut commas) = (Parser::new(), Count::ZERO, Commas::NEW);
    parser.run(text, true, |line| {
        count.add(line.value);
        commas.add(&line);
        true
    });
    parser = commas.settle(&mut count, &parser);
    let scale = count.scaling().ok_or(FileResult::BadFile)?;
    let mut feed = Feed::new();
    let mut sink = |_: &mut Upload, i, c| sink(i, c);
    let fed = parser.run(text, true, |line| feed.value(&count, scale, &line.value, &mut sink));
    if fed && feed.complete(&count) { Ok(()) } else { Err(FileResult::BadFile) }
}

/// `ArbLoad::start`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Start {
    /// The load runs. The generator plays on while the values are counted; its output is off from
    /// the first table write to the end.
    Started,
    /// A load already runs: nothing changed.
    Busy,
    /// No ARB<n>.CSV (or no drive): nothing happens, no note.
    Missing,
    /// The FPGA image is not this map's (no generator registers): nothing happens, the caller says
    /// so.
    NoGenerator,
}

/// One `ArbLoad::poll`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArbPass {
    /// Idle, or a step done / a lend refused within the deadline.
    Pending,
    /// Points 1..TABLE_LEN - 1 written: the caller ends it with `finish` (point 0, settings, output
    /// on) or `abort`.
    Ready,
    /// The load failed (the job is idle): the note; the caller plays the previous shape / output
    /// state again when `ArbLoad::table_lost`.
    Failed(FileResult),
}

#[derive(Clone, Copy)]
enum Step {
    Idle,
    Count(Commas),
    Feed(Feed),
    /// A built-in table fed over passes (`render_start` / `render_poll`), no file.
    Render(Feed),
    Ready(Feed),
}

/// The load job (fw: FileState). Size: tests `arb_load_size`.
pub struct ArbLoad {
    parser: Parser,
    count: Count,
    /// The table the GEN screen draws for the file slot (`ArbLoad::preview`).
    preview: TablePreview,
    deadline: LendDeadline,
    /// The file's first cluster and length (cluster 0 = not looked up yet: the start's lend was
    /// refused).
    size: u32,
    cluster: u16,
    /// Next cluster index of the file.
    at: u16,
    step: Step,
    slot: u8,
    table_lost: bool,
}

impl Default for ArbLoad {
    fn default() -> Self {
        ArbLoad::new()
    }
}

impl ArbLoad {
    pub const fn new() -> ArbLoad {
        ArbLoad {
            parser: Parser::new(),
            count: Count::ZERO,
            preview: TablePreview::new(),
            deadline: LendDeadline::new(),
            size: 0,
            cluster: 0,
            at: 0,
            step: Step::Idle,
            slot: 0,
            table_lost: false,
        }
    }

    /// The table of the last finished load (slot 0 = none), for the GEN screen's file preview. A
    /// new load clears it with its first table write.
    pub fn preview(&self) -> &TablePreview {
        &self.preview
    }

    /// A load or a built-in table render runs (auto power-off waits, the pass keeps stepping).
    pub fn active(&self) -> bool {
        !matches!(self.step, Step::Idle)
    }

    /// A built-in table is being fed (`render_poll`).
    pub fn rendering(&self) -> bool {
        matches!(self.step, Step::Render(_))
    }

    /// A file load runs (`active` without the render): what settings-only GEN edits wait for
    /// (`Link::running`).
    pub fn loading(&self) -> bool {
        self.table_feed() == TableFeed::File
    }

    /// What this job writes to the waveform table (`Link::feed` mirrors it).
    pub fn table_feed(&self) -> TableFeed {
        match self.step {
            Step::Idle => TableFeed::Idle,
            Step::Render(_) => TableFeed::BuiltIn,
            Step::Count(_) | Step::Feed(_) | Step::Ready(_) => TableFeed::File,
        }
    }

    /// Begin a built-in table (`gen::Upload` over passes): output stopped as `Upload::start`, the
    /// position 0. The file preview stays (the GEN screen draws a built-in shape from its setting).
    pub fn render_start<B: Bus>(&mut self, bus: &mut B) {
        let mut feed = Feed::new();
        feed.upload.start(bus);
        self.step = Step::Render(feed);
    }

    /// One pass of a running render: the next slice of the table of `g`, until `late` is true
    /// (`Upload::render`). Ready = all samples fed: the caller ends it with `finish` (as a file
    /// load). Idle or a file load: Pending.
    pub fn render_poll<B: Bus>(
        &mut self,
        bus: &mut B,
        g: &Gen,
        late: impl FnMut() -> bool,
    ) -> ArbPass {
        let Step::Render(feed) = &mut self.step else {
            return ArbPass::Pending;
        };
        let at = feed.upload.render(bus, g, usize::from(feed.i), late);
        feed.i = at as u16; // <= TABLE_LEN = 8192
        if at < TABLE_LEN {
            return ArbPass::Pending;
        }
        self.step = Step::Ready(*feed);
        ArbPass::Ready
    }

    /// The file name of the running (or last) load.
    pub fn name(&self) -> FileName {
        file_name(self.slot)
    }

    /// The generator table does not hold what it held before the request (a failed load then needs
    /// a replay).
    pub fn table_lost(&self) -> bool {
        self.table_lost
    }

    /// Load ARB<slot>.CSV (slot 1..8): Started = the file is read from the next poll on, the
    /// generator untouched until the file is known to be good. `table_lost`: the table was already
    /// lost before this request.
    pub fn start<D: Lend>(&mut self, drive: &mut D, slot: u8, table_lost: bool) -> Start {
        if self.active() {
            return Start::Busy;
        }
        if !(1..=8).contains(&slot) || !drive.present() {
            return Start::Missing;
        }
        let mut text = [0; 12];
        let name = file_name(slot).text(&mut text);
        // a refused lend: the first poll looks the file up
        let found = drive.lend(|d, _| Volume::mount(d).ok().map(|v| v.lookup(d, name)));
        let entry = match found {
            Ok(Some(Ok(Some(e)))) if !e.is_dir() => Some(e),
            Ok(Some(Ok(_))) => return Start::Missing,
            _ => None, // refused, no volume, read error: the polls decide
        };
        // `preview` stays until the first table write
        (self.parser, self.count) = (Parser::new(), Count::ZERO);
        self.deadline.granted();
        (self.size, self.cluster, self.at) = (0, 0, 0);
        (self.slot, self.step, self.table_lost) = (slot, Step::Count(Commas::NEW), table_lost);
        if let Some(e) = entry {
            (self.cluster, self.size) = (e.cluster.max(1), e.size);
        }
        Start::Started
    }

    /// One step: at most one cluster read (and in pass 2 its table points written).
    pub fn poll<D: Lend, B: Bus>(&mut self, drive: &mut D, bus: &mut B, ms: u32) -> ArbPass {
        if !matches!(self.step, Step::Count(_) | Step::Feed(_)) {
            return ArbPass::Pending;
        }
        let r = match drive.lend(|d, sector| self.cluster_step(d, sector, bus)) {
            Err(NotLent::NoDrive) => return self.fail(FileResult::BadFile),
            r => self.deadline.settle(r, ms),
        };
        match r {
            Ok(Ok(())) if matches!(self.step, Step::Ready(_)) => ArbPass::Ready,
            Ok(Ok(())) | Err(false) => ArbPass::Pending,
            Ok(Err(note)) => self.fail(note),
            Err(true) => self.fail(FileResult::Busy),
        }
    }

    fn fail(&mut self, note: FileResult) -> ArbPass {
        self.step = Step::Idle;
        ArbPass::Failed(note)
    }

    /// The lent part of `poll`: the file looked up again (gone / changed = Bad file), cluster `at`
    /// read and parsed.
    fn cluster_step<D: Lend, B: Bus>(
        &mut self,
        d: &mut D,
        sector: &mut Sector,
        bus: &mut B,
    ) -> Result<(), FileResult> {
        let v = Volume::mount(d).map_err(|_| FileResult::BadFile)?;
        let e = match v.lookup(d, self.name().text(&mut [0; 12])) {
            Ok(Some(e)) if !e.is_dir() => e,
            _ => return Err(FileResult::BadFile),
        };
        if self.cluster == 0 {
            (self.cluster, self.size) = (e.cluster.max(1), e.size);
        } else if e.cluster.max(1) != self.cluster || e.size != self.size {
            return Err(FileResult::BadFile);
        }
        let entry = Entry { cluster: e.cluster, size: self.size, ..e };
        let offset = u32::from(self.at) * crate::SECTOR;
        let n = if offset < self.size {
            // below the size a read gives >= 1 byte (fat::Volume::read), else `last` never comes
            match v.read(d, &entry, offset, &mut sector[..]) {
                Ok(n) if n > 0 => n,
                _ => return Err(FileResult::BadFile),
            }
        } else {
            0
        };
        let last = offset + n as u32 >= self.size;
        self.at = self.at.checked_add(1).ok_or(FileResult::BadFile)?;
        match &mut self.step {
            Step::Count(commas) => {
                let count = &mut self.count;
                self.parser.run(&sector[..n], last, |line| {
                    count.add(line.value);
                    commas.add(&line);
                    true
                });
                if self.count.n > MAX_VALUES {
                    return Err(FileResult::BadFile);
                }
                if last {
                    self.parser = commas.settle(&mut self.count, &self.parser);
                    self.count.scaling().ok_or(FileResult::BadFile)?;
                    self.at = 0;
                    self.table_lost = true;
                    fpgamap::gen::stop(bus);
                    let mut feed = Feed::new();
                    feed.upload.start(bus);
                    self.step = Step::Feed(feed);
                    self.preview.clear();
                }
            }
            Step::Feed(feed) => {
                let scale = self.count.scaling().ok_or(FileResult::BadFile)?;
                let (count, preview) = (&self.count, &mut self.preview);
                let mut sink = |upload: &mut Upload, i, c| {
                    upload.sample(bus, i, c);
                    preview.sample(i, c);
                };
                let each = |line: Line| feed.value(count, scale, &line.value, &mut sink);
                if !self.parser.run(&sector[..n], last, each) {
                    return Err(FileResult::BadFile);
                }
                if last {
                    if !feed.complete(count) {
                        return Err(FileResult::BadFile);
                    }
                    self.step = Step::Ready(*feed);
                    self.preview.done(self.slot);
                }
            }
            Step::Idle | Step::Render(_) | Step::Ready(_) => {} // `poll` reads for the two above
        }
        Ok(())
    }

    /// After `ArbPass::Ready`: point 0 (through the address wrap), the settings of `g` and, with
    /// `on`, the output on (off = the table is loaded, the output stays off). Idle after.
    pub fn finish<B: Bus>(
        &mut self,
        bus: &mut B,
        cal: &GenCal,
        g: &Gen,
        on: bool,
        applied: &mut Applied,
    ) -> Option<GenRegs> {
        let Step::Ready(mut feed) = self.step else {
            return None;
        };
        self.step = Step::Idle;
        Some(feed.upload.finish(bus, cal, g, on, applied))
    }

    /// The load ends without playing (Ready but no calibration record): idle; the caller restores
    /// the previous shape. A built-in render that ends so keeps the file preview (`render_start`).
    pub fn abort(&mut self) {
        let render = self.rendering();
        self.step = Step::Idle;
        if !render {
            self.preview.clear();
        }
    }
}

/// What a generator write (made by a key, SCPI or console handler: they have no drive) hands to the
/// main-loop pass (which has it): what the generator table shall get, and the mirror of
/// `ArbLoad::table_feed` for the handlers (`running`: the Busy refusal) and the modulation (its
/// slope table waits for the waveform table).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Link {
    want: Want,
    feed: TableFeed,
}

/// The generator write the pass has not taken yet (the last one of the pass counts). `stale`: see
/// `Take::stale`.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
enum Want {
    #[default]
    Nothing,
    /// The output off was written; `stale` is for a later request of the same pass.
    OutputOff { stale: bool },
    /// A file slot (1..=8) to load.
    Slot { slot: u8, stale: bool },
    /// A built-in table to feed.
    Render,
}

impl Want {
    /// A write over this one leaves a Type the table never got.
    fn untaken(self) -> bool {
        match self {
            Want::Nothing => false,
            Want::OutputOff { stale } => stale,
            Want::Slot { .. } | Want::Render => true,
        }
    }
}

/// `Link::take`: what the pass does first.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Take {
    /// A running load is aborted (`ArbLoad::abort`): the table was (or is about to be) written by
    /// something else.
    pub abort: bool,
    /// The file slot to start (`arb_start`).
    pub slot: Option<u8>,
    /// A built-in table to feed over the next passes (`ArbLoad::render_start`).
    pub render: bool,
    /// The generator table does not hold the Type the app had before this request: the request
    /// overwrote an earlier write of the same pass that was never taken (two Type changes before
    /// one pass: a panel key and console KEY lines / SCPI in one main-loop pass), or it is the
    /// replay of a revert (`Link::replayed`). A failed request then reverts with a replay (fw
    /// `arb_revert`), else the row would show a Type the table never got.
    pub stale: bool,
}

impl Link {
    pub const fn new() -> Link {
        Link { want: Want::Nothing, feed: TableFeed::Idle }
    }
    /// A Gen for file slot `slot` (1..=8) was asked for: nothing is rendered, the pass loads it.
    pub fn request(&mut self, slot: u8) {
        self.want = Want::Slot { slot, stale: self.want.untaken() };
    }
    /// The pending request replays a revert (fw `arb_revert`): the table holds neither it nor the
    /// Type before it (a load was aborted or failed, or the reverted request was stale); its own
    /// failure replays too (built-in 0 is rendered).
    pub fn replayed(&mut self) {
        if let Want::Slot { stale, .. } = &mut self.want {
            *stale = true;
        }
    }
    /// The output off was written: it supersedes a pending request and a running load or render.
    pub fn output_off(&mut self) {
        self.want = Want::OutputOff { stale: self.want.untaken() };
    }
    /// A built-in table is wanted (the app's current setting): the pass feeds it over several
    /// passes (`ArbLoad::render_start`); it supersedes a pending request and a running load or
    /// render.
    pub fn render(&mut self) {
        self.want = Want::Render;
    }
    /// A file load runs (from the mirror the pass refreshes every pass).
    pub fn running(&self) -> bool {
        self.feed == TableFeed::File
    }
    pub fn feed(&self) -> TableFeed {
        self.feed
    }
    pub fn set_feed(&mut self, feed: TableFeed) {
        self.feed = feed;
    }
    /// A request or a supersede mark waits for `take` (the pass has nothing to do while this is
    /// false).
    pub fn pending(&self) -> bool {
        self.want != Want::Nothing
    }
    /// The pass: `active` = `ArbLoad::active`. Clears the request.
    pub fn take(&mut self, active: bool) -> Take {
        let want = core::mem::take(&mut self.want);
        let (slot, stale) = match want {
            Want::Slot { slot, stale } => (Some(slot), stale),
            Want::Nothing | Want::OutputOff { .. } | Want::Render => (None, false),
        };
        Take { abort: active && want != Want::Nothing, slot, render: want == Want::Render, stale }
    }
}

/// The job's RAM (fw static, the budget <= 116 B with the fw glue); the parser keeps a `,` and a
/// `;` reading of the line.
const _: () =
    assert!(core::mem::size_of::<ArbLoad>() <= 108 + core::mem::size_of::<TablePreview>());
