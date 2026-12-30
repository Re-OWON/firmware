//! Host tests of SYSTEM/TABLE.BIN (`table::keep`): what it says and does with a missing, equal,
//! differing, foreign or unusable file, with a drive that is no volume, with a calibration that is
//! not sound, and a power cut at every flash operation of the restore. The file is the original
//! firmware's: its own settings, this unit's calibration, a check value.
use super::DIR;
use super::calib::{self, LEN, sound};
use super::table::{PATH, State, keep};
use super::tests_calib::{Chip, area, file};
use fat::TABLE_BYTES;
use fat::test_support::{MemDisk, Unlocked};
use fat::{Disk, SECTOR, Volume};
use recorded::recorded;
use scope_core::fe::{GainCell, MASTER_LEN, MASTER_SHIFT};

const SIZE: usize = TABLE_BYTES as usize;
const CHECK: usize = SIZE - 4;
const CAL_END: usize = MASTER_SHIFT + MASTER_LEN;
/// The first byte of a partition: the volume of the made-up drive starts here.
const VOLUME: usize = 0x3F000;
/// The directory cluster SYSTEM of the made-up drive.
const SYSTEM_CLUSTER: std::ops::Range<usize> = 0x45000..0x46000;

fn drive() -> MemDisk {
    MemDisk::new(crate::test_drive::drive())
}

fn restore<D: Disk>(d: &mut D, flash: &[u8; LEN]) -> State {
    keep(&mut Unlocked(d), &mut [0; SECTOR], flash, GainCell::Factor, true)
}

fn query<D: Disk>(d: &mut D, flash: &[u8; LEN]) -> State {
    keep(d, &mut [0; SECTOR], flash, GainCell::Factor, false)
}

/// The original firmware's check value of `b`: CRC, polynomial 0x1021, 32-bit register, signed
/// bytes.
fn check_value(b: &[u8]) -> [u8; 4] {
    let mut c = 0i32;
    for &x in b {
        c ^= i32::from(x as i8) << 8;
        for _ in 0..8 {
            c = if c & 0x8000 != 0 { c << 1 ^ 0x1021 } else { c << 1 };
        }
    }
    c.to_le_bytes()
}

fn sealed(mut f: std::vec::Vec<u8>) -> std::vec::Vec<u8> {
    let c = check_value(&f[..CHECK]);
    f[CHECK..].copy_from_slice(&c);
    f
}

/// A file as `keep` must leave it: this unit's calibration `flash`, a right check value.
fn is_restored(f: &[u8], flash: &[u8; LEN]) -> bool {
    f.len() == SIZE
        && f[MASTER_SHIFT..CAL_END] == flash[..MASTER_LEN]
        && f[CHECK..] == check_value(&f[..CHECK])
}

/// The made-up drive without TABLE.BIN, as after `mkfs.fat` and a SYSTEM directory the PC made.
fn without_file() -> MemDisk {
    let mut d = drive();
    let v = Volume::mount(&mut d).unwrap();
    fat::test_support::remove_path(&v, &mut Unlocked(&mut d), &mut [0; SECTOR], PATH).unwrap();
    d.writes.clear();
    d
}

/// The made-up drive as `mkfs.fat` leaves it: no SYSTEM.
fn without_system() -> MemDisk {
    let mut d = drive();
    d.d[0x41000] = 0xE5; // the root entry of SYSTEM, deleted by the PC
    d
}

/// Replace TABLE.BIN by a file of `len` bytes (pattern 0x5A) made through the FAT.
fn of_size(len: u32) -> MemDisk {
    let mut d = without_file();
    let (v, mut buf) = (Volume::mount(&mut d).unwrap(), [0x5A; SECTOR]);
    let e = v.create_len(&mut d, &mut buf, "SYSTEM", "TABLE.BIN", len).unwrap();
    for i in 0..len.div_ceil(SECTOR as u32) {
        v.write_block(&mut Unlocked(&mut d), DIR, &e, i, &buf).unwrap();
    }
    d.writes.clear();
    d
}

/// Overwrite the file (of the right size) with `bytes`.
fn put_file<D: Disk<Error = ()>>(d: &mut D, bytes: &[u8]) {
    let v = Volume::mount(d).unwrap();
    let e = v.lookup(d, PATH).unwrap().unwrap();
    let mut sector = [0; SECTOR];
    sector[..bytes.len()].copy_from_slice(bytes);
    v.write_block(&mut Unlocked(d), DIR, &e, 0, &sector).unwrap();
}

/// A file `len` bytes long with `dest` (a path with mtools' "::") written by the PC: `mcopy` makes
/// a long name where the name is not a plain 8.3 name in capitals.
fn host_file(d: &mut MemDisk, dest: &str, len: usize) {
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = |what: &str| {
        std::env::temp_dir().join(format!("settings_table_{}_{n}_{what}", std::process::id()))
    };
    let (img, src) = (tmp("volume.img"), tmp("source.bin"));
    std::fs::write(&img, &d.d[VOLUME..]).unwrap();
    std::fs::write(&src, std::vec![b'z'; len]).unwrap();
    let out = std::process::Command::new("mcopy")
        .arg("-i")
        .arg(&img)
        .arg(&src)
        .arg(dest)
        .output()
        .expect("mtools missing");
    assert!(out.status.success(), "mcopy: {}", std::string::String::from_utf8_lossy(&out.stderr));
    let volume = std::fs::read(&img).unwrap();
    std::fs::remove_file(&img).unwrap();
    std::fs::remove_file(&src).unwrap();
    d.d.truncate(VOLUME);
    d.d.extend_from_slice(&volume);
}

/// Long-name entries in the directory SYSTEM.
fn long_names(d: &MemDisk) -> usize {
    (0..SYSTEM_CLUSTER.len() / 32)
        .filter(|i| {
            d.d[SYSTEM_CLUSTER.start + i * 32] != 0xE5
                && d.d[SYSTEM_CLUSTER.start + i * 32 + 11] == 0x0F
        })
        .count()
}

/// The two files beside TABLE.BIN that no restore may touch: SYSTEM/CALIB.BIN (made by the boot)
/// and KEEP.TXT in the root.
fn with_other_files(mut d: MemDisk) -> MemDisk {
    assert_eq!(
        calib::keep(&mut d, &mut [0; SECTOR], &area(), GainCell::Factor, true),
        Ok(calib::State::Equal)
    );
    let (v, mut buf) = (Volume::mount(&mut d).unwrap(), [0; SECTOR]);
    let e = v.create_len(&mut d, &mut buf, "", "KEEP.TXT", 3000).unwrap();
    buf.iter_mut().enumerate().for_each(|(i, b)| *b = (i * 13 + 5) as u8);
    v.write_block(&mut d, "", &e, 0, &buf).unwrap();
    d.writes.clear();
    d
}

fn others<D: Disk<Error = ()>>(d: &mut D) -> [Option<std::vec::Vec<u8>>; 2] {
    [file(d, "SYSTEM/CALIB.BIN"), file(d, "KEEP.TXT")]
}

/// The unit's calibration area as the original firmware's emulation left it in table_A.bin: that
/// master, then a pattern.
fn unit_area(table: &[u8]) -> [u8; LEN] {
    let mut a = area();
    a[..MASTER_LEN].copy_from_slice(&table[MASTER_SHIFT..CAL_END]);
    a
}

fn recorded_table() -> std::vec::Vec<u8> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../../work/main/table_bin_emu/table_A.bin");
    std::fs::read(path).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// What the original firmware writes when it finds no TABLE.BIN (its test case "A file missing",
/// its code run on the unit's drive image): this unit's calibration area gives the same bytes, with
/// SYSTEM or without it.
#[recorded("../../work/main/table_bin_emu/table_A.bin")]
#[test]
fn missing_gives_the_file_the_original_firmware_makes() {
    let table = recorded_table();
    assert_eq!(table.len(), SIZE);
    let flash = unit_area(&table);
    assert!(sound(&flash, GainCell::Factor), "the recorded calibration is the unit's master");
    for mut d in [without_file(), without_system()] {
        assert_eq!(query(&mut d, &flash), State::Missing);
        assert!(d.writes.is_empty(), "the query writes nothing");
        assert_eq!(restore(&mut d, &flash), State::Equal);
        assert_eq!(file(&mut d, PATH).unwrap(), table);
        assert_eq!(query(&mut d, &flash), State::Equal);
    }
}

#[test]
fn missing_is_made_and_then_left_alone() {
    let flash = area();
    for mut d in [without_file(), without_system()] {
        assert_eq!(query(&mut d, &flash), State::Missing);
        assert!(d.writes.is_empty());
        assert_eq!(restore(&mut d, &flash), State::Equal);
        let f = file(&mut d, PATH).unwrap();
        assert!(is_restored(&f, &flash));
        assert!(f[..MASTER_SHIFT].iter().any(|&b| b != 0), "the default settings are in it");
        assert!(Volume::mount(&mut d).unwrap().lookup(&mut d, "SYSTEM").unwrap().unwrap().is_dir());
        let n = d.writes.len();
        assert_eq!((restore(&mut d, &flash), query(&mut d, &flash)), (State::Equal, State::Equal));
        assert_eq!(d.writes.len(), n, "an equal file is not written again");
    }
}

/// The made-up drive's TABLE.BIN holds the calibration of `area()` and a wrong check value.
#[test]
fn a_wrong_check_value_differs() {
    let (mut d, flash) = (drive(), area());
    let f = file(&mut d, PATH).unwrap();
    assert!(
        f[MASTER_SHIFT..CAL_END] == flash[..MASTER_LEN] && f[CHECK..] != check_value(&f[..CHECK])
    );
    assert_eq!(query(&mut d, &flash), State::Differs);
    assert!(d.writes.is_empty());
    assert_eq!(restore(&mut d, &flash), State::Equal);
    assert!(is_restored(&file(&mut d, PATH).unwrap(), &flash));
}

#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn every_difference_ends_equal() {
    let flash = area();
    let mut good = without_file();
    restore(&mut good, &flash);
    let good_file = file(&mut good, PATH).unwrap();
    let cases: [(&str, fn(&mut std::vec::Vec<u8>)); 7] = [
        ("first calibration byte", |f| f[MASTER_SHIFT] ^= 0x10),
        ("last calibration byte", |f| f[CAL_END - 1] ^= 1),
        ("calibration byte, check value made again", |f| {
            *f = sealed({
                f[MASTER_SHIFT + 100] ^= 0x80;
                f.clone()
            });
        }),
        ("check value, first byte", |f| f[CHECK] ^= 1),
        ("check value, last byte", |f| f[SIZE - 1] ^= 0x80),
        ("setting byte, old check value", |f| f[3] ^= 1),
        ("zeros everywhere", |f| f.fill(0)),
    ];
    for (name, change) in cases {
        let mut d = with_other_files(drive());
        let mut f = good_file.clone();
        change(&mut f);
        put_file(&mut d, &f);
        d.writes.clear();
        let other = others(&mut d);
        assert_eq!(query(&mut d, &flash), State::Differs, "{name}");
        assert!(d.writes.is_empty(), "{name}: the query writes nothing");
        assert_eq!(restore(&mut d, &flash), State::Equal, "{name}");
        assert_eq!(file(&mut d, PATH).unwrap(), good_file, "{name}");
        assert_eq!(others(&mut d), other, "{name}");
        let n = d.writes.len();
        assert_eq!(restore(&mut d, &flash), State::Equal, "{name}: second run");
        assert_eq!(d.writes.len(), n, "{name}: second run writes nothing");
    }
}

/// The record of an instrument: it is not written while it is right, and made again it holds the
/// same calibration.
#[recorded("testdata/TABLE.BIN")]
#[test]
fn the_record_of_an_instrument_is_written_back_equal() {
    let table = crate::test_drive::record::device_table();
    let flash = unit_area(&table);
    let mut d = without_file();
    restore(&mut d, &flash);
    put_file(&mut d, &table);
    d.writes.clear();
    assert_eq!(restore(&mut d, &flash), State::Equal);
    assert_eq!((d.writes.len(), file(&mut d, PATH).unwrap()), (0, table.clone()));
    let mut d = without_file();
    assert_eq!(restore(&mut d, &flash), State::Equal);
    assert_eq!(file(&mut d, PATH).unwrap()[MASTER_SHIFT..CAL_END], table[MASTER_SHIFT..CAL_END]);
}

/// The two bytes of the calibration part that the original firmware writes in normal use are no
/// difference: the file stays. Their neighbours are.
#[test]
fn bytes_of_normal_use_do_not_differ() {
    let (mut d, flash) = (without_file(), area());
    restore(&mut d, &flash);
    let good = file(&mut d, PATH).unwrap();
    let mut state = |at: &[usize]| {
        let mut f = good.clone();
        at.iter().for_each(|&i| f[i] ^= 1);
        put_file(&mut d, &sealed(f));
        d.writes.clear();
        (query(&mut d, &flash), d.writes.len())
    };
    assert_eq!(state(&[0x272, 0x308]), (State::Equal, 0));
    for at in [0x271, 0x273, 0x307, 0x309] {
        assert_eq!(state(&[at]), (State::Differs, 0), "{at:#x}");
    }
}

/// Its own settings, a right check value and this unit's calibration: it is what the original
/// firmware saves, kept.
#[test]
fn settings_of_the_original_firmware_with_a_right_check_value_are_kept() {
    let (mut d, flash) = (without_file(), area());
    restore(&mut d, &flash);
    let mut f = file(&mut d, PATH).unwrap();
    f[3] ^= 0x40;
    f[0x100] = 0x77;
    let f = sealed(f);
    put_file(&mut d, &f);
    d.writes.clear();
    assert_eq!((query(&mut d, &flash), restore(&mut d, &flash)), (State::Equal, State::Equal));
    assert!(d.writes.is_empty());
    assert_eq!(file(&mut d, PATH).unwrap(), f);
}

/// Another size, with a long name, in two clusters or none: removed with its long name and its
/// clusters, then made anew.
#[test]
fn a_file_of_another_size_is_replaced() {
    let flash = area();
    // free clusters: the FAT12 entries 2..1981 of the made-up drive that are 0
    let free = |d: &MemDisk| {
        let fat = &d.d[0x40000..];
        (2..1981)
            .filter(|&n| {
                (if n % 2 == 0 {
                    fat[n * 3 / 2] as usize | (fat[n * 3 / 2 + 1] as usize & 0xF) << 8
                } else {
                    fat[n * 3 / 2] as usize >> 4 | (fat[n * 3 / 2 + 1] as usize) << 4
                }) == 0
            })
            .count()
    };
    let mut base = with_other_files(without_file());
    restore(&mut base, &flash);
    let (free_base, good_file) = (free(&base), file(&mut base, PATH).unwrap());
    for len in [1, 2155, 2157, 4096, 4097, 9000] {
        let mut d = with_other_files(of_size(len));
        let other = others(&mut d);
        assert_eq!(query(&mut d, &flash), State::Differs, "{len} bytes");
        assert!(d.writes.is_empty());
        assert_eq!(restore(&mut d, &flash), State::Equal, "{len} bytes");
        assert_eq!(file(&mut d, PATH).unwrap(), good_file, "{len} bytes");
        assert_eq!(others(&mut d), other, "{len} bytes");
        assert_eq!(free(&d), free_base, "{len} bytes: the clusters of the old file are free again");
    }
    for len in [100, 2156, 5000] {
        let mut d = without_file();
        host_file(&mut d, "::SYSTEM/Table.bin", len);
        assert!(long_names(&d) >= 1, "mcopy made a long name");
        let mut d = with_other_files(d);
        let other = others(&mut d);
        assert_eq!(query(&mut d, &flash), State::Differs, "{len} bytes with a long name");
        assert_eq!(restore(&mut d, &flash), State::Equal, "{len} bytes with a long name");
        // the right size is written in place and keeps its name; another size is removed with its
        // long-name entries
        assert_eq!(long_names(&d) == 0, len != 2156, "{len} bytes with a long name");
        assert_eq!(file(&mut d, PATH).unwrap(), good_file);
        assert_eq!(others(&mut d), other);
    }
}

/// The cases left open by decision: the file stays Differs, nothing is written, every other file is
/// untouched.
#[test]
fn a_directory_or_a_protected_file_of_another_size_stays_differs() {
    let flash = area();
    // a directory named TABLE.BIN
    let mut d = without_file();
    let v = Volume::mount(&mut d).unwrap();
    v.mkdir(&mut d, &mut [0; SECTOR], "SYSTEM", "TABLE.BIN").unwrap();
    let mut d = with_other_files(d);
    let image = d.d.clone();
    assert_eq!((query(&mut d, &flash), restore(&mut d, &flash)), (State::Differs, State::Differs));
    assert!(d.writes.is_empty() && d.d == image, "a directory is not removed");
    // read-only, hidden, system: of another size, the file stays
    for attr in [0x01u8, 0x02, 0x04] {
        let mut d = of_size(5000);
        let at = Volume::mount(&mut d).unwrap().lookup(&mut d, PATH).unwrap().unwrap().at as usize;
        d.d[at + 11] |= attr;
        let mut d = with_other_files(d);
        let (other, image) = (others(&mut d), d.d.clone());
        assert_eq!(restore(&mut d, &flash), State::Differs, "attribute {attr:#x}");
        assert_eq!(others(&mut d), other);
        assert!(d.writes.is_empty() && d.d == image, "attribute {attr:#x}: nothing is written");
    }
}

/// The made-up drive with two more files and these FAT entries (cluster, next) on top.
fn with_fat(entries: &[(u16, u16)]) -> MemDisk {
    let mut d = with_other_files(drive());
    for &(c, next) in entries {
        let at = 0x40000 + usize::from(c) * 3 / 2;
        let old = u16::from_le_bytes([d.d[at], d.d[at + 1]]);
        let new = if c % 2 == 1 { old & 0xF | next << 4 } else { old & 0xF000 | next };
        d.d[at..at + 2].copy_from_slice(&new.to_le_bytes());
    }
    d
}

/// A FAT that does not give the file exactly one cluster of its own: the restore gives it a new one
/// and frees nothing. Cluster 3 is the file's, clusters from 1000 on are free.
#[test]
fn a_broken_cluster_chain_is_left_and_the_file_gets_its_own_cluster() {
    const END: u16 = 0xFFF;
    let flash = area();
    let cases: [(&str, &[(u16, u16)]); 6] = [
        ("marked free", &[(3, 0)]),
        ("bad mark", &[(3, 0xFF7)]),
        ("two clusters", &[(3, 1000), (1000, END)]),
        ("a cycle", &[(3, 1000), (1000, 3)]),
        ("another chain ends in it", &[(1000, 3)]),
        ("another chain goes through it", &[(1000, 3), (3, 1001), (1001, END)]),
    ];
    for (what, entries) in cases {
        for size in [TABLE_BYTES, 100] {
            let mut d = with_fat(entries);
            let v = Volume::mount(&mut d).unwrap();
            let entry = v.lookup(&mut d, PATH).unwrap().unwrap();
            assert_eq!(entry.cluster, 3, "{what}: the FAT edits name the file's cluster");
            let at = entry.at as usize;
            d.d[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
            let (other, before) = (others(&mut d), d.d.clone());
            assert_eq!(query(&mut d, &flash), State::Differs, "{what}, {size} bytes");
            assert_eq!(restore(&mut d, &flash), State::Equal, "{what}, {size} bytes");
            assert!(is_restored(&file(&mut d, PATH).unwrap(), &flash), "{what}, {size} bytes");
            let e = v.lookup(&mut d, PATH).unwrap().unwrap();
            v.check_entry(&mut d, DIR, &e).unwrap();
            assert_eq!(others(&mut d), other, "{what}, {size} bytes");
            // Every link of the old chain and every byte of its clusters is unchanged.
            for &(c, next) in entries.iter().filter(|e| e.1 != 0) {
                let pair = 0x40000 + usize::from(c) * 3 / 2;
                let now = u16::from_le_bytes([d.d[pair], d.d[pair + 1]]) >> (c % 2 * 4) & 0xFFF;
                assert_eq!(now, next, "{what}, {size} bytes: cluster {c}");
                let data = 0x45000 + (usize::from(c) - 2) * SECTOR;
                assert!(d.d[data..data + SECTOR] == before[data..data + SECTOR], "{what}: {c}");
            }
            let writes = d.writes.len();
            assert_eq!(restore(&mut d, &flash), State::Equal);
            assert_eq!(d.writes.len(), writes, "{what}, {size} bytes: the chain is good now");
        }
    }
}

/// The made-up drive with the file linked to its own directory, which has the cluster 2, or with
/// `two` the clusters 2 and 1000: the entry starts at `first` and names `size` bytes. With `first`
/// 3, the file's own cluster leads to cluster 2.
fn linked_to_directory(two: bool, first: u16, size: u32) -> MemDisk {
    let links = [(3, if first == 3 { 2 } else { 0xFFF }), (2, 1000), (1000, 0xFFF)];
    let mut d = with_fat(if two { &links } else { &links[..1] });
    d.d[SYSTEM_CLUSTER.start + 998 * SECTOR..][..SECTOR].fill(0);
    let at = Volume::mount(&mut d).unwrap().lookup(&mut d, PATH).unwrap().unwrap().at as usize;
    d.d[at + 26..at + 28].copy_from_slice(&first.to_le_bytes());
    d.d[at + 28..at + 32].copy_from_slice(&size.to_le_bytes());
    d
}

/// The restore makes a whole file in a cluster of its own; of the directory only the file's entry
/// changes.
#[test]
fn a_file_linked_to_its_directory_leaves_the_directory_as_it_is() {
    let flash = area();
    for case in 0..12 {
        let (two, first) = (case % 2 == 1, if case / 2 % 2 == 0 { 2 } else { 3 });
        let size = [TABLE_BYTES, 5000, 9000][case / 4];
        let what = std::format!("two {two}, starts at {first}, {size} bytes");
        let mut d = linked_to_directory(two, first, size);
        let v = Volume::mount(&mut d).unwrap();
        let at = v.lookup(&mut d, PATH).unwrap().unwrap().at as usize;
        let (other, before) = (others(&mut d), d.d.clone());
        assert_eq!(query(&mut d, &flash), State::Differs, "{what}");
        assert_eq!(restore(&mut d, &flash), State::Equal, "{what}");
        assert!(is_restored(&file(&mut d, PATH).unwrap(), &flash), "{what}");
        assert_eq!(others(&mut d), other, "{what}");
        for i in SYSTEM_CLUSTER.filter(|i| !(at..at + 32).contains(i)) {
            assert_eq!(d.d[i], before[i], "{what}: directory byte {i:#x}");
        }
        for c in [2, 1000] {
            let link = |d: &[u8]| [d[0x40000 + c * 3 / 2], d[0x40001 + c * 3 / 2] & 0xF];
            assert_eq!(link(&d.d), link(&before), "{what}: link of the directory's cluster {c}");
        }
        let e = v.lookup(&mut d, PATH).unwrap().unwrap();
        v.check_entry(&mut d, DIR, &e).unwrap();
        let writes = d.writes.len();
        assert_eq!(restore(&mut d, &flash), State::Equal, "{what}");
        assert_eq!(d.writes.len(), writes, "{what}: the chain is good now");
    }
}

/// A second entry (a root file or a file of `SYSTEM`) that starts at the table's cluster keeps its
/// bytes: the restore writes the table into a cluster of its own.
#[test]
fn a_second_entry_at_the_cluster_of_the_table_keeps_its_bytes() {
    let flash = area();
    for (dir, twin) in [("", "TWIN.BIN"), ("SYSTEM", "SYSTEM/TWIN.BIN")] {
        let mut d = with_other_files(drive());
        let v = Volume::mount(&mut d).unwrap();
        let table = v.lookup(&mut d, PATH).unwrap().unwrap();
        let at = v.create_len(&mut d, &mut [0; SECTOR], dir, "TWIN.BIN", 3000).unwrap().at as usize;
        d.d[at + 26..at + 28].copy_from_slice(&table.cluster.to_le_bytes());
        let before = file(&mut d, twin);
        assert_eq!(query(&mut d, &flash), State::Differs, "{twin}");
        assert_eq!(restore(&mut d, &flash), State::Equal, "{twin}");
        assert!(is_restored(&file(&mut d, PATH).unwrap(), &flash), "{twin}");
        assert_eq!(file(&mut d, twin), before, "{twin}: bytes of the other file");
        let now = v.lookup(&mut d, PATH).unwrap().unwrap();
        assert!(now.cluster != table.cluster, "{twin}");
        let writes = d.writes.len();
        assert_eq!(restore(&mut d, &flash), State::Equal, "{twin}");
        assert_eq!(d.writes.len(), writes, "{twin}: the chain is good now");
    }
}

/// A restore that finds the file and the calibration unsound writes nothing: an erased or torn
/// master is never copied.
#[test]
#[expect(
    clippy::type_complexity,
    reason = "the tuple / closure type is the shape of one table row or callback, read once at this place; an alias used once only adds an indirection"
)]
fn an_unsound_calibration_writes_nothing() {
    let mut torn = area();
    torn[..2048].fill(0xFF);
    let drives: [(&str, fn() -> MemDisk, State); 4] = [
        ("no file", without_file, State::Missing),
        ("no SYSTEM", without_system, State::Missing),
        ("a file that differs", drive, State::Differs),
        ("a file of another size", || of_size(5000), State::Differs),
    ];
    for flash in [[0xFF; LEN], [0; LEN], torn] {
        assert!(!sound(&flash, GainCell::Factor));
        for (name, make, state) in drives {
            let mut d = make();
            let image = d.d.clone();
            assert_eq!(restore(&mut d, &flash), state, "{name}");
            assert_eq!(query(&mut d, &flash), state, "{name}");
            assert!(d.writes.is_empty() && d.d == image, "{name}: nothing is written");
        }
    }
}

/// A drive that is no volume, or a damaged one: no panic, nothing written outside the volume, and
/// where there is no volume nothing at all.
#[test]
fn a_garbage_drive_writes_nothing() {
    let flash = area();
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let noise: std::vec::Vec<u8> = (0..0x80_0000).map(|_| random() as u8).collect();
    for image in [std::vec![0xFF; 0x80_0000], std::vec![0; 0x80_0000], noise] {
        let mut d = MemDisk::new(image.clone());
        assert_eq!(
            (query(&mut d, &flash), restore(&mut d, &flash)),
            (State::NoVolume, State::NoVolume)
        );
        assert!(d.writes.is_empty() && d.d == image);
    }
    for round in 0..300 {
        let mut d = drive();
        for _ in 0..1 + round % 24 {
            let at = VOLUME + (random() % 0x8000) as usize;
            d.d[at] = random() as u8;
        }
        let image = d.d.clone();
        let _ = query(&mut d, &flash);
        assert!(d.writes.is_empty() && d.d == image, "round {round}: the query writes nothing");
        let _ = restore(&mut d, &flash);
        assert!(
            d.writes.iter().all(|&a| a as usize >= VOLUME),
            "round {round}: only the volume is written"
        );
        assert!(d.writes.len() < 20, "round {round}: {} sector writes", d.writes.len());
    }
}

/// Cut `restore` on `image` at every flash operation. The file is then equal, differing or missing,
/// never zeros that carry a right check value, every other file of the drive is unchanged, and the
/// next restore ends equal and writes nothing more.
fn cut_everywhere(name: &str, image: std::vec::Vec<u8>, flash: &[u8; LEN], least_ops: usize) {
    let start = Chip { d: image, ops: 0, read: (0, 0), cut: None, dead: false };
    let other = others(&mut start.clone());
    assert!(other[0].is_some() && other[1].is_some());
    let mut whole = start.clone();
    assert_eq!(restore(&mut whole, flash), State::Equal);
    assert!(whole.ops >= least_ops, "{name}: {} operations", whole.ops);
    let good = file(&mut whole, PATH).unwrap();
    assert!(is_restored(&good, flash));
    for cut in (0..whole.ops).flat_map(|k| [(k, 0), (k, 1), (k, 2)]) {
        let mut c = Chip { cut: Some(cut), ..start.clone() };
        assert_ne!(restore(&mut c, flash), State::Equal, "{name}: cut {cut:?} ends the run");
        (c.cut, c.dead) = (None, false);
        let _ = fat::recover(&mut c, &mut [0; SECTOR]);
        let state = query(&mut c, flash);
        assert!(
            matches!(state, State::Equal | State::Differs | State::Missing),
            "{name}: cut {cut:?} leaves {state:?}"
        );
        if let Some(f) = file(&mut c, PATH) {
            assert!(
                f.len() != SIZE || f[..CHECK].iter().any(|&b| b != 0),
                "{name}: cut {cut:?} leaves zeros the original firmware takes"
            );
        }
        assert_eq!(others(&mut c), other, "{name}: cut {cut:?}");
        assert_eq!(restore(&mut c, flash), State::Equal, "{name}: cut {cut:?}, second run");
        assert_eq!(file(&mut c, PATH).unwrap(), good, "{name}: cut {cut:?}");
        assert_eq!(others(&mut c), other, "{name}: cut {cut:?}, after the second run");
        let ops = c.ops;
        assert_eq!(restore(&mut c, flash), State::Equal);
        assert_eq!(c.ops, ops, "{name}: cut {cut:?}, third run writes nothing");
    }
}

#[test]
fn a_power_cut_at_every_operation_of_the_restore() {
    let flash = area();
    let mut bad_cal = with_other_files(drive());
    let mut f = file(&mut bad_cal, PATH).unwrap();
    f[MASTER_SHIFT + 9] ^= 4;
    put_file(&mut bad_cal, &f);
    let mut long = without_file();
    host_file(&mut long, "::SYSTEM/Table.bin", 3000);
    let cases = [
        ("no file", with_other_files(without_file()), 2),
        ("no SYSTEM", with_other_files(without_system()), 6),
        ("wrong check value", with_other_files(drive()), 2),
        ("calibration byte", bad_cal, 2),
        ("smaller", with_other_files(of_size(100)), 5),
        ("two clusters", with_other_files(of_size(5000)), 5),
        ("long name", with_other_files(long), 5),
        ("cluster marked free", with_fat(&[(3, 0)]), 5),
        ("shared chain", with_fat(&[(1000, 3), (3, 1001), (1001, 0xFFF)]), 5),
        ("starts at its directory", linked_to_directory(false, 2, TABLE_BYTES), 5),
        ("leads into its directory", linked_to_directory(true, 3, TABLE_BYTES), 5),
    ];
    for (name, d, least) in cases {
        cut_everywhere(name, d.d, &flash, least);
    }
}

/// Without the drive's leave (`Disk::table_open`) the lock of crate fat refuses the restore too.
#[test]
fn a_locked_drive_refuses_the_restore() {
    let mut d = drive();
    put_file(&mut d, &[0x11; SIZE]);
    let before = d.d.clone();
    assert_eq!(keep(&mut d, &mut [0; SECTOR], &area(), GainCell::Factor, true), State::Differs);
    assert!(d.d == before);
    assert_eq!(restore(&mut d, &area()), State::Equal);
}
