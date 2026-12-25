//! Host tests on a made-up image of the user drive (testdata/drive.rs, laid out like the device's
//! drive) and on mkfs.fat images; every written image is checked by fsck.fat -n and read back with
//! mtools (an independent FAT implementation).
use super::*;
use std::process::Command;

use crate::test_drive::record::TABLE;

use crate::test_support::MemDisk as Mem;

fn drive() -> Mem {
    Mem::new(crate::test_drive::drive())
}

fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("fat_test_{}_{name}.img", std::process::id()));
    std::fs::write(&p, bytes).unwrap();
    p
}

/// fsck.fat -n (read-only check) of the volume bytes; panics with its output on any error.
fn fsck_clean(name: &str, vol: &[u8]) {
    let p = tmp(name, vol);
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "fsck.fat {name}: {text}");
}

/// The file contents as mtools reads them.
fn mtype(name: &str, vol: &[u8], path: &str) -> Vec<u8> {
    let p = tmp(name, vol);
    let out = Command::new("mcopy")
        .arg("-n")
        .arg("-i")
        .arg(&p)
        .arg(format!("::{path}"))
        .arg("-")
        .output()
        .expect("mtools missing");
    std::fs::remove_file(&p).unwrap();
    assert!(out.status.success(), "mcopy {path}: {}", String::from_utf8_lossy(&out.stderr));
    out.stdout
}

fn pattern(seed: u8) -> Sector {
    let mut s = [0u8; SECTOR];
    for (i, b) in s.iter_mut().enumerate() {
        *b = (i as u8).wrapping_mul(7).wrapping_add(seed);
    }
    s
}

#[test]
fn mounts_the_unit_drive() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    assert_eq!(
        v,
        Volume {
            base: 0x3F000,
            fat: 0x40000,
            fats: 1,
            cluster_sectors: 1,
            root: 0x41000,
            root_entries: 512,
            data: 0x45000,
            clusters: 1979
        }
    );
    let sys = v.lookup(&mut m, "SYSTEM").unwrap().unwrap();
    assert!(sys.is_dir());
    assert_eq!(sys.cluster, 2);
    let t = v.lookup(&mut m, "/system/table.bin").unwrap().unwrap();
    assert_eq!((t.size, v.cluster_addr(t.cluster)), (2156, 0x46000)); // TABLE.BIN at 0x046000
    let mut b = vec![0u8; 3000];
    assert_eq!(v.read(&mut m, &t, 0, &mut b).unwrap(), 2156);
    assert_eq!(&b[..2156], TABLE);
    assert_eq!(v.read(&mut m, &t, 2000, &mut b[..100]).unwrap(), 100);
    assert_eq!(&b[..100], &TABLE[2000..2100]);
    assert_eq!(v.read(&mut m, &t, 3000, &mut b).unwrap(), 0);
    assert_eq!(v.lookup(&mut m, "SYSTEM/NONE.BIN"), Ok(None));
    assert_eq!(v.lookup(&mut m, "SYSTEM/TABLE.BIN/X"), Err(Error::NotADirectory));
    assert_eq!(v.lookup(&mut m, "SYSTEM/a long name.bin"), Err(Error::BadName));
    assert!(m.writes.is_empty());
    fsck_clean("drive", &m.d[0x3F000..]);
}

#[test]
fn create_and_rewrite_on_the_unit_drive() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create(&mut m, &mut buf, "SYSTEM", "nsetup.bin", 2).unwrap();
    assert_eq!((&e.name, e.size), (b"NSETUP  BIN", 2 * SECTOR as u32));
    assert_eq!(v.create(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 2), Err(Error::Exists));
    // FAT first, then the entry (power-loss order).
    assert_eq!(m.writes, vec![v.fat, e.at - (e.at - v.base) % SECTOR as u32]);
    for (i, seed) in [(0u32, 1u8), (1, 2)] {
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, i, &pattern(seed)).unwrap();
    }
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 2, &pattern(3)),
        Err(Error::OutOfRange)
    );
    let found = v.lookup(&mut m, "SYSTEM/NSETUP.BIN").unwrap().unwrap();
    assert_eq!(found, e);
    let mut back = vec![0u8; 2 * SECTOR];
    v.read(&mut m, &e, 0, &mut back).unwrap();
    assert_eq!(&back[..SECTOR], &pattern(1)[..]);
    assert_eq!(&back[SECTOR..], &pattern(2)[..]);
    let vol = &m.d[0x3F000..];
    fsck_clean("create", vol);
    assert_eq!(mtype("create", vol, "SYSTEM/NSETUP.BIN"), back);
    assert_eq!(mtype("create_t", vol, "SYSTEM/TABLE.BIN"), TABLE);
}

#[test]
fn rewrite_refuses_a_changed_entry() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 2).unwrap();
    let n = m.writes.len();
    // Host deletes the file (first name byte 0xE5).
    let saved = m.d[e.at as usize];
    m.d[e.at as usize] = 0xE5;
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(1)),
        Err(Error::Changed)
    );
    m.d[e.at as usize] = saved;
    // Host truncates the chain (second cluster freed: first cluster marked end of chain).
    let mut fat = vec![0u8; SECTOR];
    m.read(v.fat, &mut fat).unwrap();
    fat12_set(&mut fat, e.cluster, FAT12_EOC);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 1, &pattern(1)),
        Err(Error::Changed)
    );
    // The whole chain is checked: cluster 0 of a truncated file is refused too.
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(1)),
        Err(Error::Changed)
    );
    // Host links the file into a cycle (second cluster points back at the first).
    fat12_set(&mut fat, e.cluster, e.cluster + 1);
    fat12_set(&mut fat, e.cluster + 1, e.cluster);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(1)),
        Err(Error::Changed)
    );
    // Another path that does not resolve to this entry.
    fat12_set(&mut fat, e.cluster + 1, FAT12_EOC);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    assert_eq!(v.write_block_at(&mut m, "NSETUP.BIN", &e, 0, &pattern(1)), Err(Error::Changed));
    assert_eq!(m.writes.len(), n, "nothing written");
    v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(1)).unwrap();
}

/// A host quick format (FAT + root zeroed, data clusters untouched) leaves the old SYSTEM directory
/// cluster with the stale entry; a rewrite through the old Entry must write nothing.
#[test]
fn rewrite_refuses_after_a_quick_format() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 2).unwrap();
    // Same geometry: FAT reset to media + EOC of clusters 0/1, root area cleared.
    let mut fat = [0u8; SECTOR];
    fat[..3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    m.d[v.root as usize..v.data as usize].fill(0);
    let before = m.d.clone();
    let n = m.writes.len();
    // The stale entry itself still reads back unchanged (the old check passed it).
    let mut raw = [0u8; ENTRY];
    m.read(e.at, &mut raw).unwrap();
    assert_eq!(Entry::parse(e.at, &raw), e);
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(1)),
        Err(Error::Changed)
    );
    // Reformat as a superfloppy (other volume): refused by the volume compare.
    let bs = m.d[v.base as usize..v.base as usize + 512].to_vec();
    m.d[..512].copy_from_slice(&bs);
    assert_eq!(
        v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 1, &pattern(1)),
        Err(Error::Changed)
    );
    assert_eq!(m.writes.len(), n, "nothing written");
    assert!(m.d[512..] == before[512..], "no sector changed");
}

/// A full directory cluster linked to itself (no 0x00 end marker) ends the walk.
#[test]
fn self_linked_directory_is_bounded() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let d = v.mkdir(&mut m, &mut buf, "", "LOOP").unwrap();
    let a = v.cluster_addr(d.cluster) as usize;
    for k in 0..SECTOR / ENTRY {
        let e = Entry { at: 0, name: *b"FILLER  BIN", attr: 0x20, cluster: 0, size: 0 };
        m.d[a + k * ENTRY..a + (k + 1) * ENTRY].copy_from_slice(&e.encode());
    }
    let mut fat = vec![0u8; SECTOR];
    m.read(v.fat, &mut fat).unwrap();
    fat12_set(&mut fat, d.cluster, d.cluster);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    let t = std::time::Instant::now();
    let reads = |m: &mut Mem| {
        let mut n = 0;
        let r = v.walk_dir(m, Dir::Cluster(d.cluster), |_, _| {
            n += 1;
            Ok::<_, Error<()>>(None::<()>)
        });
        (r, n)
    };
    assert_eq!(reads(&mut m), (Ok(None), SECTOR / ENTRY), "self-link: one cluster walked");
    // A 3-cluster cycle (c -> x -> y -> c) ends too.
    let x = v.mkdir(&mut m, &mut buf, "", "X").unwrap().cluster;
    let y = v.mkdir(&mut m, &mut buf, "", "Y").unwrap().cluster;
    m.read(v.fat, &mut fat).unwrap();
    fat12_set(&mut fat, d.cluster, x);
    fat12_set(&mut fat, x, y);
    fat12_set(&mut fat, y, d.cluster);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    let (r, n) = reads(&mut m);
    assert!(r == Ok(None) && n <= 6 * SECTOR / ENTRY, "3-cycle walked {n} slots");
    fat12_set(&mut fat, d.cluster, d.cluster);
    m.d[v.fat as usize..v.fat as usize + SECTOR].copy_from_slice(&fat);
    assert_eq!(v.lookup(&mut m, "LOOP/NSETUP.BIN"), Ok(None));
    assert_eq!(v.create(&mut m, &mut buf, "LOOP", "NSETUP.BIN", 2), Err(Error::NoDirSpace));
    assert!(t.elapsed().as_secs() < 5, "bounded walk");
}

/// A partition start past 4 GB is no volume (no wrapped address).
#[test]
fn partition_past_4gb_is_no_volume() {
    let mut m = drive();
    m.d[446 + 8..446 + 12].copy_from_slice(&0x0010_0000u32.to_le_bytes());
    assert_eq!(Volume::mount(&mut m), Err(Error::NoVolume));
}

/// A PC that partitions the drive may put boot code that starts with a jump (GRUB: EB 63 90) in
/// front of the partition table: partition 0 is the volume all the same. The boot sector of a
/// whole-drive volume that is not supported stays Unsupported.
#[test]
fn boot_code_that_starts_with_a_jump_does_not_hide_partition_0() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    for jump in [[0xEB, 0x63, 0x90], [0xE9, 0x00, 0x01]] {
        m.d[..3].copy_from_slice(&jump);
        assert_eq!(Volume::mount(&mut m), Ok(v), "{jump:x?}");
    }
    m.d[446 + 4] = 0; // no partition: only the boot sector is left, without a usable geometry
    assert_eq!(Volume::mount(&mut m), Err(Error::Unsupported));
}

#[test]
fn superfloppy_mkdir_create_fsck_clean() {
    // A host reformat without a partition table: 8 MB, 4096 B sectors, 1 sector/cluster, FAT12, 1 FAT, 512 root entries.
    let p = std::env::temp_dir().join(format!("fat_test_{}_mkfs.img", std::process::id()));
    let st = Command::new("mkfs.fat")
        .args(["-C", "-F", "12", "-S", "4096", "-s", "1", "-f", "1", "-r", "512", "-n", "HDS"])
        .arg(&p)
        .arg("8000")
        .output()
        .expect("mkfs.fat (dosfstools) missing");
    assert!(st.status.success(), "{}", String::from_utf8_lossy(&st.stderr));
    let mut m = Mem::new(std::fs::read(&p).unwrap());
    std::fs::remove_file(&p).unwrap();
    let v = Volume::mount(&mut m).unwrap();
    assert_eq!(v.base, 0);
    let mut buf = [0u8; SECTOR];
    assert_eq!(v.lookup(&mut m, "SYSTEM"), Ok(None));
    let d = v.mkdir(&mut m, &mut buf, "", "SYSTEM").unwrap();
    assert!(d.is_dir());
    assert_eq!(v.mkdir(&mut m, &mut buf, "/", "system"), Err(Error::Exists));
    let e = v.create(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 2).unwrap();
    v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 0, &pattern(9)).unwrap();
    v.write_block_at(&mut m, "SYSTEM/NSETUP.BIN", &e, 1, &pattern(10)).unwrap();
    let f = v.create(&mut m, &mut buf, "", "SHOT1.BMP", 3).unwrap();
    assert_eq!(f.cluster, e.cluster + 2, "contiguous after NSETUP.BIN");
    for i in 0..3 {
        v.write_block_at(&mut m, "SHOT1.BMP", &f, i, &pattern(20 + i as u8)).unwrap();
    }
    fsck_clean("mkfs", &m.d);
    let got = mtype("mkfs", &m.d, "SYSTEM/NSETUP.BIN");
    assert_eq!(&got[..SECTOR], &pattern(9)[..]);
    assert_eq!(&got[SECTOR..], &pattern(10)[..]);
    assert_eq!(mtype("mkfs_b", &m.d, "SHOT1.BMP").len(), 3 * SECTOR);
    // No room: more clusters than the volume has.
    assert_eq!(v.create(&mut m, &mut buf, "", "BIG.BIN", v.clusters), Err(Error::NoSpace));
    // 2^20 blocks of 4096 bytes do not fit 32 bits (they wrapped to length 0); 0 blocks: no cluster
    let before = m.d.clone();
    assert_eq!(v.create(&mut m, &mut buf, "", "WRAP.BIN", 1 << 20), Err(Error::OutOfRange));
    assert_eq!(v.create(&mut m, &mut buf, "", "NONE.BIN", 0), Err(Error::OutOfRange));
    assert!(m.d == before, "nothing written");
}

#[test]
fn rejects_other_geometries_and_names() {
    let mut m = drive();
    m.d[0x3F000 + 11..0x3F000 + 13].copy_from_slice(&512u16.to_le_bytes());
    assert_eq!(Volume::mount(&mut m), Err(Error::Unsupported));
    let mut blank = Mem::new(vec![0xFF; 0x10000]);
    assert_eq!(Volume::mount(&mut blank), Err(Error::NoVolume));
    assert_eq!(name83("NSETUP.BIN"), Some(*b"NSETUP  BIN"));
    assert_eq!(name83("a"), Some(*b"A          "));
    for bad in ["", ".BIN", "TOOLONGNAME.BIN", "A.BINX", "A B.BIN", "A.B.C", "A*.BIN"] {
        assert_eq!(name83(bad), None, "{bad}");
    }
    let mut fat = [0u8; 9]; // clusters 2..5 = bytes 3..8
    for (c, v) in [(2u16, 0xABC), (3, 0x123), (4, 0xFFF), (5, 0x001)] {
        fat12_set(&mut fat, c, v);
    }
    assert_eq!([2, 3, 4, 5].map(|c| fat12_get(&fat, c)), [0xABC, 0x123, 0xFFF, 0x001]);
}

#[test]
fn create_len_sizes_the_file_in_bytes_in_the_root() {
    // Screenshot file: IMAGEn.BMP = 153,666 B -> 38 clusters, size field exact, last cluster writable, fsck clean.
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(&mut m, &mut buf, "", "image1.bmp", 153_666).unwrap();
    assert_eq!((&e.name, e.size), (b"IMAGE1  BMP", 153_666));
    v.write_block_at(&mut m, "IMAGE1.BMP", &e, 37, &pattern(7)).unwrap();
    assert_eq!(v.write_block_at(&mut m, "IMAGE1.BMP", &e, 38, &pattern(8)), Err(Error::OutOfRange));
    let mut back = vec![0u8; 153_666 - 37 * SECTOR];
    assert_eq!(v.read(&mut m, &e, 37 * SECTOR as u32, &mut back).unwrap(), back.len());
    assert_eq!(&back[..], &pattern(7)[..back.len()]);
    fsck_clean("create_len", &m.d[0x3F000..]);
}

#[test]
fn open_len_creates_a_missing_file_then_reuses_it() {
    // A missing IMAGEn.BMP must be created (lookup answers None), the second save reuses it.
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let (e, created) = v.open_len(&mut m, &mut buf, "IMAGE2.BMP", 153_666).unwrap();
    assert!(created);
    assert_eq!((&e.name, e.size), (b"IMAGE2  BMP", 153_666));
    let (e2, created2) = v.open_len(&mut m, &mut buf, "IMAGE2.BMP", 153_666).unwrap();
    assert_eq!((e2, created2), (e, false));
    // other size, or the same size with a read-only bit: never overwritten
    assert_eq!(v.open_len(&mut m, &mut buf, "IMAGE2.BMP", 1000), Err(Error::Exists));
    // a name in the root only: a path is BadName also when the file is there, an empty name too
    let sys = v.create(&mut m, &mut buf, "SYSTEM", "NSETUP.BIN", 2).unwrap();
    assert_eq!(v.open_len(&mut m, &mut buf, "SYSTEM/NSETUP.BIN", sys.size), Err(Error::BadName));
    assert_eq!(v.open_len(&mut m, &mut buf, "", 1000), Err(Error::BadName));
    let ro = Entry { attr: 0x21, ..e };
    let mut s = [0u8; SECTOR];
    let sector = ro.at - (ro.at - 0x3F000) % SECTOR as u32;
    m.read(sector, &mut s).unwrap();
    let o = (ro.at - sector) as usize;
    s[o + 11] = 0x21;
    m.write_sector(sector, &s).unwrap();
    assert_eq!(v.open_len(&mut m, &mut buf, "IMAGE2.BMP", 153_666), Err(Error::NotAPlainFile));
    assert_eq!(v.open_len(&mut m, &mut buf, "", 10), Err(Error::BadName));
    fsck_clean("open_len", &m.d[0x3F000..]);
}

#[test]
fn remove_frees_a_host_file_with_its_long_name() {
    // CSV export replace: a host-written waveform1.csv (long-name entry + 3 clusters) is removed fsck-clean, then recreated.
    let mut m = drive();
    let p = tmp("remove_in", &m.d[0x3F000..]);
    let src = std::env::temp_dir().join(format!("fat_test_{}_wave.csv", std::process::id()));
    std::fs::write(&src, vec![b'x'; 10_000]).unwrap();
    let out = Command::new("mcopy")
        .arg("-i")
        .arg(&p)
        .arg(&src)
        .arg("::waveform1.csv")
        .output()
        .expect("mtools missing");
    assert!(out.status.success(), "mcopy: {}", String::from_utf8_lossy(&out.stderr));
    let img = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    std::fs::remove_file(&src).unwrap();
    m.d.truncate(0x3F000);
    m.d.extend_from_slice(&img);
    let v = Volume::mount(&mut m).unwrap();
    let lfn = |m: &Mem| {
        (0..512)
            .filter(|i| {
                m.d[(v.root + i * 32) as usize] != 0xE5
                    && m.d[(v.root + i * 32 + 11) as usize] == 0x0F
            })
            .count()
    };
    assert!(lfn(&m) >= 1, "mtools wrote a long-name entry");
    let before = mtype("remove_before", &m.d[0x3F000..], "WAVEFO~1.CSV");
    assert_eq!(before.len(), 10_000);
    let mut buf = [0u8; SECTOR];
    v.remove(&mut m, &mut buf, "WAVEFO~1.CSV").unwrap();
    assert_eq!(lfn(&m), 0, "long-name entries deleted with the file");
    assert_eq!(v.lookup(&mut m, "WAVEFO~1.CSV"), Ok(None));
    fsck_clean("remove", &m.d[0x3F000..]);
    assert_eq!(v.remove(&mut m, &mut buf, "WAVEFO~1.CSV"), Err(Error::NotFound));
    let (e, created) = v.open_len(&mut m, &mut buf, "WAVEFO~1.CSV", 5_000).unwrap();
    assert!(created && e.size == 5_000);
    fsck_clean("remove_recreate", &m.d[0x3F000..]);
}

/// `remove` with a path (`settings::table::keep` replaces SYSTEM/TABLE.BIN of another size): a host-written file with a
/// long name in the sub directory goes with its long-name entries, fsck-clean, and nothing around it changes.
#[test]
fn remove_in_a_sub_directory_with_a_long_name() {
    let mut m = drive();
    let p = tmp("remove_sub", &m.d[0x3F000..]);
    let src = std::env::temp_dir().join(format!("fat_test_{}_sub.csv", std::process::id()));
    std::fs::write(&src, vec![b'y'; 6_000]).unwrap();
    let out = Command::new("mcopy")
        .arg("-i")
        .arg(&p)
        .arg(&src)
        .arg("::SYSTEM/waveform1.csv")
        .output()
        .expect("mtools missing");
    assert!(out.status.success(), "mcopy: {}", String::from_utf8_lossy(&out.stderr));
    let img = std::fs::read(&p).unwrap();
    std::fs::remove_file(&p).unwrap();
    std::fs::remove_file(&src).unwrap();
    m.d.truncate(0x3F000);
    m.d.extend_from_slice(&img);
    let v = Volume::mount(&mut m).unwrap();
    let dir = v.lookup(&mut m, "SYSTEM").unwrap().unwrap().cluster as usize;
    let lfn = |m: &Mem| {
        let at = v.data as usize + (dir - 2) * SECTOR;
        (0..SECTOR / 32)
            .filter(|i| m.d[at + i * 32] != 0xE5 && m.d[at + i * 32 + 11] == 0x0F)
            .count()
    };
    assert!(lfn(&m) >= 1, "mtools wrote a long-name entry in the sub directory");
    let table = mtype("remove_sub_table", &m.d[0x3F000..], "SYSTEM/TABLE.BIN");
    let mut buf = [0u8; SECTOR];
    v.remove(&mut m, &mut buf, "SYSTEM/WAVEFO~1.CSV").unwrap();
    assert_eq!(lfn(&m), 0, "long-name entries deleted with the file");
    assert_eq!(v.lookup(&mut m, "SYSTEM/WAVEFO~1.CSV"), Ok(None));
    assert_eq!(
        mtype("remove_sub_after", &m.d[0x3F000..], "SYSTEM/TABLE.BIN"),
        table,
        "the neighbour is untouched"
    );
    fsck_clean("remove_sub", &m.d[0x3F000..]);
    assert_eq!(v.remove(&mut m, &mut buf, "SYSTEM/WAVEFO~1.CSV"), Err(Error::NotFound));
    assert_eq!(
        v.remove(&mut m, &mut buf, "SYSTEM"),
        Err(Error::NotAPlainFile),
        "a directory is not removed"
    );
}

/// A file in the first entry of a second directory cluster: the walk back over long-name entries stops at the cluster
/// start. The 32 bytes in front of it (the end of the previous sector, here the data of TABLE.BIN) look like a long-name
/// entry and must not be marked deleted.
#[test]
fn remove_stops_at_the_start_of_a_directory_cluster() {
    let mut m = drive();
    // FAT12: SYSTEM = clusters 2, 4; the new file's data = cluster 5 (the entry of cluster n is at byte n * 3 / 2)
    m.d[0x40003..0x40009].copy_from_slice(&[0x04, 0xF0, 0xFF, 0xFF, 0xFF, 0xFF]);
    let mut e = [0u8; 32];
    e[..11].copy_from_slice(b"LATER   TXT");
    e[11] = 0x20;
    e[26] = 5;
    e[28..].copy_from_slice(&100u32.to_le_bytes());
    m.d[0x47000..0x47020].copy_from_slice(&e);
    for at in (0x45060..0x46000).step_by(32) {
        m.d[at] = 0xE5; // the first cluster of SYSTEM is full: no entry of 0 ends the directory
    }
    m.d[0x46FE0] = 0x41; // looks like the last long-name entry of a name
    m.d[0x46FEB] = 0x0F;
    let tail = m.d[0x46FE0..0x47000].to_vec();
    let v = Volume::mount(&mut m).unwrap();
    assert_eq!(
        v.lookup(&mut m, "SYSTEM/LATER.TXT").unwrap().map(|e| (e.at, e.cluster)),
        Some((0x47000, 5))
    );
    let mut buf = [0u8; SECTOR];
    v.remove(&mut m, &mut buf, "SYSTEM/LATER.TXT").unwrap();
    assert_eq!(m.d[0x47000], 0xE5);
    assert_eq!(m.d[0x46FE0..0x47000], tail[..], "the data in front is not an entry of the file");
    assert_eq!(v.lookup(&mut m, "SYSTEM/LATER.TXT"), Ok(None));
    assert_eq!(
        m.d[0x40007..0x40009],
        [0x0F, 0x00],
        "cluster 4 stays the end of SYSTEM, cluster 5 is free"
    );
}

#[test]
fn replace_len_reuses_the_chain_or_keeps_the_old_file_until_the_new_chain_is_in() {
    // CSV export replace: same cluster count = entry + chain reused (one directory-sector write, no FAT write); another
    // count = new chain first, entry repointed, old chain freed by free_chain (a later step); full drive = old file intact.
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let (e0, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    assert_eq!((old, e0.size), (0, 10_000), "missing name = create");
    fsck_clean("replace_create", &m.d[0x3F000..]);
    m.writes.clear();
    let (e1, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 9_000).unwrap();
    assert_eq!(
        (old, e1.cluster, e1.at, e1.size),
        (0, e0.cluster, e0.at, 9_000),
        "3 clusters both: reused"
    );
    assert_eq!(m.writes.len(), 1, "one directory-sector write: {:x?}", m.writes);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e1)));
    v.check_file(&mut m, "WAVE1.CSV", &e1).unwrap();
    fsck_clean("replace_reuse", &m.d[0x3F000..]);
    let (e2, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, e0.cluster, "5 clusters: new chain, old returned");
    assert_ne!(e2.cluster, e0.cluster);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e2)));
    v.check_file(&mut m, "WAVE1.CSV", &e2).unwrap();
    v.free_chain(&mut m, &mut buf, old).unwrap();
    fsck_clean("replace_new_chain", &m.d[0x3F000..]);
    // Full: a size larger than the drive -> NoSpace, the old file unchanged.
    let huge = (v.clusters + 1) * SECTOR as u32;
    assert_eq!(v.replace_len(&mut m, &mut buf, "WAVE1.CSV", huge), Err(Error::NoSpace));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e2)));
    v.check_file(&mut m, "WAVE1.CSV", &e2).unwrap();
    fsck_clean("replace_full", &m.d[0x3F000..]);
    // A directory under the name is never replaced.
    v.mkdir(&mut m, &mut buf, "", "WAVE2.CSV").unwrap();
    assert_eq!(
        v.replace_len(&mut m, &mut buf, "WAVE2.CSV", 100).map(|_| ()),
        Err(Error::NotAPlainFile)
    );
}

/// (free clusters, longest contiguous free run) of the volume's FAT.
fn free_runs(m: &mut Mem, v: &Volume) -> (u32, u32) {
    let mut fat = [0u8; SECTOR];
    m.read(v.fat, &mut fat).unwrap();
    let (mut total, mut run, mut longest) = (0, 0, 0);
    for c in 2..v.clusters + 2 {
        if fat12_get(&fat, c as u16) == 0 {
            (total, run) = (total + 1, run + 1);
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    (total, longest)
}

/// A whole-record K32 CSV (~460 KB) on a drive without room for it: replace_len answers NoSpace
/// before any write (0 sector writes), the old WAVE1.CSV and the FAT byte for byte as before. Both a drive with fewer
/// free clusters than the file needs and one with enough free clusters but no contiguous run of them (alloc is
/// contiguous first-fit: the export needs one free run).
#[test]
fn replace_len_without_room_for_a_k32_export_writes_nothing() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let len = 460_000u32;
    let need = len.div_ceil(SECTOR as u32);
    // the old export: 3 written clusters
    let (old, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    for i in 0..3 {
        v.write_block_at(&mut m, "WAVE1.CSV", &old, i, &pattern(40 + i as u8)).unwrap();
    }
    let old_bytes = mtype("d8_old", &m.d[0x3F000..], "WAVE1.CSV");
    let refuse = |m: &mut Mem, what: &str| {
        let before = m.d.clone();
        m.writes.clear();
        let mut buf = [0u8; SECTOR];
        assert_eq!(v.replace_len(m, &mut buf, "WAVE1.CSV", len), Err(Error::NoSpace), "{what}");
        assert!(m.writes.is_empty(), "{what}: sector writes {:x?}", m.writes);
        assert!(m.d == before, "{what}: drive bytes changed");
        assert_eq!(v.lookup(m, "WAVE1.CSV"), Ok(Some(old)), "{what}");
        v.check_file(m, "WAVE1.CSV", &old).unwrap();
        assert_eq!(
            mtype("d8_kept", &m.d[0x3F000..], "WAVE1.CSV"),
            old_bytes,
            "{what}: old file bytes"
        );
    };
    // (a) fewer free clusters than the file needs
    let (total, longest) = free_runs(&mut m, &v);
    assert_eq!(total, longest, "the drive's free space is one run");
    v.create(&mut m, &mut buf, "", "FILL.BIN", total - (need - 1)).unwrap();
    assert_eq!(free_runs(&mut m, &v), (need - 1, need - 1));
    refuse(&mut m, "fewer free clusters");
    fsck_clean("d8_full", &m.d[0x3F000..]);
    // (b) enough free clusters, no run of `need`: two runs of need - 1 behind one-cluster files
    v.remove(&mut m, &mut buf, "FILL.BIN").unwrap();
    for (name, clusters) in
        [("F1.BIN", need - 1), ("G1.BIN", 1), ("F2.BIN", need - 1), ("G2.BIN", 1)]
    {
        v.create(&mut m, &mut buf, "", name, clusters).unwrap();
    }
    let (rest, _) = free_runs(&mut m, &v);
    v.create(&mut m, &mut buf, "", "FILL.BIN", rest).unwrap();
    v.remove(&mut m, &mut buf, "F1.BIN").unwrap();
    v.remove(&mut m, &mut buf, "F2.BIN").unwrap();
    let (free, run) = free_runs(&mut m, &v);
    assert!(free >= need && run < need, "free {free} longest {run} need {need}");
    refuse(&mut m, "fragmented");
    fsck_clean("d8_frag", &m.d[0x3F000..]);
}

/// A CSV export can end early while the drive is refused (MSC transfer: fw `disk.lend` = None).
/// Abandoned there, it would leave a full-size WAVE1.CSV over stale clusters (and, from the Free step,
/// the replaced file's chain as lost clusters). So the export keeps a `Partial` and removes it in a
/// later granted lend: refused passes write nothing, the granted one leaves no file,
/// every cluster free again, fsck clean. A file the host put under the name meanwhile is kept; another volume is not
/// written.
#[test]
fn abort_with_refused_lend_leaves_no_file() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let (free0, _) = free_runs(&mut m, &v);
    // one export pass of the pending removal: `granted` = the fw's lend outcome
    let pass = |m: &mut Mem, granted: bool, p: &Partial| -> Option<()> {
        let mut buf = [0u8; SECTOR];
        granted.then(|| p.remove(m, &mut buf, "WAVE1.CSV").unwrap())
    };
    // an earlier export (3 clusters written)
    let (e0, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    for i in 0..3 {
        v.write_block_at(&mut m, "WAVE1.CSV", &e0, i, &pattern(60 + i as u8)).unwrap();
    }
    // (a) Free step: a new export of another size = new chain, the old chain not yet freed; record changes, refused
    let (e1, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, e0.cluster);
    let p = Partial { volume: v, entry: e1, old };
    for _ in 0..3 {
        m.writes.clear();
        assert_eq!(pass(&mut m, false, &p), None);
        assert!(m.writes.is_empty(), "refused pass wrote {:x?}", m.writes);
    }
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e1)), "pending: the old code's end state");
    assert_eq!(pass(&mut m, true, &p), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None));
    assert_eq!(free_runs(&mut m, &v).0, free0, "old and new chain freed");
    fsck_clean("d5_free", &m.d[0x3F000..]);
    // (b) Write step: 2 of 5 clusters written (old = 0), refused, then granted
    let (e2, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, 0);
    for i in 0..2 {
        v.write_block_at(&mut m, "WAVE1.CSV", &e2, i, &pattern(70 + i as u8)).unwrap();
    }
    let p = Partial { volume: v, entry: e2, old };
    assert_eq!(pass(&mut m, false, &p), None);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e2)));
    assert_eq!(pass(&mut m, true, &p), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None));
    assert_eq!(free_runs(&mut m, &v).0, free0);
    fsck_clean("d5_write", &m.d[0x3F000..]);
    // (c) the host replaced the partial file before the granted lend: its file stays; the old chain
    // is not freed, because it may be referenced again
    // (`partial_remove_frees_old_only_with_its_own_entry...`): 3 lost clusters
    let (e3, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
    let (e4, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
    assert_eq!(old, e3.cluster);
    v.remove(&mut m, &mut buf, "WAVE1.CSV").unwrap();
    let host = v.create_len(&mut m, &mut buf, "", "WAVE1.CSV", 5_000).unwrap();
    assert_ne!((host.cluster, host.size), (e4.cluster, e4.size));
    assert_eq!(pass(&mut m, true, &Partial { volume: v, entry: e4, old }), Some(()));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(host)), "host file kept");
    assert_eq!(
        free_runs(&mut m, &v).0,
        free0 - 2 - 3,
        "the host file's 2 clusters in use + the 3 lost ones of `old`"
    );
    fsck_lost("d5_host", &m.d[0x3F000..], 3);
    // (d) another volume (host reformat): nothing written
    let other = Partial { volume: Volume { clusters: v.clusters - 1, ..v }, entry: host, old: 0 };
    m.writes.clear();
    assert_eq!(pass(&mut m, true, &other), Some(()));
    assert!(m.writes.is_empty(), "{:x?}", m.writes);
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(host)));
}

/// C28-4 / C28-5: `Partial::remove` frees `old` only while the export's entry is still the one on the drive. A host
/// reformat (same geometry: the same `Volume`) with files that took `old`'s clusters is not written at all; and when
/// freeing `old` fails the entry is removed all the same (no full-size file of stale clusters), the error returned.
#[test]
fn partial_remove_frees_old_only_with_its_own_entry_and_removes_the_entry_when_freeing_old_fails() {
    let mut buf = [0u8; SECTOR];
    let exported = || {
        let mut m = drive();
        let v = Volume::mount(&mut m).unwrap();
        let mut buf = [0u8; SECTOR];
        let (e0, _) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 10_000).unwrap();
        let (e1, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", 20_000).unwrap();
        assert_eq!(old, e0.cluster);
        (m, v, Partial { volume: v, entry: e1, old })
    };
    // (a) the host reformats and writes files that take the clusters of `old`: nothing of ours is written
    let (mut m, v, p) = exported();
    m.d = crate::test_drive::drive();
    let host = v.create_len(&mut m, &mut buf, "", "HOST.BIN", 8 * SECTOR as u32).unwrap();
    assert!((host.cluster..host.cluster + 8).contains(&p.old), "the host file holds `old`");
    let image = m.d.clone();
    m.writes.clear();
    assert_eq!(p.remove(&mut m, &mut buf, "WAVE1.CSV"), Ok(()));
    assert!(m.writes.is_empty() && m.d == image, "wrote {:x?}", m.writes);
    // (b) freeing `old` fails (the first FAT write): the entry and its chain are removed all the same, the error comes back
    let (mut m, v, p) = exported();
    m.writes.clear();
    m.cut = Some((0, 0));
    assert_eq!(p.remove(&mut m, &mut buf, "WAVE1.CSV"), Err(Error::Disk(())));
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(None), "no full-size file of stale clusters");
}

/// fsck.fat -n of a state with exactly `n` lost (unreferenced, allocated) clusters and nothing else wrong: the
/// by-design window between `replace_len` (new chain in, old chain unreferenced) and `free_chain(old)`.
fn fsck_lost(name: &str, vol: &[u8], n: u32) {
    let p = tmp(name, vol);
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(
        text.contains(&format!("Reclaimed {n} unused clusters")),
        "fsck.fat {name}: expected {n} lost clusters: {text}"
    );
    assert!(
        !text.contains("Dirty bit")
            && !text.contains("differ")
            && !text.contains("Bad")
            && !text.contains("lost cluster chain"),
        "fsck.fat {name}: {text}"
    );
}

/// The fw save path replayed on the drive image with
/// IMAGE1.BMP (153666 B) present. Call order as the `files` crate's CSV save: Step::Open = `replace_len`, Step::Free = `free_chain(old)`
/// when old >= 2, Step::Write = `write_block_at` per cluster, abort = `Partial::remove` (Write: old = 0; Free: the old chain).
/// WAVE1.CSV sizes 398079, 804934, 193717, 231322 (each a different cluster count = new chain, old freed), then a WAVE2.CSV
/// abort from the Write step and one from the Free step. fsck.fat clean after every step; at the end the free-cluster count
/// = start - the clusters of the live files (IMAGE1.BMP + the last WAVE1.CSV).
#[test]
fn replay_fw_save_path_fsck_clean() {
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let cl = |len: u32| len.div_ceil(SECTOR as u32);
    let (free0, _) = free_runs(&mut m, &v);
    // IMAGE1.BMP: created here when the drive lacks it
    if v.lookup(&mut m, "IMAGE1.BMP") == Ok(None) {
        let e = v.create_len(&mut m, &mut buf, "", "IMAGE1.BMP", 153_666).unwrap();
        for i in 0..cl(153_666) {
            v.write_block_at(&mut m, "IMAGE1.BMP", &e, i, &pattern(i as u8)).unwrap();
        }
    }
    let e = v.lookup(&mut m, "IMAGE1.BMP").unwrap().unwrap();
    assert_eq!(e.size, 153_666);
    let image = cl(153_666);
    assert_eq!(image, 38);
    let (free_img, _) = free_runs(&mut m, &v);
    assert_eq!(free0 - free_img, image, "IMAGE1.BMP was created here (38 clusters)");
    fsck_clean("d7_image1", &m.d[0x3F000..]);
    // the four WAVE1.CSV exports: Open, Free (when a chain is replaced), Write all clusters, fsck clean after each step
    let mut prev = 0u32;
    for (n, len) in [398_079u32, 804_934, 193_717, 231_322].into_iter().enumerate() {
        let (e, old) = v.replace_len(&mut m, &mut buf, "WAVE1.CSV", len).unwrap();
        assert_eq!(e.size, len);
        assert_eq!(old != 0, prev != 0, "export {n}: a replaced file hands back its chain");
        if old >= 2 {
            // by design (replace_len doc): the replaced chain has no entry until the Free step = lost clusters only
            fsck_lost("d7_open", &m.d[0x3F000..], cl(prev));
        } else {
            fsck_clean("d7_open", &m.d[0x3F000..]);
        }
        if old >= 2 {
            v.free_chain(&mut m, &mut buf, old).unwrap();
            fsck_clean("d7_free", &m.d[0x3F000..]);
        }
        for i in 0..cl(len) {
            v.write_block_at(
                &mut m,
                "WAVE1.CSV",
                &e,
                i,
                &pattern(((n as u8) << 4) | (i as u8 & 15)),
            )
            .unwrap();
            if i == 0 || i + 1 == cl(len) {
                fsck_clean("d7_write", &m.d[0x3F000..]);
            }
        }
        assert_eq!(
            free_runs(&mut m, &v).0,
            free_img - cl(len),
            "export {n}: only the new chain in use"
        );
        assert_eq!(v.lookup(&mut m, "WAVE1.CSV"), Ok(Some(e)));
        prev = len;
    }
    // WAVE2.CSV abort from the Write step: new file (old = 0), 5 of 98 clusters written, Partial::remove
    let (e, old) = v.replace_len(&mut m, &mut buf, "WAVE2.CSV", 398_079).unwrap();
    assert_eq!(old, 0);
    for i in 0..5 {
        v.write_block_at(&mut m, "WAVE2.CSV", &e, i, &pattern(90 + i as u8)).unwrap();
    }
    fsck_clean("d7_w2_write_before", &m.d[0x3F000..]);
    Partial { volume: v, entry: e, old }.remove(&mut m, &mut buf, "WAVE2.CSV").unwrap();
    assert_eq!(v.lookup(&mut m, "WAVE2.CSV"), Ok(None));
    fsck_clean("d7_w2_write_abort", &m.d[0x3F000..]);
    // WAVE2.CSV abort from the Free step: a complete export (57 clusters), then a new one of another size (new chain,
    // old chain not yet freed); Partial::remove frees old + new
    let (e, _) = v.replace_len(&mut m, &mut buf, "WAVE2.CSV", 231_322).unwrap();
    for i in 0..cl(231_322) {
        v.write_block_at(&mut m, "WAVE2.CSV", &e, i, &pattern(120 + i as u8)).unwrap();
    }
    fsck_clean("d7_w2_full", &m.d[0x3F000..]);
    let (e, old) = v.replace_len(&mut m, &mut buf, "WAVE2.CSV", 193_717).unwrap();
    assert!(old >= 2);
    fsck_lost("d7_w2_free_before", &m.d[0x3F000..], cl(231_322)); // the old chain, no entry yet
    Partial { volume: v, entry: e, old }.remove(&mut m, &mut buf, "WAVE2.CSV").unwrap();
    assert_eq!(v.lookup(&mut m, "WAVE2.CSV"), Ok(None));
    fsck_clean("d7_w2_free_abort", &m.d[0x3F000..]);
    // end state: free = start - live clusters (IMAGE1.BMP + WAVE1.CSV of 231322 B)
    let live = image + cl(231_322);
    assert_eq!(
        free_runs(&mut m, &v).0,
        free0 - live,
        "free clusters = start {free0} - live {live}"
    );
    assert_eq!(v.lookup(&mut m, "WAVE1.CSV").unwrap().unwrap().size, 231_322);
}

#[test]
fn log_file_helpers() {
    // name83_text reverses name83
    let mut t = [0u8; 12];
    for s in ["LOG1.CSV", "A.B", "NOEXT", "ABCDEFGH.XYZ"] {
        assert_eq!(name83_text(&name83(s).unwrap(), &mut t), s);
    }
    let mut m = drive();
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let (_, run) = v.largest_free_run(&mut m, &mut buf).unwrap();
    let e = v.create_log(&mut m, &mut buf, "", "LOG1.CSV", 4, &[b'a'; 100]).unwrap();
    assert_eq!(e.size, 4 * SECTOR as u32);
    assert_eq!(v.largest_free_run(&mut m, &mut buf).unwrap().1, run - 4);
    // append across a cluster boundary keeps the bytes before, leaves the rest of the cluster
    // erased
    v.append(&mut m, &mut buf, "", &e, 100, &[b'a'; 3900]).unwrap();
    v.append(&mut m, &mut buf, "", &e, 4000, &[b'b'; 200]).unwrap();
    assert_eq!(
        v.append(&mut m, &mut buf, "", &e, 4 * SECTOR as u32 - 10, &[0; 11]),
        Err(Error::OutOfRange)
    );
    let mut back = vec![0u8; 2 * SECTOR];
    v.read(&mut m, &e, 0, &mut back).unwrap();
    assert!(back[..4000].iter().all(|&b| b == b'a') && back[4000..4200].iter().all(|&b| b == b'b'));
    assert!(back[4200..].iter().all(|&b| b == 0xFF));
    // a host-changed entry: shrink refused, nothing written
    let n = m.writes.len();
    let stale = Entry { size: 3 * SECTOR as u32, ..e };
    assert_eq!(v.shrink_file(&mut m, &mut buf, "", &stale, 10), Err(Error::Changed));
    assert_eq!(v.shrink_file(&mut m, &mut buf, "", &e, e.size + 1), Err(Error::OutOfRange));
    assert_eq!(m.writes.len(), n);
    let s = v.shrink_file(&mut m, &mut buf, "", &e, 4200).unwrap();
    assert_eq!((s.cluster, s.size), (e.cluster, 4200));
    assert_eq!(m.writes[n..], [e.at - (e.at - v.base) % SECTOR as u32, v.fat]); // entry first, then the FAT
    assert_eq!(v.largest_free_run(&mut m, &mut buf).unwrap().1, run - 2);
    let vol = &m.d[0x3F000..];
    fsck_clean("log", vol);
    assert_eq!(mtype("log", vol, "LOG1.CSV"), back[..4200]);
}

#[path = "tests_clusters.rs"]
pub(crate) mod clusters;
