//! The drive as a PC formats it: `mkfs.fat` with its default cluster size and with 1, 2, 4 and 8
//! sectors per cluster, on the partition and on the whole drive. Each image is mounted, written,
//! read, compared with mtools, checked by fsck.fat.
use super::*;
use crate::test_support::Unlocked;

const VOL: usize = 0x3F000;
const TABLE_PATH: &str = "SYSTEM/TABLE.BIN";

/// The 8 MB drive after `mkfs.fat -S 4096 <args>` on its partition, or on the whole drive
/// (`whole`).
pub(crate) fn formatted(name: &str, whole: bool, args: &[&str]) -> Vec<u8> {
    let mut d = crate::test_drive::drive();
    let at = if whole { 0 } else { VOL };
    let p = tmp(name, &vec![0; d.len() - at]);
    let out = Command::new("mkfs.fat")
        .args(["-S", "4096"])
        .args(args)
        .arg(&p)
        .output()
        .expect("mkfs.fat (dosfstools) missing");
    assert!(out.status.success(), "mkfs.fat {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    d.splice(at.., std::fs::read(&p).unwrap());
    std::fs::remove_file(&p).unwrap();
    d
}

/// What the restore does on an empty drive: SYSTEM, TABLE.BIN and its content.
pub(crate) fn restore_table<D: Disk<Error = ()>>(m: &mut D) {
    let mut buf = [0u8; SECTOR];
    let v = Volume::mount(m).unwrap();
    v.mkdir(m, &mut buf, "", "SYSTEM").unwrap();
    let e = v.create_len(m, &mut buf, "SYSTEM", "TABLE.BIN", TABLE.len() as u32).unwrap();
    write_all(&mut Unlocked(m), &v, TABLE_PATH, &e, TABLE);
}

fn write_all<D: Disk<Error = ()>>(m: &mut D, v: &Volume, path: &str, e: &Entry, data: &[u8]) {
    for (i, part) in data.chunks(SECTOR).enumerate() {
        let mut block = [0u8; SECTOR];
        block[..part.len()].copy_from_slice(part);
        v.write_block_at(m, path, e, i as u32, &block).unwrap();
    }
}

/// Content that differs in every block.
fn content(seed: u8, len: usize) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(7).wrapping_add(seed) ^ (i / SECTOR) as u8).collect()
}

/// The file in pieces that fit neither a block nor a cluster.
fn read_all(m: &mut Mem, v: &Volume, path: &str) -> Vec<u8> {
    let e = v.lookup(m, path).unwrap().unwrap();
    let mut back = Vec::new();
    let mut part = [0u8; 5001];
    loop {
        match v.read(m, &e, back.len() as u32, &mut part).unwrap() {
            0 => return back,
            n => back.extend_from_slice(&part[..n]),
        }
    }
}

/// The TABLE.BIN a restore writes: read back by us and the PC, protected against a write and a
/// remove.
fn table_is_restored_and_protected(
    name: &str,
    vol: usize,
    m: &mut Mem,
    v: &Volume,
    buf: &mut [u8; SECTOR],
) {
    restore_table(m);
    assert_eq!(read_all(m, v, TABLE_PATH), TABLE);
    assert_eq!(mtype(name, &m.d[vol..], TABLE_PATH), TABLE);
    let t = v.lookup(m, TABLE_PATH).unwrap().unwrap();
    assert_eq!(v.write_block_at(m, TABLE_PATH, &t, 0, &[0; SECTOR]), Err(Error::Protected));
    assert_eq!(crate::test_support::remove_path(v, m, buf, TABLE_PATH), Err(Error::Protected));
    write_all(&mut Unlocked(&mut *m), v, TABLE_PATH, &t, TABLE);
}

/// Files that end inside a block, inside a cluster, fill one, are one byte more, or take several
/// clusters: the clusters
/// taken, the content read by us and by the PC, and a clean fsck.
fn files_of_every_length_are_read_back(
    name: &str,
    vol: usize,
    cluster: usize,
    m: &mut Mem,
    v: &Volume,
    buf: &mut [u8; SECTOR],
) {
    // ends inside the first block, inside a cluster, fills one, one byte more, several clusters
    let lens = [100, cluster - 1, cluster, cluster + 1, 2 * cluster + cluster / 2, 3 * cluster];
    for (i, &len) in lens.iter().enumerate() {
        let (file, data) = (format!("F{i}.BIN"), content(i as u8, len));
        let before = free_runs(m, v).0;
        let e = v.create_len(m, buf, "", &file, len as u32).unwrap();
        assert_eq!(
            before - free_runs(m, v).0,
            len.div_ceil(cluster) as u32,
            "{file}: clusters taken"
        );
        write_all(m, v, &file, &e, &data);
    }
    for (i, &len) in lens.iter().enumerate() {
        let (file, data) = (format!("F{i}.BIN"), content(i as u8, len));
        assert!(read_all(m, v, &file) == data, "{file} read");
        assert!(mtype(name, &m.d[vol..], &file) == data, "{file} read by the PC");
    }
    fsck_clean(name, &m.d[vol..]);
}

/// A file written by the PC with a long name, in clusters that need not follow each other.
fn pc_file_with_a_long_name_is_read(
    name: &str,
    vol: usize,
    cluster: usize,
    m: &mut Mem,
    v: &Volume,
    buf: &mut [u8; SECTOR],
) {
    crate::test_support::remove_path(v, m, buf, "F1.BIN").unwrap();
    crate::test_support::remove_path(v, m, buf, "F3.BIN").unwrap();
    let data = content(77, 5 * cluster + 9);
    let (img, src) = (tmp(name, &m.d[vol..]), tmp(&format!("{name}_src"), &data));
    let out = Command::new("mcopy")
        .arg("-i")
        .arg(&img)
        .arg(&src)
        .arg("::a file of the PC.txt")
        .output()
        .expect("mtools missing");
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    m.d.splice(vol.., std::fs::read(&img).unwrap());
    std::fs::remove_file(&img).unwrap();
    std::fs::remove_file(&src).unwrap();
    assert!(read_all(m, v, "AFILEO~1.TXT") == data, "the PC's file");
}

/// Replace of a file (same clusters, then more) and the log: append over a block and a cluster
/// border, then end the file.
fn replace_and_log_append_over_cluster_borders(
    name: &str,
    vol: usize,
    (sectors, cluster): (usize, usize),
    m: &mut Mem,
    v: &Volume,
    buf: &mut [u8; SECTOR],
) {
    let (e, old) = v.replace_len(m, buf, "F2.BIN", cluster as u32 - 5).unwrap();
    assert_eq!((e.size, old), (cluster as u32 - 5, 0));
    let (e, old) = v.replace_len(m, buf, "F2.BIN", cluster as u32 + 1).unwrap();
    assert!(old >= 2);
    v.free_chain(m, buf, old).unwrap();
    write_all(m, v, "F2.BIN", &e, &content(50, cluster + 1));
    let (_, blocks) = v.largest_free_run(m, buf).unwrap();
    assert_eq!(blocks, free_runs(m, v).1 * sectors as u32);
    let log = v.create_log(m, buf, "", "LOG.CSV", 20, &[]).unwrap();
    let rows = content(60, 2 * cluster + 700);
    let mut at = 0;
    for part in rows.chunks(3000) {
        v.append(m, buf, "", &log, at, part).unwrap();
        at += part.len() as u32;
    }
    assert_eq!(log.size, 20 * SECTOR as u32);
    v.shrink_file(m, buf, "", &log, at).unwrap();
    assert!(read_all(m, v, "LOG.CSV") == rows, "log");
    assert!(mtype(name, &m.d[vol..], "F2.BIN") == content(50, cluster + 1), "replaced file");
    fsck_clean(name, &m.d[vol..]);
}

/// A directory cluster is used to its last slot (as far as the drive has clusters for the files).
fn directory_cluster_is_used_to_its_last_slot(
    name: &str,
    vol: usize,
    (cluster, empty): (usize, u32),
    m: &mut Mem,
    v: &Volume,
    buf: &mut [u8; SECTOR],
) {
    let slots = cluster / ENTRY - 3; // '.', '..', TABLE.BIN
    let files = slots.min(empty as usize - 1);
    for i in 0..files {
        v.create_len(m, buf, "SYSTEM", &format!("N{i}"), 1).unwrap();
    }
    if files == slots {
        assert_eq!(v.create_len(m, buf, "SYSTEM", "MORE", 1), Err(Error::NoDirSpace));
    }
    let last = format!("SYSTEM/N{}", files - 1);
    assert_eq!(mtype(name, &m.d[vol..], &last).len(), 1);
    fsck_clean(name, &m.d[vol..]);
    crate::test_support::remove_path(v, m, buf, &last).unwrap();
    assert_eq!(v.lookup(m, &last), Ok(None));
    assert_eq!(read_all(m, v, TABLE_PATH), TABLE);
    fsck_clean(name, &m.d[vol..]);
}

fn works(name: &str, sectors: usize, args: &[&str]) {
    for whole in [false, true] {
        let name = format!("{name}_{whole}");
        let mut m = Mem::new(formatted(&name, whole, args));
        let vol = if whole { 0 } else { VOL };
        assert_eq!(m.d[vol + 13] as usize, sectors, "sectors per cluster");
        let v = Volume::mount(&mut m).unwrap();
        let cluster = sectors * SECTOR;
        let mut buf = [0u8; SECTOR];

        table_is_restored_and_protected(&name, vol, &mut m, &v, &mut buf);

        let empty = free_runs(&mut m, &v);
        files_of_every_length_are_read_back(&name, vol, cluster, &mut m, &v, &mut buf);
        pc_file_with_a_long_name_is_read(&name, vol, cluster, &mut m, &v, &mut buf);
        replace_and_log_append_over_cluster_borders(
            &name,
            vol,
            (sectors, cluster),
            &mut m,
            &v,
            &mut buf,
        );
        for file in ["F0.BIN", "F2.BIN", "F4.BIN", "F5.BIN", "AFILEO~1.TXT", "LOG.CSV"] {
            crate::test_support::remove_path(&v, &mut m, &mut buf, file).unwrap();
        }
        assert_eq!(free_runs(&mut m, &v), empty, "every cluster is free again");

        directory_cluster_is_used_to_its_last_slot(
            &name,
            vol,
            (cluster, empty.0),
            &mut m,
            &v,
            &mut buf,
        );
    }
}

#[test]
fn default_format() {
    works("default", 4, &[]);
}

#[test]
fn one_sector_per_cluster() {
    works("s1", 1, &["-s", "1"]);
}

#[test]
fn two_sectors_per_cluster() {
    works("s2", 2, &["-s", "2"]);
}

#[test]
fn four_sectors_per_cluster() {
    works("s4", 4, &["-s", "4"]);
}

#[test]
fn eight_sectors_per_cluster() {
    works("s8", 8, &["-s", "8"]);
}

/// A FAT of two sectors whose entries all lie in the first one; both copies are written.
#[test]
fn a_fat_longer_than_needed() {
    let mut d = crate::test_drive::drive();
    let table = VOL + SECTOR;
    // one FAT of 1 sector -> two of 2
    d.copy_within(table..0x80_0000 - 3 * SECTOR, table + 3 * SECTOR);
    let fat: Sector = d[table + 3 * SECTOR..][..SECTOR].try_into().unwrap();
    for (k, s) in [&fat, &[0; SECTOR], &fat, &[0; SECTOR]].into_iter().enumerate() {
        d[table + k * SECTOR..][..SECTOR].copy_from_slice(s);
    }
    (d[VOL + 16], d[VOL + 22]) = (2, 2);
    let mut m = Mem::new(d);
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(&mut m, &mut buf, "", "NEW.BIN", 9000).unwrap();
    write_all(&mut m, &v, "NEW.BIN", &e, &content(5, 9000));
    assert_eq!(read_all(&mut m, &v, TABLE_PATH), TABLE);
    assert!(mtype("fat2", &m.d[VOL..], "NEW.BIN") == content(5, 9000));
    fsck_clean("fat2", &m.d[VOL..]);
}

/// Every value of the sectors per cluster and of the FAT size: mounted or refused, never a panic,
/// and a mounted volume has an address for its last cluster.
#[test]
fn any_cluster_and_fat_size_is_mounted_or_refused() {
    let image = crate::test_drive::drive()[..VOL + SECTOR].to_vec();
    for spc in 0..=255u8 {
        for fat_sectors in [0, 1, 2, 3, 300, u16::MAX] {
            for total in [0, 1, 7, 1985, u32::from(u16::MAX), 0x10_0000, u32::MAX] {
                for fats in [0, 1, 2, 255] {
                    let mut m = Mem::new(image.clone());
                    let b = &mut m.d[VOL..];
                    (b[13], b[16], b[19], b[20]) = (spc, fats, 0, 0);
                    b[22..24].copy_from_slice(&fat_sectors.to_le_bytes());
                    b[32..36].copy_from_slice(&total.to_le_bytes());
                    match Volume::mount(&mut m) {
                        Ok(v) => {
                            assert!(spc.is_power_of_two() && fat_sectors > 0 && v.clusters > 0);
                            assert!(v.cluster_addr(v.clusters as u16 + 1) >= v.data);
                        }
                        Err(e) => {
                            assert!(matches!(e, Error::Unsupported | Error::NoVolume), "{e:?}");
                        }
                    }
                }
            }
        }
    }
}
