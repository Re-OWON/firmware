//! Host tests of a save cut by a power-off or a restart (`FileSave::cut`), at every step of the save.
use super::{NoWait, Ram, file, fsck_clean, ram, readout};
use crate::shot::ShotIo;
use crate::{FileResult, FileSave, Pass, SECTOR, Source};
use fat::Volume;
extern crate std;
use std::vec::Vec;

const LEN: u32 = 5 * SECTOR + 100;

/// Rows of '5'; `len` is an upper bound (the save then cuts the file: Step::Close).
struct Text {
    last: bool,
}

impl Source for Text {
    fn len(&mut self) -> u32 {
        LEN
    }
    fn written(&self) -> Option<u32> {
        self.last.then_some(LEN - 50)
    }
    fn fill(&mut self, cluster: u32, out: &mut fat::Sector) -> usize {
        self.last = (cluster + 1) * SECTOR >= LEN;
        out.fill(b'5');
        out.len()
    }
}

fn old_file(d: &mut Ram, name: &str, len: u32) {
    let v = Volume::mount(d).unwrap();
    let mut s = [0u8; fat::SECTOR];
    let e = v.create_len(d, &mut s, "", name, len).unwrap();
    for c in 0..len.div_ceil(SECTOR) {
        v.write_cluster(d, name, &e, c, &[b'o'; fat::SECTOR]).unwrap();
    }
}

/// Cut before each step of a save that replaces an older file: the older file whole (nothing opened yet), no file, or the
/// finished one; the removal is a few sector writes; a scope that runs on ends the save as a write error.
#[test]
fn a_save_cut_at_any_step_leaves_no_partial_file() {
    let (mut most, mut removed) = (0, 0);
    for steps in 0..20 {
        let mut d = ram();
        old_file(&mut d, "WAVE1.CSV", 3 * SECTOR);
        let (mut save, mut text) = (FileSave::new("WAVE1.CSV"), Text { last: false });
        save.begin("WAVE1.CSV", 0);
        save.open();
        for ms in 0..steps {
            save.poll(&mut d, ms, &mut text);
        }
        let done = save.idle();
        let before = d.writes;
        save.cut(&mut d);
        most = most.max(d.writes - before);
        fsck_clean("cut save", &d);
        match file(&mut d, "WAVE1.CSV") {
            Some(b) if steps == 0 => assert_eq!(b, [b'o'; 3 * SECTOR as usize]),
            Some(b) => {
                assert!(done && b == [b'5'; LEN as usize - 50], "step {steps}: {} bytes", b.len());
            }
            None => {
                removed += 1;
                let end = save.poll(&mut d, 100, &mut text);
                assert!(
                    matches!(end, Pass::End { note: FileResult::WriteError, .. }),
                    "step {steps}: {end:?}"
                );
                assert!(file(&mut d, "WAVE1.CSV").is_none());
                fsck_clean("cut save, scope runs on", &d);
            }
        }
    }
    assert_eq!((removed, most), (8, 3)); // free, six clusters, the cut to length
}

/// A screenshot over an older picture: kept while nothing of it is overwritten, removed once a part is.
#[test]
fn a_cut_screenshot_keeps_or_removes_an_older_picture() {
    let len = fpgamap::glass::shot::FILE_BYTES;
    let mut d = ram();
    old_file(&mut d, "IMAGE1.BMP", len);
    let mut shot = ShotIo::new();
    let mut glass = super::shot::ready_glass();
    assert!(shot.request(0, readout()) && shot.unfinished().is_none());
    let (mut ms, mut seen) = (0, Vec::new());
    while shot.active() {
        shot.poll(&mut glass, ms, &mut NoWait, &mut d);
        ms += 10;
        let new = file(&mut d, "IMAGE1.BMP").unwrap()[..2] == *b"BM";
        seen.push((new, shot.unfinished().is_some()));
    }
    assert!(seen.iter().take_while(|s| !s.0).all(|s| !s.1), "the older picture is whole: kept");
    seen.dedup();
    assert_eq!(seen, [(false, false), (true, true), (true, false)]);
}
