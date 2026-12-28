//! `Volume::remove` of a file whose long-name entries cross a directory sector makes two
//! directory-sector writes (then the FAT). Power cut after every write of it: what a mount, the
//! lookup, a new file of the name, mtools (a PC's view) and fsck.fat make of the drive.
use super::*;
use std::process::Command;

use crate::test_support::MemDisk as Mem;

/// Fails every write from number `left` on without touching the drive (a cut between whole sector
/// writes).
struct CutAfter<'a> {
    m: &'a mut Mem,
    left: usize,
}

impl Disk for CutAfter<'_> {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.m.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        if self.left == 0 {
            return Err(());
        }
        self.left -= 1;
        self.m.write_sector(addr, data)
    }
}

const LFN_NAME: &str = "waveform of channel one.csv"; // 27 characters = 3 long-name entries
const SHORT: &str = "WAVEFO~1.CSV";

/// The drive with `SHORT` (10 000 bytes, 3 clusters) whose three long-name entries start `lfn_in_a`
/// entries before the end of the first of two directory sectors; the short entry follows them.
/// Returns the drive and the slot of the first long-name entry.
fn drive_with_long_file(lfn_in_a: u32) -> (Mem, u32) {
    let mut m = Mem::new(crate::test_drive::drive());
    let v = Volume::mount(&mut m).unwrap();
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(&mut m, &mut buf, "", SHORT, 10_000).unwrap();
    let per = (SECTOR / ENTRY) as u32;
    let first = v.root + (per - lfn_in_a) * ENTRY as u32;
    let short_at = first + 3 * ENTRY as u32;
    let short: [u8; ENTRY] = m.d[e.at as usize..e.at as usize + ENTRY].try_into().unwrap();
    // the entries before the file become deleted ones: the end marker stays behind the new slot
    for at in (v.root..first).step_by(ENTRY) {
        if m.d[at as usize] == 0 {
            m.d[at as usize] = FREE;
        }
    }
    m.d[e.at as usize] = FREE;
    let sum =
        short[..11].iter().fold(0u8, |s, &c| (s >> 1).wrapping_add((s & 1) << 7).wrapping_add(c));
    let units: Vec<u16> =
        LFN_NAME.encode_utf16().chain([0]).chain(std::iter::repeat(0xFFFF)).take(39).collect();
    for n in 0..3usize {
        let seq = 3 - n; // on the drive the last part comes first
        let mut l = [0u8; ENTRY];
        l[0] = seq as u8 | if seq == 3 { 0x40 } else { 0 };
        l[11] = ATTR_LFN;
        l[13] = sum;
        let part = &units[(seq - 1) * 13..seq * 13];
        for (i, u) in part.iter().enumerate() {
            let o = match i {
                0..=4 => 1 + i * 2,
                5..=10 => 14 + (i - 5) * 2,
                _ => 28 + (i - 11) * 2,
            };
            l[o..o + 2].copy_from_slice(&u.to_le_bytes());
        }
        let at = (first + n as u32 * ENTRY as u32) as usize;
        m.d[at..at + ENTRY].copy_from_slice(&l);
    }
    m.d[short_at as usize..short_at as usize + ENTRY].copy_from_slice(&short);
    m.d[short_at as usize + ENTRY..short_at as usize + 2 * ENTRY].fill(0);
    (m, first)
}

fn volume_bytes(m: &Mem) -> &[u8] {
    &m.d[0x3F000..]
}

fn image(name: &str, m: &Mem) -> std::path::PathBuf {
    let p = std::env::temp_dir().join(format!("fat_lfncut_{}_{name}.img", std::process::id()));
    std::fs::write(&p, volume_bytes(m)).unwrap();
    p
}

/// (fsck.fat -n exit success, its text).
fn fsck(name: &str, m: &Mem) -> (bool, String) {
    let p = image(name, m);
    let out =
        Command::new("fsck.fat").arg("-n").arg(&p).output().expect("fsck.fat (dosfstools) missing");
    std::fs::remove_file(&p).unwrap();
    let text =
        String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    (out.status.success(), text)
}

/// The root listing as mtools shows it (long names where they are whole), one line per entry.
fn mdir(name: &str, m: &Mem) -> String {
    let p = image(name, m);
    let out = Command::new("mdir").arg("-i").arg(&p).arg("::").output().expect("mtools missing");
    std::fs::remove_file(&p).unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| l.contains("WAVEFO") || l.contains("waveform"))
        .collect()
}

/// (live long-name entries, live entries of the file) in the root of `m`.
fn live(m: &Mem, v: &Volume) -> (usize, usize) {
    let (mut lfn, mut short) = (0, 0);
    for at in (v.root..v.root + 2 * SECTOR as u32).step_by(ENTRY) {
        let e = &m.d[at as usize..at as usize + ENTRY];
        if e[0] == 0 || e[0] == FREE {
            continue;
        }
        if e[11] == ATTR_LFN {
            lfn += 1;
        } else if &e[..11] == b"WAVEFO~1CSV" {
            short += 1;
        }
    }
    (lfn, short)
}

/// The state after the cut and the way out of it; `lfn_in_a` = long-name entries in the first
/// directory sector.
fn check_cut(img: &Mem, v: &Volume, lfn_in_a: u32, k: usize) {
    let mut m = Mem::new(img.d.clone());
    let r = crate::test_support::remove_path(
        v,
        &mut CutAfter { m: &mut m, left: k },
        &mut [0u8; SECTOR],
        SHORT,
    );
    assert_eq!(r.is_ok(), k == 3, "cut {k}: {r:?}");
    let v = Volume::mount(&mut m).unwrap();
    let found = v.lookup(&mut m, SHORT).unwrap();
    let (ok, text) = fsck("a", &m);
    let mut buf = [0u8; SECTOR];
    match k {
        // nothing written: the whole file with its long name
        0 => {
            assert_eq!((live(&m, &v), found.is_some(), ok), ((3, 1), true, true), "{text}");
            assert!(mdir("a", &m).contains("waveform of channel one.csv"));
        }
        // the first sector is written: the file is whole under its short name (the name this code
        // looks up and a PC shows), what is left of its long name is at most one fragment in front
        // of it, fsck.fat -n only notes it
        1 => {
            let fragment = if lfn_in_a == 2 { 1 } else { 0 };
            assert_eq!((live(&m, &v), found.is_some(), ok), ((fragment, 1), true, true), "{text}");
            assert_eq!(text.contains("outside a LFN sequence"), fragment == 1, "{text}");
            assert!(!mdir("a", &m).contains("waveform"));
            let again = v.open_len(&mut m, &mut buf, SHORT, 10_000).unwrap();
            assert_eq!(
                again,
                (found.unwrap(), false),
                "a new file of the name is the file that is left"
            );
            crate::test_support::remove_path(&v, &mut m, &mut buf, SHORT).unwrap();
            assert_eq!(
                (live(&m, &v), fsck("b", &m).0),
                ((0, 0), true),
                "the retry deletes the fragment too"
            );
        }
        // both directory sectors are written: no entry of the file, its 3 clusters are lost
        // (fsck.fat reclaims them)
        2 => {
            assert_eq!((live(&m, &v), found.is_some(), ok), ((0, 0), false, false), "{text}");
            assert!(text.contains("Reclaimed 3 unused clusters"), "{text}");
            let e = v.create_len(&mut m, &mut buf, "", SHORT, 10_000).unwrap();
            assert_eq!((live(&m, &v), v.lookup(&mut m, SHORT).unwrap()), ((0, 1), Some(e)));
        }
        _ => {
            assert_eq!((live(&m, &v), found.is_some(), ok), ((0, 0), false, true), "{text}");
            v.create_len(&mut m, &mut buf, "", SHORT, 10_000).unwrap();
            assert!(fsck("b", &m).0);
        }
    }
}

/// No write order is better, so a cut between the two directory writes is accepted. The order kept
/// (the long-name part before the short entry first) leaves the whole file under its short name, at
/// most with one long-name fragment in front of it, until the second write; the reverse order
/// would, after its first write, leave no entry but the long-name fragments and 3 lost clusters. No
/// data is lost either way.
#[test]
fn a_cut_between_the_directory_sectors_of_a_remove_leaves_the_file_or_nothing() {
    for lfn_in_a in [2, 3] {
        let (img, _) = drive_with_long_file(lfn_in_a);
        let mut whole = Mem::new(img.d.clone());
        let v = Volume::mount(&mut whole).unwrap();
        crate::test_support::remove_path(&v, &mut whole, &mut [0u8; SECTOR], SHORT).unwrap();
        let (root, sector) = (v.root, SECTOR as u32);
        assert_eq!(
            whole.writes,
            [root, root + sector, v.fat],
            "two directory sectors, then the FAT"
        );
        for k in 0..=3 {
            check_cut(&img, &v, lfn_in_a, k);
        }
    }
}
