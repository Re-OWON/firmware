//! A sequential read of a file walks the FAT once per cluster, not once per sector from the first cluster
//! (FR-SEQREAD), and gives the bytes of a fresh read after a write, a truncation or a jump back.
use super::*;
use crate::test_support::MemDisk as Mem;
use crate::tests::clusters::formatted;

/// A drive that counts the reads inside the FAT area.
struct Counting {
    m: Mem,
    fat: std::ops::Range<u32>,
    fat_reads: u32,
}

impl Disk for Counting {
    type Error = ();
    fn read(&mut self, addr: u32, buf: &mut [u8]) -> Result<(), ()> {
        self.fat_reads += u32::from(self.fat.contains(&addr));
        self.m.read(addr, buf)
    }
    fn write_sector(&mut self, addr: u32, data: &Sector) -> Result<(), ()> {
        self.m.write_sector(addr, data)
    }
}

fn data(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i as u8).wrapping_mul(13).wrapping_add(seed) ^ (i / SECTOR) as u8).collect()
}

/// A drive with a `clusters`-cluster file BIG.BIN of `sectors`-sector clusters; the file bytes.
fn with_file(name: &str, sectors: &str, clusters: usize) -> (Counting, Volume, Entry, Vec<u8>) {
    let mut m = Mem::new(formatted(name, false, &["-s", sectors]));
    let v = Volume::mount(&mut m).unwrap();
    let len = clusters * v.cluster_bytes() as usize;
    let bytes = data(len, 3);
    let mut buf = [0u8; SECTOR];
    let e = v.create_len(&mut m, &mut buf, "", "BIG.BIN", len as u32).unwrap();
    for (i, part) in bytes.chunks(SECTOR).enumerate() {
        v.write_block_at(&mut m, "BIG.BIN", &e, i as u32, part.try_into().unwrap()).unwrap();
    }
    let fat = v.fat..v.root;
    (Counting { m, fat, fat_reads: 0 }, v, e, bytes)
}

/// The file in pieces of `piece` bytes; the FAT reads it took. `kept` = one Cursor over the whole read.
fn read_pieces(
    d: &mut Counting,
    v: &Volume,
    e: &Entry,
    piece: usize,
    kept: bool,
) -> (Vec<u8>, u32) {
    d.fat_reads = 0;
    let (mut back, mut cur, mut part) = (Vec::new(), Cursor::default(), vec![0u8; piece]);
    loop {
        if !kept {
            cur = Cursor::default();
        }
        match v.read_from(d, e, back.len() as u32, &mut part, &mut cur).unwrap() {
            0 => return (back, d.fat_reads),
            n => back.extend_from_slice(&part[..n]),
        }
    }
}

#[test]
fn sequential_read_takes_one_fat_step_per_cluster() {
    for (sectors, name) in [("1", "seq1"), ("4", "seq4")] {
        let (mut d, v, e, bytes) = with_file(name, sectors, 256);
        // the pieces of the bootloader (a page), of the FPGA update (a sector) and an odd one
        for piece in [256, SECTOR, 5001] {
            let (back, steps) = read_pieces(&mut d, &v, &e, piece, true);
            assert!(back == bytes, "{sectors} sectors, piece {piece}: bytes");
            assert!(
                steps <= 256,
                "{sectors} sectors, piece {piece}: {steps} FAT reads for 256 clusters"
            );
        }
        // the code before: every sector walks from the first cluster
        let (back, before) = read_pieces(&mut d, &v, &e, SECTOR, false);
        assert!(back == bytes);
        eprintln!(
            "{sectors} sectors per cluster, 256 clusters: {before} FAT reads without a cursor (sector pieces)"
        );
        assert!(before > 256 * 100);
    }
}

#[test]
fn a_read_after_a_write_a_truncation_or_a_jump_back_is_a_fresh_read() {
    let (mut d, v, e, bytes) = with_file("seqfresh", "1", 40);
    let fresh = |d: &mut Counting, v: &Volume, e: &Entry, at: usize, n: usize| {
        let mut b = vec![0u8; n];
        let got = v.read(d, e, at as u32, &mut b).unwrap();
        b.truncate(got);
        b
    };
    let mut cur = Cursor::default();
    let mut buf = vec![0u8; 3 * SECTOR];
    // forward, then a jump back, to the start and to the middle of a cluster
    for at in [0, 10 * SECTOR, 11 * SECTOR + 7, 3 * SECTOR + 1, 0, 39 * SECTOR, 20 * SECTOR] {
        let n = v.read_from(&mut d, &e, at as u32, &mut buf, &mut cur).unwrap();
        assert!(buf[..n] == fresh(&mut d, &v, &e, at, 3 * SECTOR)[..], "jump to {at}");
        assert!(buf[..n] == bytes[at..at + n]);
    }
    // a write in place into a block ahead of the cursor
    let block = [0x5A; SECTOR];
    v.write_block_at(&mut d, "BIG.BIN", &e, 30, &block).unwrap();
    let n = v.read_from(&mut d, &e, 29 * SECTOR as u32, &mut buf, &mut cur).unwrap();
    assert!(buf[..n] == fresh(&mut d, &v, &e, 29 * SECTOR, 3 * SECTOR)[..]);
    assert_eq!(buf[SECTOR..2 * SECTOR], block);
    // a truncation: the file shorter in new clusters; a fresh cursor reads the new file, a kept one of the
    // old chain does not match it (another first cluster) and starts over
    let mut sec = [0u8; SECTOR];
    let (e2, old) = v.replace_len(&mut d, &mut sec, "BIG.BIN", 5 * SECTOR as u32).unwrap();
    v.free_chain(&mut d, &mut sec, old).unwrap();
    let new = data(5 * SECTOR, 9);
    for (i, part) in new.chunks(SECTOR).enumerate() {
        v.write_block_at(&mut d, "BIG.BIN", &e2, i as u32, part.try_into().unwrap()).unwrap();
    }
    let mut kept = cur;
    for c in [&mut Cursor::default(), &mut kept] {
        let n = v.read_from(&mut d, &e2, 0, &mut buf, c).unwrap();
        assert!(buf[..n] == new[..n] && n == 3 * SECTOR);
        let n = v.read_from(&mut d, &e2, 3 * SECTOR as u32, &mut buf, c).unwrap();
        assert!(buf[..n] == new[3 * SECTOR..] && n == 2 * SECTOR);
    }
}
