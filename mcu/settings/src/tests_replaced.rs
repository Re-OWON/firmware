//! Host tests: NSETUP.BIN deleted, replaced or not readable while the store is open. The slots S1
//! to S8 stay, and recall and save tell about the file that is on the drive now.
use super::*;
use fat::test_support::MemDisk;
use fat::{Disk, SECTOR, Volume};

const M: usize = 37;
const MASTER: u32 = 0x4D41_5354;
const DEF: [u8; M] = [0xDE; M];

/// How the next read of a whole block ends.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Fault {
    /// The read fails.
    Error,
    /// The read succeeds with wrong bytes.
    Garbled,
}

/// The drive, with faults for reads of whole blocks: each is used once, in this order.
struct Drive {
    m: MemDisk,
    faults: Vec<(u32, Fault)>,
}

impl Disk for Drive {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.m.read(addr, buf)?;
        if let Some(&(_, fault)) =
            self.faults.first().filter(|f| f.0 == addr && buf.len() == SECTOR)
        {
            self.faults.remove(0);
            if fault == Fault::Error {
                return Err(());
            }
            buf[100] ^= 0x10;
        }
        Ok(())
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.m.write_sector(addr, data)
    }
}

fn state(k: u8) -> State<M> {
    State { setup: Setup::default(), menu: [k; M], measures: 0 }
}

fn saved(k: u8) -> Saved<M> {
    Saved::new(state(k))
}

type Copies = [Sector; COPIES as usize];

struct Unit {
    d: Drive,
    st: Store,
    buf: Sector,
}

impl Unit {
    /// A new file, then `saves` records: record n (from 1) has the menu values n and puts slot n.
    fn new(saves: u8) -> Unit {
        let mut d = Drive { m: MemDisk::new(crate::test_drive::drive()), faults: Vec::new() };
        let mut buf = [0; SECTOR];
        let (st, _) = Store::open(&mut d, &mut buf, true, MASTER, &mut saved(0)).unwrap();
        let mut u = Unit { d, st, buf };
        for n in 1..=saves {
            let put = SlotOp::Put(Slot::ALL[usize::from(n) - 1], state(n));
            assert_eq!(u.save(n, &put), Ok(true));
        }
        u
    }
    fn save(&mut self, k: u8, op: &SlotOp<M>) -> Result<bool, Error<()>> {
        self.st.save(&mut self.d, &mut self.buf, &DEF, &saved(k), op)
    }
    /// The first menu value of slot `i`, None = empty.
    fn slot(&mut self, i: usize) -> Result<Option<u8>, Error<()>> {
        let s = self.st.load_slot(&mut self.d, &mut self.buf, &DEF, Slot::ALL[i])?;
        Ok(s.map(|s| s.menu[0]))
    }
    /// The slots as a restart finds them.
    fn slots_after_restart(&mut self) -> Vec<Option<u8>> {
        let mut d = Drive { m: self.d.m.copy_image(), faults: Vec::new() };
        let (st, found) = Store::open(&mut d, &mut self.buf, false, MASTER, &mut saved(0)).unwrap();
        assert_eq!(found, Found::Loaded);
        let mut u = Unit { d, st, buf: [0; SECTOR] };
        (0..SLOTS).map(|i| u.slot(i).unwrap()).collect()
    }
    fn file(&mut self) -> (Volume, fat::Entry) {
        let v = Volume::mount(&mut self.d).unwrap();
        let e = v.lookup(&mut self.d, PATH).unwrap().unwrap();
        (v, e)
    }
    /// The drive address of each copy (one sector per cluster, in a row).
    fn copies_at(&mut self) -> [u32; COPIES as usize] {
        let (v, e) = self.file();
        [0, 1].map(|i| v.data + (u32::from(e.cluster) - 2 + i) * SECTOR as u32)
    }
    fn content(&mut self) -> Copies {
        self.copies_at().map(|at| self.d.m.d[at as usize..][..SECTOR].try_into().unwrap())
    }
    fn delete(&mut self) {
        let (v, e) = self.file();
        v.remove(&mut self.d, &mut self.buf, DIR, &e).unwrap();
    }
    /// The PC puts a file with `copies` in place of the old one: other clusters, the old ones free.
    fn replace(&mut self, copies: &Copies) {
        let (v, old) = self.file();
        let new = v.create(&mut self.d, &mut self.buf, DIR, "NEW.BIN", COPIES).unwrap();
        for (i, copy) in (0..).zip(copies) {
            v.write_block(&mut self.d, DIR, &new, i, copy).unwrap();
        }
        self.delete();
        self.d.m.d[new.at as usize..][..11].copy_from_slice(&old.name);
        assert_ne!(self.file().1.cluster, old.cluster);
    }
    /// The PC writes `copies` over the old file: entry and clusters stay the same.
    fn overwrite(&mut self, copies: &Copies) {
        for (at, copy) in self.copies_at().into_iter().zip(copies) {
            self.d.m.d[at as usize..][..SECTOR].copy_from_slice(copy);
        }
    }
}

/// The content of a file with one record: menu values 50, slot 1 = 50, slot 8 = 58.
fn backup() -> Copies {
    let mut u = Unit::new(0);
    for (i, k) in [(0, 50), (7, 58)] {
        u.save(50, &SlotOp::Put(Slot::ALL[i], state(k))).unwrap();
    }
    u.content()
}

/// The newest copy reads wrong once, then a copy cannot be read while both are searched again: the
/// change is refused, and the next save keeps every slot.
#[test]
fn a_failed_read_in_the_search_drops_no_slot() {
    for saves in [2, 3] {
        for failed in [0, 1] {
            let mut u = Unit::new(saves);
            let at = u.copies_at();
            let newest = at[usize::from(saves + 1) % 2];
            u.d.faults = vec![(newest, Fault::Garbled), (at[failed], Fault::Error)];
            let writes = u.d.m.writes.len();
            let what = format!("{saves} saves, copy {failed}");
            let failure = Err(Error::Fat(fat::Error::Disk(())));
            assert_eq!(u.save(9, &SlotOp::Keep), failure, "{what}");
            assert_eq!((u.d.faults.len(), u.d.m.writes.len()), (0, writes), "{what}");
            let all: Vec<_> = (1..=8).map(|n| (n <= saves).then_some(n)).collect();
            for k in [9, 10] {
                assert_eq!(u.save(k, &SlotOp::Keep), Ok(true), "{what}");
                assert_eq!(u.slots_after_restart(), all, "{what}");
            }
        }
    }
}

/// The same with a replaced file: its slots count, from its newest copy.
#[test]
fn a_failed_read_after_a_replace_keeps_the_slots_of_the_new_file() {
    for failed in [0, 1] {
        let mut u = Unit::new(2);
        u.replace(&backup());
        u.d.faults = vec![(u.copies_at()[failed], Fault::Error)];
        assert_eq!(u.save(9, &SlotOp::Keep), Err(Error::Fat(fat::Error::Disk(()))));
        for k in [9, 10] {
            assert_eq!(u.save(k, &SlotOp::Keep), Ok(true));
            let slots = u.slots_after_restart();
            assert_eq!((slots[0], slots[1], slots[7]), (Some(50), None, Some(58)), "copy {failed}");
        }
    }
}

/// The newest record is in copy B, and the PC frees the clusters of the file it replaces: the first
/// save and the first recall find the new file.
#[test]
fn a_replaced_file_with_a_freed_chain_is_found_again() {
    let mut u = Unit::new(2);
    u.replace(&backup());
    assert_eq!(u.slot(7), Ok(Some(58)));
    let mut u = Unit::new(2);
    u.replace(&backup());
    assert_eq!(u.save(9, &SlotOp::Put(Slot::ALL[2], state(9))), Ok(true));
    let slots = u.slots_after_restart();
    assert_eq!(slots[..3], [Some(50), None, Some(9)]);
    assert_eq!(slots[7], Some(58));
}

/// Recall gives the slots of the file on the drive, never those of a deleted one.
#[test]
fn recall_reads_the_file_on_the_drive() {
    for saves in [0, 1, 2] {
        for change in [Unit::replace, Unit::overwrite] {
            let mut u = Unit::new(saves);
            change(&mut u, &backup());
            assert_eq!((u.slot(0), u.slot(1)), (Ok(Some(50)), Ok(None)), "{saves} saves");
        }
        let mut u = Unit::new(saves);
        u.delete();
        assert_eq!(u.slot(0), Err(Error::Fat(fat::Error::NotFound)), "{saves} saves");
    }
}

/// A save of what the store wrote last is a success only while the drive holds it.
#[test]
fn a_save_of_equal_content_looks_at_the_file_on_the_drive() {
    for saves in [1, 2] {
        let mut u = Unit::new(saves);
        assert_eq!(u.save(saves, &SlotOp::Keep), Ok(false));
        u.delete();
        assert_eq!(u.save(saves, &SlotOp::Keep), Err(Error::Fat(fat::Error::NotFound)));
        for change in [Unit::replace, Unit::overwrite] {
            let mut u = Unit::new(saves);
            change(&mut u, &backup());
            assert_eq!(u.save(saves, &SlotOp::Keep), Ok(true), "{saves} saves");
            assert_eq!(u.slots_after_restart()[7], Some(58), "{saves} saves");
        }
    }
}

/// A file without a record, overwritten in place by a backup: the first saves keep its slots.
#[test]
fn the_first_saves_keep_the_slots_of_an_overwritten_file() {
    let mut u = Unit::new(0);
    u.overwrite(&backup());
    for k in [9, 10] {
        assert_eq!(u.save(k, &SlotOp::Keep), Ok(true));
        let slots = u.slots_after_restart();
        assert_eq!((slots[0], slots[7]), (Some(50), Some(58)), "save {k}");
    }
}
