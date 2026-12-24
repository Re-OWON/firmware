//! Host tests of the firmware's lock on `SYSTEM/TABLE.BIN` (`Volume::locked`, `Error::Protected`): every changing
//! function of `Volume` called on the file's entry, or on a root file whose chain holds the file's cluster (a cross-link
//! the PC can make), is refused and leaves the image and the write log untouched. The drive is the made-up unit drive
//! (testdata/drive.rs, no journal: MemDisk has no `program`).
use super::*;
use crate::test_support::MemDisk as Mem;

const TABLE_PATH: &str = "SYSTEM/TABLE.BIN";
type R = Result<(), Error<()>>;

fn data() -> Sector {
    [0x5A; SECTOR]
}

/// The unit drive, its volume, the file's entry and a root file `LINK.BIN` whose chain is the file's cluster.
fn linked() -> (Mem, Volume, Entry, Entry) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let t = v.lookup(&mut m, TABLE_PATH).unwrap().unwrap();
    let mut buf = [0u8; SECTOR];
    let l = v.create_len(&mut m, &mut buf, "", "LINK.BIN", SECTOR as u32).unwrap();
    m.d[l.at as usize + 26..l.at as usize + 28].copy_from_slice(&t.cluster.to_le_bytes());
    m.writes.clear();
    let l = v.lookup(&mut m, "LINK.BIN").unwrap().unwrap();
    assert_eq!(l.cluster, t.cluster);
    (m, v, t, l)
}

/// `op` on a copy of `m` is refused with Protected, and the copy is byte-identical and was never written.
fn refused(what: &str, m: &Mem, v: &Volume, op: impl Fn(&Volume, &mut Mem, &mut Sector) -> R) {
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    assert_eq!(op(v, &mut c, &mut buf), Err(Error::Protected), "{what}");
    assert!(c.writes.is_empty() && c.d == m.d, "{what}: the image changed");
}

/// The name is taken by the file: an error that is not a change (only Exists: the entry is never rewritten).
fn untouched(what: &str, m: &Mem, v: &Volume, op: impl Fn(&Volume, &mut Mem, &mut Sector) -> R) {
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    assert_eq!(op(v, &mut c, &mut buf), Err(Error::Exists), "{what}");
    assert!(c.writes.is_empty() && c.d == m.d, "{what}: the image changed");
}

#[test]
fn entry_of_the_file_is_refused_by_every_changing_function() {
    let (m, v, t, _) = linked();
    refused("write_cluster", &m, &v, |v, m, _| v.write_cluster(m, TABLE_PATH, &t, 0, &data()));
    refused("append", &m, &v, |v, m, b| v.append(m, b, TABLE_PATH, &t, 0, &[1, 2, 3]));
    refused("shrink_file", &m, &v, |v, m, b| v.shrink_file(m, b, TABLE_PATH, &t, 100).map(|_| ()));
    refused("free_chain", &m, &v, |v, m, b| v.free_chain(m, b, t.cluster));
}

#[test]
fn chain_that_holds_the_cluster_is_refused_by_every_changing_function() {
    let (m, v, t, l) = linked();
    refused("remove", &m, &v, |v, m, b| v.remove(m, b, "LINK.BIN"));
    refused("replace_len same", &m, &v, |v, m, b| v.replace_len(m, b, "LINK.BIN", SECTOR as u32).map(|_| ()));
    refused("replace_len grown", &m, &v, |v, m, b| v.replace_len(m, b, "LINK.BIN", 2 * SECTOR as u32).map(|_| ()));
    refused("free_chain", &m, &v, |v, m, b| v.free_chain(m, b, l.cluster));
    refused("write_cluster", &m, &v, |v, m, _| v.write_cluster(m, "LINK.BIN", &l, 0, &data()));
    refused("append", &m, &v, |v, m, b| v.append(m, b, "LINK.BIN", &l, 0, &[1, 2, 3]));
    refused("shrink_file", &m, &v, |v, m, b| v.shrink_file(m, b, "LINK.BIN", &l, 0).map(|_| ()));
    refused("Partial::remove", &m, &v, |v, m, b| Partial { volume: *v, entry: l, old: 0 }.remove(m, b, "LINK.BIN"));
    // a chain that leads to the cluster further on: the cross-linked file is the second cluster of a chain
    let mut c = m.copy_image();
    let mut buf = [0u8; SECTOR];
    let long = v.create_len(&mut c, &mut buf, "", "LONG.BIN", 2 * SECTOR as u32).unwrap();
    let mut fat = [0u8; SECTOR];
    c.read(v.fat, &mut fat).unwrap();
    fat12_set(&mut fat, long.cluster + 1, t.cluster);
    c.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    c.writes.clear();
    refused("remove, table behind the first cluster", &c, &v, |v, m, b| v.remove(m, b, "LONG.BIN"));
    // open_len only looks up (the later write_cluster is refused), and the names the file holds are not rewritten
    let mut c = m.copy_image();
    assert_eq!(v.open_len(&mut c, &mut [0u8; SECTOR], "LINK.BIN", SECTOR as u32).map(|r| r.1), Ok(false));
    assert!(c.writes.is_empty() && c.d == m.d);
    untouched("create_len", &m, &v, |v, m, b| v.create_len(m, b, "SYSTEM", "TABLE.BIN", 100).map(|_| ()));
    untouched("create", &m, &v, |v, m, b| v.create(m, b, "SYSTEM", "TABLE.BIN", 1).map(|_| ()));
    untouched("create_log", &m, &v, |v, m, b| v.create_log(m, b, "SYSTEM", "TABLE.BIN", 1).map(|_| ()));
    untouched("mkdir", &m, &v, |v, m, b| v.mkdir(m, b, "SYSTEM", "TABLE.BIN").map(|_| ()));
}

#[test]
fn unlocked_disk_changes_the_file() {
    let (mut m, v, t, l) = linked();
    let mut buf = [0u8; SECTOR];
    v.write_cluster(&mut Unlocked::for_table_restore(&mut m), TABLE_PATH, &t, 0, &data()).unwrap();
    assert_eq!(&m.d[v.cluster_addr(t.cluster) as usize..][..SECTOR], &data());
    v.remove(&mut Unlocked::for_table_restore(&mut m), &mut buf, "LINK.BIN").unwrap();
    assert_eq!(v.lookup(&mut m, "LINK.BIN"), Ok(None));
    assert_eq!(l.cluster, t.cluster);
}

/// Without the file where the lock looks for it, the same calls are normal.
#[test]
fn other_places_are_normal() {
    let sys_name = |m: &mut Mem, v: &Volume, f: &dyn Fn(&mut [u8])| {
        let s = v.lookup(m, "SYSTEM").unwrap().unwrap();
        f(&mut m.d[s.at as usize..s.at as usize + ENTRY]);
    };
    // SYSTEM renamed, then removed: the file is no longer found by its path
    for edit in [(|e: &mut [u8]| e[..6].copy_from_slice(b"SYSTEX")) as fn(&mut [u8]), |e| e[0] = FREE] {
        let (mut m, v, _, _) = linked();
        sys_name(&mut m, &v, &edit);
        let mut buf = [0u8; SECTOR];
        v.remove(&mut m, &mut buf, "LINK.BIN").unwrap();
        assert_eq!(v.lookup(&mut m, "LINK.BIN"), Ok(None));
    }
    // TABLE.BIN missing in SYSTEM
    let (mut m, v, t, _) = linked();
    m.d[t.at as usize] = FREE;
    let mut buf = [0u8; SECTOR];
    v.remove(&mut m, &mut buf, "LINK.BIN").unwrap();
    // a file of that name in another directory, and in the root
    let (mut m, v, t, _) = linked();
    m.d[t.at as usize] = FREE;
    v.mkdir(&mut m, &mut buf, "", "OTHER").unwrap();
    let o = v.create_len(&mut m, &mut buf, "OTHER", "TABLE.BIN", SECTOR as u32).unwrap();
    v.write_cluster(&mut m, "OTHER/TABLE.BIN", &o, 0, &data()).unwrap();
    v.shrink_file(&mut m, &mut buf, "OTHER/TABLE.BIN", &o, 100).unwrap();
    v.create_len(&mut m, &mut buf, "", "TABLE.BIN", 100).unwrap();
    v.remove(&mut m, &mut buf, "TABLE.BIN").unwrap();
    // a disk read that fails while the lock looks: refused, not passed
    let (m, v, _, _) = linked();
    let mut c = m.copy_image();
    c.d.truncate(v.root as usize);
    assert_eq!(v.free_chain(&mut c, &mut buf, 5), Err(Error::Protected));
}

/// A disk that lets the restore through, as the drive of the firmware does while it restores the file.
struct Unlocked<'a, D: Disk>(&'a mut D);

impl<'a, D: Disk> Unlocked<'a, D> {
    fn for_table_restore(disk: &'a mut D) -> Self {
        Unlocked(disk)
    }
}

impl<D: Disk> Disk for Unlocked<'_, D> {
    type Error = D::Error;
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), D::Error> {
        self.0.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), D::Error> {
        self.0.write_sector(addr, data)
    }
    fn program(&mut self, addr: u32, data: &[u8]) -> Result<bool, D::Error> {
        self.0.program(addr, data)
    }
    fn table_open(&self) -> bool {
        true
    }
}
