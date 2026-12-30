//! What one written block of a save reads from the drive to find its place.
use super::*;
use crate::log::{LogPass, LogWriter};
use crate::{FileSave, Pass, Source};

/// Blocks of the file under test.
const BLOCKS: u32 = 40;

struct Text(u32);
impl Source for Text {
    fn len(&mut self) -> u32 {
        self.0
    }
    fn fill(&mut self, _: u32, sector: &mut Sector) -> usize {
        sector.fill(b'x');
        sector.len()
    }
}

/// The reads of one step: mounts (the partition table read), walks begun at the file's first
/// cluster, FAT entries read.
#[derive(Debug, PartialEq, Eq)]
struct Reads {
    mounts: usize,
    walks: usize,
    fat_entries: usize,
}

/// The reads since the last call, for a file whose first cluster is `first`.
fn reads(d: &mut Ram, fat: u32, first: u16) -> Reads {
    let log = std::mem::take(&mut d.reads);
    let begin = fat + u32::from(first) * 3 / 2;
    let entries = log.iter().filter(|r| r.1 == 2 && (fat..fat + SECTOR).contains(&r.0));
    Reads {
        mounts: log.iter().filter(|r| r.0 == 0).count(),
        walks: entries.clone().filter(|r| r.0 == begin).count(),
        fat_entries: entries.count(),
    }
}

/// The checks of one write to a file of `clusters` clusters: its FAT entries, and the one of the
/// directory `SYSTEM`.
fn once(clusters: u32) -> Reads {
    Reads { mounts: 1, walks: 1, fat_entries: clusters as usize + 1 }
}

/// Every block of a save, the first and the last: one mount, one walk over the whole chain.
#[test]
fn a_saved_block_walks_the_chain_once() {
    let mut d = ram();
    without(&mut d, "WAVE1.CSV");
    let volume = Volume::mount(&mut d).unwrap();
    let mut save = FileSave::new(FileName::Wave(0));
    save.begin(FileName::Wave(0), 0);
    save.open();
    let mut src = Text(BLOCKS * SECTOR);
    assert!(matches!(save.poll(&mut d, 0, &mut src), Pass::Pending));
    let first = volume.lookup(&mut d, "WAVE1.CSV").unwrap().unwrap().cluster;
    d.reads.clear();
    for block in 0..BLOCKS {
        let pass = save.poll(&mut d, 0, &mut src);
        assert_eq!(matches!(pass, Pass::End { .. }), block + 1 == BLOCKS);
        let r = reads(&mut d, volume.fat, first);
        assert_eq!(r, once(BLOCKS), "block {block}");
    }
}

/// Rows appended in the middle of a block (the block's rows are read back first) and over a block
/// border.
#[test]
fn appended_rows_walk_the_chain_once_per_block() {
    let mut d = ram();
    without(&mut d, "LOG1.CSV");
    let volume = Volume::mount(&mut d).unwrap();
    let mut log = LogWriter::new();
    log.start("LOG1.CSV").unwrap();
    let LogPass::Started { capacity } = log.poll(&mut d, 0) else { panic!("not started") };
    let first = volume.lookup(&mut d, "LOG1.CSV").unwrap().unwrap().cluster;
    d.reads.clear();
    for flush in 0..20 {
        assert_eq!(log.push(&[b'r'; 250]), crate::log::Push::Queued);
        assert!(matches!(log.poll(&mut d, 0), LogPass::Pending));
        // the bytes of flush 16 begin in one block and end in the next
        let blocks = if flush == 4096 / 250 { 2 } else { 1 };
        let one = once(capacity / SECTOR);
        let want = Reads {
            mounts: one.mounts * blocks,
            walks: one.walks * blocks,
            fat_entries: one.fat_entries * blocks,
        };
        assert_eq!(reads(&mut d, volume.fat, first), want, "flush {flush}");
    }
    assert!(log.stop());
    assert!(matches!(log.poll(&mut d, 0), LogPass::End { .. }));
    assert_eq!(reads(&mut d, volume.fat, first), once(capacity / SECTOR));
}
