//! What a start reads from a full drive with many folders: each of the three files in `SYSTEM` is
//! proved to share no cluster, and that search reads every folder of the drive.
use super::*;
use crate::calib::CalibIo;
use crate::refs::RefIo;
use settings::calib::LEN;
use std::{format, println};

const ENTRY: usize = 32;
/// Entries of a folder of one cluster.
const PER_FOLDER: usize = SECTOR as usize / ENTRY;
/// The menu bytes of the settings record: any number does.
const M: usize = 37;

/// One directory entry of the PC.
fn entry(name: &[u8; 11], attr: u8, cluster: u16) -> [u8; ENTRY] {
    let mut e = [0; ENTRY];
    e[..11].copy_from_slice(name);
    e[11] = attr;
    e[26..28].copy_from_slice(&cluster.to_le_bytes());
    e
}

/// Every free cluster gets a file of the PC with a long name (three entries), in as many folders as
/// that takes; the rest of the root is deleted entries. Returns the entries of all folders.
fn fill(d: &mut Ram) -> usize {
    let v = Volume::mount(d).unwrap();
    let fat = v.fat as usize;
    let mut free = Vec::new();
    for c in 2..v.clusters as u16 + 2 {
        let at = fat + usize::from(c) * 3 / 2;
        let shift = (c & 1) * 4;
        let pair = u16::from_le_bytes([d.d[at], d.d[at + 1]]);
        if pair >> shift & 0xFFF == 0 {
            d.d[at..at + 2].copy_from_slice(&(pair | 0xFFF << shift).to_le_bytes());
            free.push(c);
        }
    }
    let files = (PER_FOLDER - 2) / 3;
    let mut root = Vec::new();
    for (n, group) in free.chunks(files + 1).enumerate() {
        let name = format!("F{n:03}       ");
        root.push(entry(name.as_bytes().first_chunk().unwrap(), 0x10, group[0]));
        let mut folder =
            vec![entry(b".          ", 0x10, group[0]), entry(b"..         ", 0x10, 0)];
        for (i, file) in group[1..].iter().enumerate() {
            folder.push(entry(b"Blong name ", 0x0F, 0));
            folder.push(entry(b"\x01long name ", 0x0F, 0));
            let name = format!("LONG{i:02}~1TXT");
            folder.push(entry(name.as_bytes().first_chunk().unwrap(), 0x20, *file));
        }
        folder.resize(PER_FOLDER, [0; ENTRY]);
        let at = v.data as usize + usize::from(group[0] - 2) * SECTOR as usize;
        d.d[at..at + SECTOR as usize].copy_from_slice(folder.as_flattened());
    }
    let folders = root.len();
    let slots = &mut d.d[v.root as usize..][..v.root_entries as usize * ENTRY];
    let used = slots.chunks(ENTRY).position(|e| e[0] == 0).unwrap();
    root.resize(v.root_entries as usize - used, entry(b"\xE5LD     TXT", 0x20, 0));
    slots[used * ENTRY..].copy_from_slice(root.as_flattened());
    v.root_entries as usize + (folders + 1) * PER_FOLDER
}

/// The file accesses of `boot` (fw/src/main.rs) in their order.
fn start(d: &mut Ram) {
    let mut buf = [0; SECTOR as usize];
    let _ = fat::recover(d, &mut buf);
    crate::logger::recover(d, &mut buf);
    let mut saved = settings::Saved::new(settings::State {
        setup: Setup::default(),
        menu: [0; M],
        measures: 0,
    });
    settings::Store::open(d, &mut buf, true, 0, &mut saved).unwrap();
    RefIo::new().open(d, &mut buf);
    let mut area = [0; LEN];
    let master = &crate::test_drive::record::TABLE[scope_core::fe::MASTER_SHIFT..];
    area[..master.len()].copy_from_slice(master);
    CalibIo::new().open(d, &mut buf, &area);
}

#[test]
fn a_start_on_a_full_drive_reads_each_folder_once_per_file() {
    let mut d = ram();
    start(&mut d); // makes the three files
    d.reads.clear();
    start(&mut d);
    let empty = d.reads.len();
    let entries = fill(&mut d);
    let root = Volume::mount(&mut d).unwrap().root_entries as usize;
    let image = d.d.clone();
    d.reads.clear();
    start(&mut d);
    assert!(d.d == image, "a start on a sound drive writes nothing");
    let bytes: usize = d.reads.iter().map(|r| r.1 + 4).sum();
    println!("empty {empty} reads; full {} reads, {bytes} bytes, {entries} entries", d.reads.len());
    // Each file: one read per entry of every folder. The searches by name read the root alone, up
    // to eight more times; it has no free entry here, so none of them ends early.
    let bound = empty + 3 * entries + 8 * root;
    assert!(d.reads.len() <= bound, "{} reads, {bound} allowed", d.reads.len());
}
