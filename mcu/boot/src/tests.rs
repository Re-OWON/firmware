//! Host tests on a model of the chip (flash that only programs erased words, CRC unit, operation
//! log, power cut) and a FAT drive image. The first block has one test per required behaviour,
//! named after it.

use crate::layout::*;
use crate::loader::{self, NoLoader};
use crate::package::{Refused, check, check_vectors};
use crate::update::{Failure, boot, host_brought_package, update, valid_app};
use crate::{Chip, FlashFault, ReadFault, ReadOnly, Source, crc, u32_at};
use fat::test_support::MemDisk;
use fat::{SECTOR, Volume};
use settings::crash_count;
use settings::loader_image;
use settings::update_file::{HEADER, HeaderError};
use settings::upgrade_record as status;
use std::{cell::RefCell, format, ops::Range, rc::Rc, string::String, vec, vec::Vec};

const FLASH: u32 = 0x0800_0000;
const FLAG: usize = (STATUS_PAGE - FLASH) as usize + 8;
/// A file written by the packer (its test with `--write`, authors' toolchain): 600 bytes of
/// app, 100 bytes of FPGA image.
const PACKED: &[u8] = include_bytes!("../../testdata/update_file.vec");

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Erase(u32),
    Program(u32, u32),
}

/// 512 KB of flash with the FMC rules of the GD32F303 (2 KB pages; a word programs only when
/// erased).
#[derive(Clone)]
struct Model {
    mem: Vec<u8>,
    ops: Vec<Op>,
    /// Power fails during operation number n (0-based): it is done halfway, nothing works after it.
    cut: Option<usize>,
    /// Every program of this address stores a wrong word.
    bad_cell: Option<u32>,
    crc: u32,
    crc_words: u32,
}

impl Model {
    fn new() -> Model {
        let mut mem = vec![0xFF; 0x80000];
        // stand-ins for the bootloader, the status page and the calibration pages: any change shows
        mem[..(APP_BASE - FLASH) as usize].fill(0xB0);
        // words 0 to 3 of the status page and the pages behind it; the log words are erased
        for (index, byte) in mem[(STATUS_PAGE - FLASH) as usize..].iter_mut().enumerate() {
            *byte = if (16..PAGE as usize).contains(&index) { 0xFF } else { index as u8 ^ 0x5A };
        }
        let mut model = Model { mem, ops: vec![], cut: None, bad_cell: None, crc: 0, crc_words: 0 };
        model.arm(false);
        model
    }
    fn arm(&mut self, armed: bool) {
        self.mem[FLAG..FLAG + 4].copy_from_slice(&u32::from(armed).to_le_bytes());
    }
    fn armed(&self) -> bool {
        status::state(|index| self.word(STATUS_PAGE + index as u32 * 4)) == status::Flag::Armed
    }
    fn app(&self, len: usize) -> &[u8] {
        &self.mem[(APP_BASE - FLASH) as usize..][..len]
    }
    /// True when the operation is the one the power fails in.
    fn step(&mut self, op: Op) -> Result<bool, FlashFault> {
        if self.cut.is_some_and(|cut| self.ops.len() > cut) {
            return Err(FlashFault);
        }
        self.ops.push(op);
        Ok(self.cut == Some(self.ops.len() - 1))
    }
}

impl Chip for Model {
    fn word(&self, address: u32) -> u32 {
        assert!(readable(address), "read of {address:#x}");
        crate::u32_at(&self.mem, (address - FLASH) as usize)
    }
    fn erase(&mut self, page: u32) -> Result<(), FlashFault> {
        assert_eq!(page % PAGE, 0);
        let torn = self.step(Op::Erase(page))?;
        let at = (page - FLASH) as usize;
        self.mem[at..at + if torn { PAGE as usize / 2 } else { PAGE as usize }].fill(0xFF);
        if torn { Err(FlashFault) } else { Ok(()) }
    }
    fn program(&mut self, address: u32, word: u32) -> Result<(), FlashFault> {
        if self.word(address) != u32::MAX {
            return Err(FlashFault); // PGERR
        }
        let torn = self.step(Op::Program(address, word))?;
        let word = if self.bad_cell == Some(address) { word ^ 1 } else { word };
        let at = (address - FLASH) as usize;
        let count = if torn { 2 } else { 4 };
        self.mem[at..at + count].copy_from_slice(&word.to_le_bytes()[..count]);
        if torn { Err(FlashFault) } else { Ok(()) }
    }
    fn crc_reset(&mut self) {
        self.crc = u32::MAX;
    }
    fn crc_word(&mut self, word: u32) {
        self.crc_words += 1;
        self.crc ^= word;
        for _ in 0..32 {
            self.crc = (self.crc << 1) ^ if self.crc >> 31 == 1 { 0x04C1_1DB7 } else { 0 };
        }
    }
    fn crc_state(&self) -> u32 {
        self.crc
    }
    fn crc_flash(&mut self, address: u32, words: u32) {
        for index in 0..words {
            let word = self.word(address + index * 4).reverse_bits();
            self.crc_word(word);
        }
    }
    fn kick(&mut self) {}
}

/// CRC-32 written down a second time, bit by bit over bytes (zlib form).
fn zlib(bytes: &[u8]) -> u32 {
    !bytes.iter().fold(u32::MAX, |crc, &byte| {
        (0..8).fold(
            crc ^ u32::from(byte),
            |c, _| if c & 1 == 1 { c >> 1 ^ 0xEDB8_8320 } else { c >> 1 },
        )
    })
}

fn image(len: usize, seed: u8) -> Vec<u8> {
    let mut app: Vec<u8> = (0..len).map(|i| (i * 7 + i / 256) as u8 ^ seed).collect();
    app[..4].copy_from_slice(&0x2000_F000u32.to_le_bytes());
    app[4..8].copy_from_slice(&(APP_BASE + 0x201).to_le_bytes());
    app
}

/// An update file of `app` without FPGA part, as the packer writes it.
fn file(app: &[u8]) -> Vec<u8> {
    file_with(app, &[])
}

fn file_with(app: &[u8], fpga: &[u8]) -> Vec<u8> {
    let mut p = PACKED[..HEADER].to_vec();
    for (field, value) in [
        (0x20, APP_BASE),
        (0x24, app.len() as u32),
        (0x28, zlib(app)),
        (0x2C, fpga.len() as u32),
        (0x30, zlib(fpga)),
    ] {
        p[field..field + 4].copy_from_slice(&value.to_le_bytes());
    }
    p.extend(app);
    p.extend(fpga);
    seal(p)
}

/// The header CRC made right.
fn seal(mut p: Vec<u8>) -> Vec<u8> {
    let crc = zlib(&p[..HEADER - 4]);
    p[HEADER - 4..HEADER].copy_from_slice(&crc.to_le_bytes());
    p
}

fn edited(mut p: Vec<u8>, edits: &[(usize, u32)]) -> Vec<u8> {
    for &(at, value) in edits {
        p[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }
    seal(p)
}

/// An 8 MB drive with `files` in the root (made with the FAT layer's own writer), one sector per
/// cluster.
fn drive(files: &[(&str, Vec<u8>)]) -> Vec<u8> {
    drive_with_clusters(files, 1)
}

/// The same drive formatted with `cluster_sectors` sectors per cluster (a power of two, as a PC
/// formats it).
fn drive_with_clusters(files: &[(&str, Vec<u8>)], cluster_sectors: u8) -> Vec<u8> {
    let mut d = vec![0u8; 2048 * SECTOR];
    d[0] = 0xEB;
    d[11..24].copy_from_slice(&[0x00, 0x10, 1, 1, 0, 1, 0x00, 0x02, 0x00, 0x08, 0xF8, 1, 0]);
    d[13] = cluster_sectors;
    d[510..512].copy_from_slice(&[0x55, 0xAA]);
    d[SECTOR..SECTOR + 3].copy_from_slice(&[0xF8, 0xFF, 0xFF]);
    let mut disk = MemDisk::new(d);
    let volume = Volume::mount(&mut disk).unwrap();
    for (name, data) in files {
        let entry = volume
            .create_len(&mut disk, &mut [0; SECTOR], "", name, data.len().max(1) as u32)
            .unwrap();
        disk.d[entry.at as usize + 28..][..4].copy_from_slice(&(data.len() as u32).to_le_bytes());
        let at = volume.data as usize
            + (entry.cluster as usize - 2) * usize::from(cluster_sectors) * SECTOR;
        disk.d[at..at + data.len()].copy_from_slice(data);
    }
    disk.d
}

/// A drive that logs what is read.
#[derive(Clone)]
struct Drive {
    data: Rc<Vec<u8>>,
    reads: Rc<RefCell<Vec<Range<u32>>>>,
}

impl Drive {
    fn new(data: Vec<u8>) -> Drive {
        Drive { data: Rc::new(data), reads: Rc::default() }
    }
}

impl Source for Drive {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ReadFault> {
        self.reads.borrow_mut().push(address..address + buf.len() as u32);
        let at = address as usize;
        buf.copy_from_slice(self.data.get(at..at + buf.len()).ok_or(ReadFault)?);
        Ok(())
    }
}

fn with_package(app: &[u8]) -> Drive {
    Drive::new(drive(&[("REOWON.UPP", file(app))]))
}

fn start(model: &mut Model, drive: &Drive) -> bool {
    boot(model, 0, || Some(drive.clone()), &mut [0; SECTOR]).is_some()
}

/// A unit that runs `app`, written by the bootloader itself.
fn unit(app: &[u8]) -> Model {
    let mut model = Model::new();
    assert!(start(&mut model, &with_package(app)));
    model.ops.clear();
    model
}

/// Armed, with a valid old app: the package is refused, nothing is erased or programmed, the old
/// app starts.
fn assert_refused(package: Vec<u8>, why: Refused) {
    let old = image(3000, 1);
    let mut model = unit(&old);
    model.arm(true);
    let before = model.mem.clone();
    let drive = Drive::new(drive(&[("REOWON.UPP", package.clone())]));
    assert_eq!(check(&mut model, &mut ReadOnly(drive.clone()), &mut [0; SECTOR]).unwrap_err(), why);
    assert_eq!(
        update(&mut model, &mut ReadOnly(drive.clone()), &mut [0; SECTOR]),
        Err(Failure::Refused(why))
    );
    assert!(start(&mut model, &drive), "the old app still starts");
    assert!(model.ops.is_empty() && model.mem == before);
}

// ----------------------------------------------------------------------------- one test per clause

#[test]
fn reads_reowon_upp_only_never_scope_upp() {
    let new = image(9000, 2);
    let mut model = unit(&image(3000, 1));
    model.arm(true);
    // Scope.upp alone, a good package: not taken, no byte of its data read
    let only_vendor_file = Drive::new(drive(&[("SCOPE.UPP", file(&new))]));
    assert!(start(&mut model, &only_vendor_file));
    assert!(model.ops.is_empty());
    let data = Volume::mount(&mut MemDisk::new(only_vendor_file.data.to_vec())).unwrap().data;
    assert!(only_vendor_file.reads.borrow().iter().all(|read| read.end <= data));
    // both files: only the clusters of REOWON.UPP are read
    let both =
        Drive::new(drive(&[("SCOPE.UPP", file(&image(9000, 3))), ("REOWON.UPP", file(&new))]));
    assert!(start(&mut model, &both));
    assert_eq!(model.app(new.len()), new);
    let own = data + 3 * SECTOR as u32; // SCOPE.UPP = 9060 bytes = the first 3 clusters
    assert!(both.reads.borrow().iter().all(|read| read.end <= data || read.start >= own));
}

/// A drive as a PC formats it with more than one sector per cluster: the package, behind another
/// file, spans several clusters (or lies in a part of one) and is found, checked and written.
#[test]
fn finds_and_writes_the_package_on_a_drive_with_several_sectors_per_cluster() {
    for cluster_sectors in [1, 2, 8] {
        let (old, new) = (image(3000, 1), image(40000, 2));
        let mut model = unit(&old);
        model.arm(true);
        let files = [("SCOPE.UPP", file(&image(9000, 3))), ("REOWON.UPP", file(&new))];
        let drive = Drive::new(drive_with_clusters(&files, cluster_sectors));
        let what = format!("{cluster_sectors} sectors per cluster");
        assert!(
            check(&mut model, &mut ReadOnly(drive.clone()), &mut [0; SECTOR]).is_ok(),
            "{what}"
        );
        assert!(start(&mut model, &drive), "{what}");
        assert_eq!(model.app(new.len()), new, "{what}: the new app is in place");
    }
}

#[test]
fn refuses_before_any_erase_when_any_header_byte_is_damaged() {
    for good in [file(&image(9000, 2)), file_with(&image(9000, 2), &[7; 5000])] {
        for at in 0..HEADER {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            let why = match at {
                0..=7 => HeaderError::NotUpdateFile,
                8..=11 => HeaderError::NewerVersion,
                _ => HeaderError::Damaged,
            };
            assert_refused(bad, Refused::Header(why));
        }
    }
}

#[test]
fn refuses_before_any_erase_when_the_app_bytes_or_their_crc_are_damaged() {
    for good in [file(&image(9000, 2)), file_with(&image(9000, 2), &[7; 5000])] {
        for at in [HEADER, HEADER + 5, HEADER + 2047, HEADER + 2048, HEADER + 8999] {
            let mut bad = good.clone();
            bad[at] ^= 0x10;
            assert_refused(bad, Refused::AppCrc);
        }
        let crc = u32_at(&good, 0x28);
        assert_refused(edited(good, &[(0x28, crc ^ 1)]), Refused::AppCrc);
    }
}

#[test]
fn refuses_a_file_cut_at_any_boundary_and_one_with_bytes_added() {
    let app = image(9000, 2);
    for whole in [file(&app), file_with(&app, &[7; 5000])] {
        let end = HEADER + app.len();
        for len in [
            0,
            1,
            8,
            HEADER - 1,
            HEADER,
            HEADER + 1,
            4096,
            8192,
            end - 1,
            end,
            end + 1,
            whole.len() - 1,
        ] {
            if len < whole.len() {
                assert_refused(whole[..len].to_vec(), Refused::CutShort);
            }
        }
        let mut longer = whole;
        longer.push(0);
        assert_refused(longer, Refused::TooLong);
    }
}

#[test]
fn refuses_a_newer_header_version_and_the_vendor_container() {
    for version in [2, u32::MAX] {
        assert_refused(
            edited(file(&image(9000, 2)), &[(8, version)]),
            Refused::Header(HeaderError::NewerVersion),
        );
    }
    assert_refused(
        edited(file(&image(9000, 2)), &[(8, 0)]),
        Refused::Header(HeaderError::NotUpdateFile),
    );
    // plain and with the byte code of the original firmware's packages
    let key = [0x94u8, 0x94, 0x90, 0xA1, 0x91, 0x89, 0x91, 0x92];
    let app = image(9000, 2);
    let mut old = vec![0u8; 0xC8];
    old[0x14..0x1F].copy_from_slice(b"UpgradePack");
    for (field, value) in [
        (0x24, 0xC8),
        (0x60, 1),
        (0x64, 0xC8),
        (0x68, app.len() as u32),
        (0x6C, zlib(&app)),
        (0x70, APP_BASE),
    ] {
        old[field..field + 4].copy_from_slice(&value.to_le_bytes());
    }
    old.extend(&app);
    let crc = zlib(&old[4..]);
    old[..4].copy_from_slice(&crc.to_le_bytes());
    let coded = old.iter().enumerate().map(|(i, b)| b.wrapping_add(key[i % 8])).collect();
    assert_refused(old, Refused::Header(HeaderError::NotUpdateFile));
    assert_refused(coded, Refused::Header(HeaderError::NotUpdateFile));
}

#[test]
fn the_fpga_part_is_never_read_and_never_stops_the_app() {
    let app = image(9000, 2);
    let good = file_with(&app, &[7; 20_000]);
    let mut damaged = good.clone();
    damaged[HEADER + 9000 + 100] ^= 1;
    for package in [good, damaged] {
        let drive = Drive::new(drive(&[("REOWON.UPP", package)]));
        let mut model = unit(&image(3000, 1));
        model.arm(true);
        assert!(start(&mut model, &drive));
        assert_eq!(model.app(app.len()), app);
        let data = Volume::mount(&mut MemDisk::new(drive.data.to_vec())).unwrap().data;
        let end = data + (HEADER + app.len()) as u32;
        assert!(
            drive.reads.borrow().iter().all(|read| read.end <= end.next_multiple_of(SECTOR as u32))
        );
    }
}

#[test]
fn installs_the_file_of_the_packer() {
    let mut model = Model::new();
    assert!(start(&mut model, &Drive::new(drive(&[("REOWON.UPP", PACKED.to_vec())]))));
    assert_eq!(model.app(600), &PACKED[HEADER..HEADER + 600]);
}

#[test]
fn refuses_before_any_erase_when_the_initial_sp_is_outside_ram() {
    for sp in [0u32, 0x1FFF_FFFC, 0x2000_0000, 0x2001_0004, 0x0800_6000, u32::MAX] {
        let mut app = image(9000, 2);
        app[..4].copy_from_slice(&sp.to_le_bytes());
        assert_refused(file(&app), Refused::StackPointer);
    }
    let mut app = image(9000, 2);
    app[..4].copy_from_slice(&0x2001_0000u32.to_le_bytes()); // the very top is a legal stack start
    assert_eq!(&unit(&app).app(9000), &app);
}

#[test]
fn refuses_before_any_erase_when_the_reset_vector_is_outside_the_app_range() {
    let len = 9000;
    for reset in [
        0,
        0x0800_0145,
        APP_BASE - 1,
        APP_BASE + 1,
        APP_BASE + len + 1,
        APP_END + 1,
        0x2000_0101,
        APP_BASE + 0x200,
    ] {
        let mut app = image(len as usize, 2);
        app[4..8].copy_from_slice(&reset.to_le_bytes());
        assert_refused(file(&app), Refused::ResetVector);
    }
}

#[test]
fn refuses_before_any_erase_an_image_linked_at_another_base_even_when_its_vectors_pass() {
    // An image linked at the app base of the original bootloader and long enough: its reset vector
    // lies inside APP_BASE..APP_BASE + len, so only the load address tells that it would crash.
    const ORIGINAL_BASE: u32 = APP_BASE + 0x6800; // = layout.rs ORIGINAL_APP_BASE
    let len = 0x7000;
    let mut app = image(len, 2);
    app[4..8].copy_from_slice(&(ORIGINAL_BASE + 0x145).to_le_bytes());
    assert_eq!(
        check_vectors(u32_at(&app, 0), u32_at(&app, 4), len as u32),
        Ok(()),
        "the vector check alone accepts this image"
    );
    for load in [ORIGINAL_BASE, 0, u32::MAX, APP_BASE + 4, APP_BASE - 0x800] {
        assert_refused(edited(file(&app), &[(0x20, load)]), Refused::LoadAddress);
    }
    // the same bytes with APP_BASE in the header are flashed
    assert_eq!(&unit(&app).app(len), &app);
}

#[test]
fn disarms_the_status_record_only_after_the_read_back_crc_equals_the_package_and_without_an_erase()
{
    let new = image(9001, 2);
    let mut model = unit(&image(3000, 1));
    model.arm(true);
    let status = model.mem[(STATUS_PAGE - FLASH) as usize..][..PAGE as usize].to_vec();
    assert!(start(&mut model, &with_package(&new)));
    let flag = model
        .ops
        .iter()
        .position(|op| matches!(op, Op::Program(a, _) if *a >= STATUS_PAGE))
        .unwrap();
    let last_app = model
        .ops
        .iter()
        .rposition(|op| matches!(op, Op::Erase(a) | Op::Program(a, _) if *a < STATUS_PAGE))
        .unwrap();
    assert!(last_app < flag, "the status page is touched after the last app write");
    assert!(!model.ops.contains(&Op::Erase(STATUS_PAGE)), "the status page is never erased");
    assert!(!model.armed());
    // the page was armed in word 2: the disarm programs one pair {arm, disarm} and nothing else
    let mut expected = status;
    expected[16..20].copy_from_slice(&0xA5A5_A5A5u32.to_le_bytes());
    expected[20..24].copy_from_slice(&0x5A5A_5A5Au32.to_le_bytes());
    assert_eq!(
        &model.mem[(STATUS_PAGE - FLASH) as usize..][..PAGE as usize],
        expected,
        "words 0 to 3 and the rest kept"
    );

    // a flash cell that does not take the data: read-back CRC wrong, flag kept, no jump
    let mut model = unit(&image(3000, 1));
    model.arm(true);
    model.bad_cell = Some(APP_BASE + 0x1000);
    assert!(!start(&mut model, &with_package(&new)));
    assert!(model.armed());
    assert!(
        model
            .ops
            .iter()
            .all(|op| !matches!(op, Op::Erase(a) | Op::Program(a, _) if *a >= STATUS_PAGE))
    );
}

/// A status page whose log holds `pairs` finished pairs and, when `armed`, one more arm word.
fn log_page(model: &mut Model, pairs: usize, armed: bool) {
    for pair in 0..pairs {
        for (half, value) in [(0, 0xA5A5_A5A5u32), (1, 0x5A5A_5A5A)] {
            let at = (STATUS_PAGE - FLASH) as usize + 16 + 8 * pair + 4 * half;
            model.mem[at..at + 4].copy_from_slice(&value.to_le_bytes());
        }
    }
    if armed {
        let at = (STATUS_PAGE - FLASH) as usize + 16 + 8 * pairs;
        model.mem[at..at + 4].copy_from_slice(&0xA5A5_A5A5u32.to_le_bytes());
    }
}

#[test]
fn a_page_with_a_log_is_decided_by_the_log_and_the_disarm_is_one_word() {
    let new = image(4000, 2);
    for pairs in [0, 5, status::LOG_PAIRS - 1] {
        // word 2 = 1 is stale once the log has an entry: armed in the log decides
        let mut model = unit(&image(3000, 1));
        model.arm(pairs == 0);
        log_page(&mut model, pairs, true);
        assert!(model.armed());
        let page = model.mem[(STATUS_PAGE - FLASH) as usize..][..PAGE as usize].to_vec();
        assert!(start(&mut model, &with_package(&new)));
        assert_eq!(model.app(new.len()), new);
        assert!(!model.armed());
        let disarm = STATUS_PAGE + 16 + 8 * pairs as u32 + 4;
        assert_eq!(
            model
                .ops
                .iter()
                .filter(|op| matches!(op, Op::Program(a, _) if *a >= STATUS_PAGE))
                .collect::<Vec<_>>(),
            [&Op::Program(disarm, 0x5A5A_5A5A)]
        );
        let mut expected = page;
        expected[16 + 8 * pairs + 4..][..4].copy_from_slice(&0x5A5A_5A5Au32.to_le_bytes());
        assert_eq!(&model.mem[(STATUS_PAGE - FLASH) as usize..][..PAGE as usize], expected);
        // disarmed in the log although word 2 reads 1: no update, the drive is not opened
        let mut model = unit(&image(3000, 1));
        model.arm(true);
        log_page(&mut model, pairs + 1, false);
        assert!(!model.armed());
        assert!(boot(&mut model, 0, || None::<Drive>, &mut [0; SECTOR]).is_some());
        assert!(model.ops.is_empty());
    }
}

#[test]
fn a_restart_between_arm_and_disarm_word_of_an_armed_old_page_updates_again_and_ends_disarmed() {
    let new = image(4000, 2);
    let mut armed = unit(&image(3000, 1));
    armed.arm(true);
    let drive = with_package(&new);
    let mut whole = armed.clone();
    assert!(start(&mut whole, &drive));
    let first = whole
        .ops
        .iter()
        .position(|op| matches!(op, Op::Program(a, _) if *a >= STATUS_PAGE))
        .unwrap();
    // cut before the arm word, in the arm word, before the disarm word, in the disarm word
    for cut in first..whole.ops.len() {
        let mut model = armed.clone();
        model.cut = Some(cut);
        start(&mut model, &drive);
        let mid = (model.armed(), model.mem[(STATUS_PAGE - FLASH) as usize..][..16].to_vec());
        model.cut = None;
        model.ops.clear();
        assert!(start(&mut model, &drive), "cut {cut}");
        assert!(!model.armed(), "cut {cut}: state after the cut was armed = {}", mid.0);
        assert_eq!(
            model.mem[(STATUS_PAGE - FLASH) as usize..][..16],
            mid.1[..],
            "cut {cut}: words 0 to 3"
        );
        assert_eq!(model.app(new.len()), new);
    }
}

#[test]
fn an_app_whose_length_and_crc_do_not_match_is_reflashed_from_the_file_without_the_flag() {
    let (old, new) = (image(9000, 1), image(7000, 2));
    let damage: [(&str, u32); 5] = [
        ("code", APP_BASE + 0x900),
        ("last byte", APP_BASE + 8999),
        ("magic", RECORD),
        ("length", RECORD + 4),
        ("crc", RECORD + 8),
    ];
    for (what, address) in damage {
        let mut model = unit(&old);
        model.mem[(address - FLASH) as usize] ^= 1;
        assert!(!model.armed());
        assert!(start(&mut model, &with_package(&new)), "{what}");
        assert_eq!(model.app(new.len()), new, "{what}");
        // and without a file: no jump into a damaged app
        let mut model = unit(&old);
        model.mem[(address - FLASH) as usize] ^= 1;
        assert!(!start(&mut model, &Drive::new(drive(&[]))), "{what}");
        assert!(model.ops.is_empty());
    }
    // a valid app without the flag: the drive is not even opened
    let mut model = unit(&old);
    assert!(
        boot(&mut model, 0, || -> Option<Drive> { panic!("drive opened") }, &mut [0; SECTOR])
            .is_some()
    );
}

/// The edges of the vector check: the stack pointer at the RAM bounds and unaligned, the reset
/// vector at the first and last address of the image.
#[test]
fn vector_check_refuses_at_the_edges_and_takes_the_edges() {
    let (len, ok_reset) = (0x1000u32, (APP_BASE + 8) | 1);
    let ok = |sp, reset| check_vectors(sp, reset, len);
    assert_eq!(ok(RAM_END, ok_reset), Ok(()));
    assert_eq!(ok(RAM_START + 4, ok_reset), Ok(()));
    for sp in [RAM_START, RAM_END + 4, RAM_START + 6, RAM_END - 1] {
        assert_eq!(ok(sp, ok_reset), Err(Refused::StackPointer), "{sp:#x}");
    }
    assert_eq!(ok(RAM_END, (APP_BASE + len - 2) | 1), Ok(()), "the last halfword of the image");
    // no Thumb bit, inside the vector table, at the end of the image, past it
    for reset in [APP_BASE + 8, APP_BASE + 7, APP_BASE + len + 1, APP_BASE + len + 9] {
        assert_eq!(ok(RAM_END, reset), Err(Refused::ResetVector), "{reset:#x}");
    }
}

#[test]
fn no_spi0_write_by_the_bootloader() {
    // `Source` has no write; the one write the FAT layer knows is refused by the adapter
    let drive = with_package(&image(9000, 2));
    let mut disk = ReadOnly(drive.clone());
    assert_eq!(fat::Disk::write_sector(&mut disk, 0, &[0; SECTOR]), Err(ReadFault));
    let volume = Volume::mount(&mut disk).unwrap();
    assert!(
        fat::test_support::remove_path(&volume, &mut disk, &mut [0; SECTOR], "REOWON.UPP").is_err()
    );
    // no source writes the drive through the FAT layer: no call of any write function of the fat
    // crate (the listed files belong to the installer or define an adapter)
    const WRITES_THE_DRIVE: &[(&str, &str)] = &[
        ("lib.rs", "defines the adapter whose `write_sector` refuses"),
        ("installer.rs", "the installer's drive adapter, the one that writes the backup file"),
        ("install.rs", "the installer's backup file of the original bootloader goes on the drive"),
        ("original_backup.rs", "the writer of that backup file"),
    ];
    let names = fat_write_functions();
    assert!(names.contains(&String::from("write_sector")) && names.len() > 10, "{names:?}");
    let all = sources();
    for (listed, _) in WRITES_THE_DRIVE {
        assert!(
            all.iter().any(|(name, _)| name == listed),
            "{listed} is no source: drop its exception"
        );
    }
    for (name, text) in
        all.iter().filter(|(name, _)| WRITES_THE_DRIVE.iter().all(|(l, _)| l != name))
    {
        for function in &names {
            assert!(!calls(text, function), "{name} calls {function}");
        }
    }
}

/// Every function the FAT layer offers that changes the drive, whatever its visibility or
/// qualifier (`pub`, `pub(crate)`, `const`): the sector write of its `Disk` trait and each public
/// function of fat/src/write.rs and fat/src/journal.rs (the files that write), the table file's
/// chain writer of fat/src/table_guard.rs, and the sector
/// write and the sector update of the drive's flash driver (its `program` is the application
/// flash's name too).
fn fat_write_functions() -> Vec<String> {
    let root = env!("CARGO_MANIFEST_DIR");
    // `own_table_chain` (fat/src/table_guard.rs) allocates and writes the table file's chain; the
    // other functions of that file only read
    let mut names = ["write_sector", "update_sector", "own_table_chain"].map(String::from).to_vec();
    for file in ["fat/src/write.rs", "fat/src/journal.rs"] {
        let text = std::fs::read_to_string(format!("{root}/../{file}")).unwrap();
        for line in text.lines().map(str::trim_start).filter(|l| l.starts_with("pub")) {
            if let Some((_, rest)) = line.split_once(" fn ") {
                names.push(
                    rest.split(|c: char| !(c.is_alphanumeric() || c == '_')).next().unwrap().into(),
                );
            }
        }
    }
    let flash = std::fs::read_to_string(format!("{root}/../drivers/src/drive_flash.rs")).unwrap();
    for name in ["write_sector", "update_sector"] {
        assert!(flash.contains(&format!("pub fn {name}(")), "the drive driver has no {name}");
    }
    names.sort();
    names.dedup();
    names
}

/// `text` calls or names the function `name` (a whole identifier followed by a call or a path).
fn calls(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(at, _)| {
        let before = text[..at].chars().next_back();
        let after = text[at + name.len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && matches!(after, Some('(' | ':'))
    })
}

#[test]
fn no_erase_outside_the_app_region_and_the_status_page() {
    // longest image, armed: every operation the bootloader ever makes
    let app = image(APP_MAX as usize, 2);
    let mut model = Model::new();
    model.arm(true);
    let before = model.mem.clone();
    assert!(start(&mut model, &with_package(&app)));
    assert_eq!(model.app(app.len()), app);
    for op in &model.ops {
        let (Op::Erase(address) | Op::Program(address, _)) = *op;
        assert!(
            (APP_BASE..=0x0807_CFFF).contains(&address)
                || (0x0807_D000..=0x0807_D7FF).contains(&address),
            "{op:x?}"
        );
    }
    let same = |range: Range<u32>| {
        before[(range.start - FLASH) as usize..(range.end - FLASH) as usize]
            == model.mem[(range.start - FLASH) as usize..(range.end - FLASH) as usize]
    };
    assert!(same(FLASH..APP_BASE) && same(CALIBRATION), "bootloader or calibration changed");
    // the guard the hardware side applies again; the calibration pages are proved at compile time
    // (layout.rs CALIBRATION)
    for (address, allowed) in [
        (APP_BASE - 4, false),
        (APP_BASE, true),
        (0x0807_CFFC, true),
        (0x0807_D000, true),
        (0x0807_D7FC, true),
        (FLASH, false),
    ] {
        assert_eq!(writable(address), allowed, "{address:#x}");
    }
}

/// FWB-113: the hardware side programs the word at the address it is given, so an address that is
/// not a word start is refused like an address outside the range, by all three range functions
/// (the bootloader, the installer, the restorer). The addresses are the edges of each range,
/// shifted by 1 to 3 bytes.
#[test]
fn an_unaligned_flash_address_is_refused_like_one_outside_the_range() {
    type Edges = (fn(u32) -> bool, &'static [u32]);
    let ranges: [Edges; 3] = [
        (writable, &[APP_BASE, 0x0807_CFFC, 0x0807_D000, 0x0807_D7FC]),
        (installer_writable, &[FLASH, APP_BASE - 4, STATUS_PAGE, STATUS_PAGE + PAGE - 4]),
        (
            restorer_writable,
            &[FLASH, ORIGINAL_BOOTLOADER_END - 4, STATUS_PAGE, STATUS_PAGE + PAGE - 4],
        ),
    ];
    for (allowed, words) in ranges {
        for &word in words {
            assert!(allowed(word), "the aligned word {word:#x} stays writable");
            for shift in 1..4 {
                assert!(!allowed(word + shift), "{:#x} is not a word start", word + shift);
            }
        }
    }
}

/// Static check of the image's memory map and sources; the run itself is the emulator's.
/// HYPOTHESIS: the image behaves as this check shows; the emulator run would show it wrong.
#[test]
fn preserved_ram_and_bkp_data_unchanged_at_the_jump_when_save_is_not_held() {
    let link = include_str!(concat!(env!("OUT_DIR"), "/link.x"));
    assert!(link.contains("RAM   : ORIGIN = 0x20000000, LENGTH = 0xFF00"));
    assert!(
        link.contains("_boot_stack_top = ORIGIN(RAM) + LENGTH(RAM);"),
        "the stack grows down from the end of RAM"
    );
    assert_eq!(RAM_START + 0xFF00, PRESERVED);
    // the one exception: the 8 bytes of the restart count, above the app's fault record. Only
    // run.rs names an address up there: one read at the start, one write before the jump or the
    // rescue
    assert_eq!(crash_count::ADDRESS..crash_count::ADDRESS + 8, PRESERVED + 0xE8..PRESERVED + 0xF0);
    for (name, text) in sources() {
        let count = |what: &str| text.matches(what).count();
        let run = usize::from(name == "run.rs");
        assert_eq!(
            (
                count("crash_count::ADDRESS"),
                count("RESTARTS.read_volatile()"),
                count("RESTARTS.write_volatile(")
            ),
            (run, run, run),
            "{name}"
        );
        assert_eq!(count("PRESERVED") + count("0x2000_FF") + count("0x2000FF"), 0, "{name}");
    }
    // the stub: no backup-domain address, no PMU, in the part before the Save decision no SysTick
    // or GPIOB either, and the Save decision ends in `boot_start` (the not-held branch: no wait,
    // nothing but what is put back)
    let stub = include_str!("reset_stub.S");
    let code: String =
        stub.lines().map(|line| format!("{}\n", line.split('@').next().unwrap())).collect();
    assert!(
        !code.contains("BKP")
            && !code.contains("PMU")
            && !code.contains("0x40006C")
            && !code.contains("0x40007000"),
        "backup domain in the stub"
    );
    let not_held = &code[code.find("\nreset_hold:").unwrap()..code.find("\nsave_held:").unwrap()];
    assert!(
        not_held.contains("b.w   boot_start")
            && !not_held.contains("SYST")
            && !not_held.contains("GPIOB")
    );
    assert!(
        !not_held.contains("cpsid") && !not_held.contains("GLITCH"),
        "the not-held branch waits or pulses"
    );
    // no address of the original bootloader (0x0800xxxx, its reset or FWDGT code) and no other stub
    assert!(
        !code.contains("0x0800") && !code.contains("ORIGINAL") && !code.contains("0xE000EDF0"),
        "original address in the stub"
    );
    // and nothing after it names the backup registers or their write enable
    for (name, text) in sources() {
        assert!(!text.to_lowercase().contains("bkp"), "{name}");
    }
}

/// One start as run.rs handles the restart count (variant R): kept at the jump, 0 at the rescue.
fn restart(model: &mut Model, drive: &Drive, words: &mut [u32; 2], by_watchdog: bool) -> bool {
    let restarts = crash_count::at_start(*words, by_watchdog);
    let kept = boot(model, restarts, || Some(drive.clone()), &mut [0; SECTOR]);
    *words = crash_count::words(kept.unwrap_or(0));
    kept.is_some()
}
const WATCHDOG: bool = true;
const OTHER_RESET: bool = false;
/// Power-on RAM.
const JUNK: [u32; 2] = [0x9C41_07E3, 0x3B2A_F00D];

#[test]
fn three_watchdog_starts_end_in_the_rescue_and_the_next_start_tries_the_app_again() {
    // a file on the drive that nobody armed changes nothing
    for drive in [Drive::new(drive(&[])), with_package(&image(7000, 2))] {
        let mut model = unit(&image(9000, 1));
        let mut words = JUNK;
        assert!(restart(&mut model, &drive, &mut words, OTHER_RESET));
        let row = [(); 7].map(|()| restart(&mut model, &drive, &mut words, WATCHDOG));
        assert_eq!(row, [true, true, false, true, true, false, true]);
        assert!(model.ops.is_empty());
    }
}

#[test]
fn a_power_on_or_a_cleared_count_ends_the_row_of_watchdog_starts() {
    let empty = Drive::new(drive(&[]));
    let mut model = unit(&image(9000, 1));
    for (ram, by_watchdog, count) in [
        (JUNK, OTHER_RESET, 0),                             // power-on
        (crash_count::words(2), OTHER_RESET, 0), // software reset, or a debugger attached
        (crash_count::words(0), WATCHDOG, 1),    // cleared by the app
        ([crash_count::words(2)[0], JUNK[1]], WATCHDOG, 1), // damaged check value
    ] {
        let mut words = JUNK;
        assert!(
            restart(&mut model, &empty, &mut words, WATCHDOG)
                && restart(&mut model, &empty, &mut words, WATCHDOG)
        );
        assert_eq!(words, crash_count::words(2));
        words = ram;
        assert!(restart(&mut model, &empty, &mut words, by_watchdog), "{ram:x?}");
        assert_eq!(words, crash_count::words(count), "{ram:x?}");
    }
}

#[test]
fn an_armed_good_file_is_installed_at_the_third_watchdog_start() {
    let (old, new) = (image(9000, 1), image(7000, 2));
    let mut model = unit(&old);
    model.arm(true);
    let mut words = crash_count::words(2);
    assert!(restart(&mut model, &with_package(&new), &mut words, WATCHDOG));
    assert_eq!(
        (model.app(new.len()), model.armed(), words),
        (&new[..], false, crash_count::words(0))
    );

    // a file that is refused, and the package that is installed already, leave the same app: rescue
    let mut broken = file(&new);
    broken[3000] ^= 1;
    for drive in [Drive::new(drive(&[("REOWON.UPP", broken)])), with_package(&old)] {
        let mut model = unit(&old);
        model.arm(true);
        assert!(!restart(&mut model, &drive, &mut crash_count::words(2), WATCHDOG));
        assert_eq!(model.app(old.len()), old);
    }
}

/// COMPUTED, not measured: cycles of the `crc_flash` loop in chip.rs, longest image.
/// HYPOTHESIS: the computed cycle count holds on the unit; a measured boot above the bound would
/// show it wrong.
#[test]
fn boot_time_added_by_the_app_check_is_at_most_150_ms() {
    // one check per normal boot, one CRC word per flash word
    let mut model = unit(&image(9000, 1));
    model.crc_words = 0;
    assert!(start(&mut model, &Drive::new(drive(&[]))));
    assert_eq!(model.crc_words, 9000 / 4);
    // Cortex-M4 cycles for 8 words: 2 x (ldmia of 4 = 5, 4 rbit = 4, 4 str that each wait for the
    // CRC unit's 4 AHB clocks = 16) + cmp + taken branch = 4
    let loop_cycles = 2 * (5 + 4 + 16) + 4;
    let words = u64::from(APP_MAX / 4);
    let ms = |cycles: u64, hz: u64| cycles as f64 * 1000.0 / hz as f64;
    let zero_wait = words * loop_cycles / 8;
    // above 256 KB the flash is not zero-wait: 20 extra clocks per word at 120 MHz (assumed)
    let slow_words = u64::from(RECORD - 0x0804_0000) / 4;
    let fast_clock = ms(zero_wait + slow_words * 20, 120_000_000);
    let crystal_failed = ms(zero_wait, 8_000_000);
    println!(
        "app check of {APP_MAX} B: {fast_clock:.1} ms at 120 MHz, {crystal_failed:.1} ms at 8 MHz"
    );
    assert!(fast_clock <= 150.0 && crystal_failed <= 150.0);
}

// ----------------------------------------------------------- the RAM loader start from the drive

/// A RAM loader image of `len` bytes with `header` and the CRC-32 (zlib) that fits its bytes, the
/// CRC word read as zero (as `settings::loader_image::check` computes it).
fn ramload_with(header: loader_image::Header, len: usize) -> Vec<u8> {
    let mut img: Vec<u8> = (0..len).map(|i| (i * 13 + 7) as u8).collect();
    img[..loader_image::LEN].copy_from_slice(&header.pack(0));
    let crc = zlib(&img);
    img[..loader_image::LEN].copy_from_slice(&header.pack(crc));
    img
}

/// A good RAM loader image linked at `LINK_ADDR` with `entry_offset`.
fn ramload(len: usize, entry_offset: u32) -> Vec<u8> {
    ramload_with(
        loader_image::Header {
            link_addr: loader_image::LINK_ADDR,
            entry_offset,
            image_length: len as u32,
            loader_version: 3,
        },
        len,
    )
}

/// `loader::load` of the file `1:/RAMLOAD.BIN` from `files`, with the image buffer that stands for
/// the RAM at `LINK_ADDR`.
fn load(model: &mut Model, files: &[(&str, Vec<u8>)]) -> Result<u32, NoLoader> {
    let drive = Drive::new(drive(files));
    let mut image = Box::new([0u8; loader_image::MAX_LEN]);
    loader::load(model, &mut ReadOnly(drive), &mut image)
}

/// The bootloader does not start a loader from `files`; the cause is `why`. The caller (run.rs)
/// serves the rescue drive, exactly as without a file.
fn loader_refused(files: &[(&str, Vec<u8>)], why: NoLoader) {
    let mut model = Model::new();
    assert_eq!(load(&mut model, files), Err(why));
}

#[test]
fn the_bootloader_starts_a_good_ram_loader_read_straight_to_its_link_address() {
    let img = ramload(2000, 0x41);
    let mut model = Model::new();
    let drive = Drive::new(drive(&[("RAMLOAD.BIN", img.clone())]));
    let mut image = Box::new([0u8; loader_image::MAX_LEN]);
    let entry = loader::load(&mut model, &mut ReadOnly(drive), &mut image).unwrap();
    // the branch target is LINK_ADDR + entry_offset
    assert_eq!(entry, loader_image::LINK_ADDR + 0x41);
    // read straight to LINK_ADDR and left byte for byte as on the drive (the check puts the CRC
    // word back)
    assert_eq!(&image[..img.len()], &img[..]);
    assert!(image[img.len()..].iter().all(|&b| b == 0), "nothing written past the image");
}

#[test]
fn refuses_a_ram_loader_with_a_damaged_header() {
    let mut img = ramload(2000, 0x41);
    img[0] ^= 0xFF; // the magic
    loader_refused(&[("RAMLOAD.BIN", img)], NoLoader::Image(loader_image::Refusal::NoHeader));
}

#[test]
fn refuses_a_ram_loader_linked_at_another_address() {
    let img = ramload_with(
        loader_image::Header {
            link_addr: loader_image::LINK_ADDR - 0x2000,
            entry_offset: 0x41,
            image_length: 2000,
            loader_version: 3,
        },
        2000,
    );
    loader_refused(&[("RAMLOAD.BIN", img)], NoLoader::Image(loader_image::Refusal::LinkAddress));
}

#[test]
fn refuses_a_ram_loader_with_a_wrong_crc() {
    let mut img = ramload(2000, 0x41);
    img[1000] ^= 1; // a code byte after the header: the stored CRC does not match it
    loader_refused(&[("RAMLOAD.BIN", img)], NoLoader::Image(loader_image::Refusal::Crc));
}

#[test]
fn refuses_a_ram_loader_file_longer_than_the_image_region() {
    // one byte past MAX_LEN: refused before a byte is read (the buffer is exactly MAX_LEN)
    let img = ramload(loader_image::MAX_LEN + 1, 0x41);
    loader_refused(&[("RAMLOAD.BIN", img)], NoLoader::Image(loader_image::Refusal::Length));
}

#[test]
fn refuses_a_ram_loader_file_too_short_for_a_header() {
    let img = vec![0xAAu8; loader_image::LEN - 1];
    loader_refused(&[("RAMLOAD.BIN", img)], NoLoader::Image(loader_image::Refusal::Length));
}

#[test]
fn no_such_file_and_an_unreadable_drive_both_leave_the_rescue_drive() {
    // no file at all
    loader_refused(&[("OTHER.BIN", vec![0; 100])], NoLoader::NoFile);
    // a drive that answers no read: the mount fails, nothing is started
    #[derive(Clone)]
    struct DeadDrive;
    impl Source for DeadDrive {
        fn read(&mut self, _: u32, _: &mut [u8]) -> Result<(), ReadFault> {
            Err(ReadFault)
        }
    }
    let mut model = Model::new();
    let mut image = Box::new([0u8; loader_image::MAX_LEN]);
    assert_eq!(
        loader::load(&mut model, &mut ReadOnly(DeadDrive), &mut image),
        Err(NoLoader::NoFile)
    );
}

#[test]
fn a_held_system_key_serves_the_rescue_drive_and_never_the_ram_loader() {
    // run.rs attempts the loader only inside the `!(rescue_key_held ...)` guard: a held System key
    // makes the guard false, so the whole block (the package update and the loader) is skipped and
    // the rescue drive is served, whatever file is on the drive.
    let run = sources().into_iter().find(|(name, _)| name == "run.rs").unwrap().1;
    let guard = run.find("!(rescue_key_held").expect("the key guard");
    let load_at = run.find("loader::load").expect("the loader start");
    let jump_at = run.find("jump_loader").expect("the loader jump");
    let rescue_at = run.find("no_app(chip").expect("the rescue / wait that follows");
    assert!(guard < load_at && load_at < jump_at, "the loader start sits inside the key guard");
    assert!(jump_at < rescue_at, "the loader is tried before the rescue drive is served");
}

#[test]
fn a_valid_app_or_a_package_is_served_as_before_with_a_ram_loader_file_present() {
    let loader_file = ("RAMLOAD.BIN", ramload(2000, 0x41));
    // a valid app, not armed: it starts, nothing is flashed, the loader file is never read
    let app = image(9000, 1);
    let mut model = unit(&app);
    let disk = Drive::new(drive(&[loader_file.clone(), ("REOWON.UPP", file(&app))]));
    assert!(boot(&mut model, 0, || Some(disk.clone()), &mut [0; SECTOR]).is_some());
    assert!(model.ops.is_empty());
    // an armed package is checked and written as before, the loader file beside it
    let new = image(7000, 2);
    let mut model = unit(&image(3000, 1));
    model.arm(true);
    let disk = Drive::new(drive(&[loader_file, ("REOWON.UPP", file(&new))]));
    assert!(start(&mut model, &disk));
    assert_eq!(model.app(new.len()), new);
}

#[test]
fn the_link_script_frees_the_ram_loader_image_region() {
    // the two numbers of the link-time check (build.rs) are LINK_ADDR and LINK_ADDR + MAX_LEN
    let link = include_str!(concat!(env!("OUT_DIR"), "/link.x"));
    assert_eq!(loader_image::LINK_ADDR, 0x2000_2000);
    assert_eq!(loader_image::LINK_ADDR as usize + loader_image::MAX_LEN, 0x2000_8000);
    assert!(
        link.contains("ASSERT(_ebss <= 0x20002000,"),
        "the bootloader statics stay below the image region"
    );
    assert!(
        link.contains("ASSERT(_boot_stack_top - 4096 >= 0x20008000,"),
        "the bootloader stack stays above the image region"
    );
}

// -------------------------------------------------------------------------------- supporting tests

/// Files of src/ that `sources()` leaves out, each with its reason. Every other *.rs file is read.
const NOT_IMAGE_SOURCES: &[(&str, &str)] = &[
    ("tests.rs", "test code, not in an image"),
    ("tests_areas.rs", "test code, not in an image"),
    ("tests_garbage.rs", "test code, not in an image"),
    ("tests_install.rs", "test code, not in an image"),
    ("tests_rescue_usb.rs", "test code, not in an image"),
    ("tests_restore.rs", "test code, not in an image"),
];

/// Source lines without comments: every *.rs file of src/ except `NOT_IMAGE_SOURCES`.
fn sources() -> Vec<(String, String)> {
    let root = env!("CARGO_MANIFEST_DIR");
    let mut names: Vec<String> = std::fs::read_dir(format!("{root}/src"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".rs"))
        .collect();
    names.sort();
    for (name, _) in NOT_IMAGE_SOURCES {
        assert!(names.contains(&String::from(*name)), "{name} is not in src/: drop its exception");
    }
    for name in &names {
        let test = name.starts_with("tests");
        let listed = NOT_IMAGE_SOURCES.iter().any(|(listed, _)| listed == name);
        assert_eq!(
            test, listed,
            "{name}: a test file is listed in NOT_IMAGE_SOURCES, nothing else is"
        );
    }
    names
        .into_iter()
        .filter(|name| !NOT_IMAGE_SOURCES.iter().any(|(listed, _)| listed == name))
        .map(|name| {
            let text = std::fs::read_to_string(format!("{root}/src/{name}")).unwrap();
            let code = text.lines().map(|line| format!("{}\n", line.split("//").next().unwrap()));
            (name, code.collect())
        })
        .collect()
}

#[test]
fn a_power_cut_in_any_flash_operation_ends_in_the_new_app() {
    let (old, new) = (image(5000, 1), image(4099, 2));
    let drive = with_package(&new);
    let mut armed = unit(&old);
    armed.arm(true);
    let mut whole = armed.clone();
    assert!(start(&mut whole, &drive));
    let total = whole.ops.len();
    assert!(total > 500);
    for cut in 0..total {
        let mut model = armed.clone();
        model.cut = Some(cut);
        start(&mut model, &drive);
        model.cut = None;
        model.ops.clear();
        assert!(start(&mut model, &drive), "cut in operation {cut}: next boot");
        assert_eq!(model.app(new.len()), new, "cut in operation {cut}");
        assert!(!model.armed(), "cut in operation {cut}");
    }
}

#[test]
fn a_cut_between_record_and_flag_does_not_flash_twice() {
    let app = image(5000, 1);
    let mut model = unit(&app);
    model.arm(true);
    assert!(start(&mut model, &with_package(&app)));
    assert!(!model.armed());
    assert!(
        model
            .ops
            .iter()
            .all(|op| matches!(op, Op::Erase(a) | Op::Program(a, _) if *a >= STATUS_PAGE))
    );
}

#[test]
fn flag_set_and_no_file_starts_the_app_and_keeps_the_flag() {
    let mut model = unit(&image(5000, 1));
    model.arm(true);
    assert!(start(&mut model, &Drive::new(drive(&[]))));
    assert!(boot(&mut model, 0, || None::<Drive>, &mut [0; SECTOR]).is_some(), "drive dead");
    assert!(model.armed() && model.ops.is_empty());
}

#[test]
fn refuses_lengths_that_do_not_fit_the_file_or_the_flash() {
    let whole = file_with(&image(9000, 2), &[7; 5000]);
    for (at, value, why) in [
        (0x24, 0, Refused::AppLength),
        (0x24, 7, Refused::AppLength),
        (0x24, APP_MAX + 1, Refused::AppLength),
        (0x24, u32::MAX, Refused::AppLength),
        (0x24, 9001, Refused::CutShort),
        (0x24, 8999, Refused::TooLong),
        (0x2C, 5001, Refused::CutShort),
        (0x2C, u32::MAX, Refused::CutShort),
        (0x2C, 4999, Refused::TooLong),
        (0x2C, 0, Refused::TooLong),
    ] {
        assert_refused(edited(whole.clone(), &[(at, value)]), why);
    }
    // one byte longer than the space below the record
    assert_refused(file(&image(APP_MAX as usize + 1, 2)), Refused::AppLength);
}

#[test]
fn crc_equals_zlib_for_every_tail_length() {
    let mut model = Model::new();
    let text = b"123456789";
    let mut c = crc::Crc::start(&mut model);
    c.feed(&mut model, text);
    assert_eq!(c.finish(&mut model), 0xCBF4_3926);
    let data = image(64, 9);
    model.mem[(APP_BASE - FLASH) as usize..][..64].copy_from_slice(&data);
    for len in 8..=64 {
        assert_eq!(crc::of_flash(&mut model, APP_BASE, len), zlib(&data[..len as usize]), "{len}");
    }
    assert_eq!(valid_app(&mut model), None);
}

#[test]
fn a_crc_up_to_the_end_of_the_flash_reads_no_word_behind_it() {
    let mut model = Model::new();
    let last_page = CALIBRATION.end - PAGE;
    let wanted = zlib(&model.mem[(last_page - FLASH) as usize..]);
    assert_eq!(crc::of_flash(&mut model, last_page, PAGE), wanted);
}

#[test]
#[should_panic = "no multiple of 4"]
fn a_part_after_one_with_a_tail_is_refused() {
    let mut model = Model::new();
    let mut c = crc::Crc::start(&mut model);
    c.feed(&mut model, b"12345");
    c.feed(&mut model, b"6789");
}

#[test]
fn only_whole_words_of_the_flash_are_readable() {
    assert!(readable(FLASH) && readable(CALIBRATION.end - 4));
    for address in [FLASH - 4, FLASH + 2, CALIBRATION.end - 2, CALIBRATION.end, RAM_START] {
        assert!(!readable(address), "{address:#x}");
    }
}

#[test]
fn layout_agrees_with_the_link_script() {
    let link = include_str!("../link.x");
    assert!(link.contains("LENGTH = 0x5800") && FLASH + 0x5800 <= APP_BASE);
    assert_eq!(STATUS_PAGE, 0x0807_D000);
    assert_eq!(settings::upgrade_record::PAGE_BYTES, PAGE as usize);
}

/// What the rescue does after a host write: `before` is on the drive when the rescue starts,
/// `after` once the host is quiet.
fn rescue_flashes(model: &mut Model, before: &Drive, after: &Drive) -> bool {
    let mut seen = check(model, &mut ReadOnly(before.clone()), &mut [0; SECTOR]).ok();
    host_brought_package(model, &mut ReadOnly(after.clone()), &mut seen, &mut [0; SECTOR])
}

/// The drive after a host mount: the host has written (here a volume label), the files are as
/// before.
fn mounted(drive: &Drive) -> Drive {
    let mut disk = MemDisk::new(drive.data.to_vec());
    let root = Volume::mount(&mut disk).unwrap().root as usize;
    let free = (root..).step_by(32).find(|&at| disk.d[at] == 0).unwrap();
    disk.d[free..free + 12].copy_from_slice(b"HOST       \x08");
    Drive::new(disk.d)
}

#[test]
fn rescue_host_mount_write_with_the_installed_package_on_the_drive_does_not_restart() {
    let app = image(9000, 1);
    let mut model = unit(&app);
    let left = with_package(&app);
    assert!(!rescue_flashes(&mut model, &left, &mounted(&left)));
    // the host copies the installed package itself: nothing to flash either
    assert!(!rescue_flashes(&mut model, &Drive::new(drive(&[])), &left));
    assert!(model.ops.is_empty());
}

#[test]
fn rescue_host_mount_write_does_not_flash_an_older_package_left_on_the_drive() {
    let mut model = unit(&image(9000, 1));
    let left = with_package(&image(7000, 2));
    assert!(!rescue_flashes(&mut model, &left, &mounted(&left)));
}

#[test]
fn rescue_flashes_the_package_the_host_brings() {
    let (app, old, new) = (image(9000, 1), image(7000, 2), image(9000, 3));
    let empty = Drive::new(drive(&[]));
    let mut model = unit(&app);
    for before in [&empty, &with_package(&app), &with_package(&old)] {
        assert!(rescue_flashes(&mut model, before, &with_package(&new)));
    }
    // the same older package copied again lies in other clusters
    let again = Drive::new(drive(&[("OTHER.BIN", vec![0; 5000]), ("REOWON.UPP", file(&old))]));
    assert!(rescue_flashes(&mut model, &with_package(&old), &again));
    // deleted, looked at, then copied to the same place
    let mut seen = check(&mut model, &mut ReadOnly(with_package(&old)), &mut [0; SECTOR]).ok();
    for (drive, flash) in [(&empty, false), (&with_package(&old), true)] {
        assert_eq!(
            host_brought_package(
                &mut model,
                &mut ReadOnly(drive.clone()),
                &mut seen,
                &mut [0; SECTOR]
            ),
            flash
        );
    }
    // no good package: nothing to flash
    let mut broken = file(&new);
    broken[3000] ^= 1;
    let broken = Drive::new(drive(&[("REOWON.UPP", broken)]));
    assert!(!rescue_flashes(&mut model, &empty, &broken));
}

/// The drive with the entry of REOWON.UPP changed by `edit`: the file is where it was, same bytes.
fn entry_edited(drive: &Drive, edit: impl FnOnce(&mut [u8])) -> Drive {
    let mut disk = MemDisk::new(drive.data.to_vec());
    let root = Volume::mount(&mut disk).unwrap().root as usize;
    let at = (root..).step_by(32).find(|&at| disk.d[at..at + 11] == *b"REOWON  UPP").unwrap();
    edit(&mut disk.d[at..at + 32]);
    Drive::new(disk.d)
}

#[test]
fn rescue_flashes_a_copy_that_only_has_another_write_time() {
    let mut model = unit(&image(9000, 1));
    let left = with_package(&image(7000, 2));
    // the same slot, the same first cluster, the same bytes: the host wrote the file once more
    let again =
        entry_edited(&left, |entry| entry[22..26].copy_from_slice(&[0x21, 0x43, 0x65, 0x57]));
    assert!(rescue_flashes(&mut model, &left, &again));
    // the creation time of a copy that keeps the write time (a PC copy does)
    let created =
        entry_edited(&left, |entry| entry[14..18].copy_from_slice(&[0x21, 0x43, 0x65, 0x57]));
    assert!(rescue_flashes(&mut model, &left, &created));
}

#[test]
fn rescue_leaves_a_package_alone_that_nobody_touched() {
    let mut model = unit(&image(9000, 1));
    let left = with_package(&image(7000, 2));
    assert!(!rescue_flashes(&mut model, &left, &mounted(&left)));
    // a host that only reads the file sets the day of the last access
    let read = entry_edited(&left, |entry| entry[18..20].copy_from_slice(&[0x21, 0x57]));
    assert!(!rescue_flashes(&mut model, &left, &read));
    // the entry written back as it was
    assert!(!rescue_flashes(&mut model, &left, &entry_edited(&left, |_| {})));
}

#[test]
fn rescue_without_a_valid_app_flashes_any_good_package() {
    let app = image(9000, 1);
    let mut model = unit(&app);
    model.mem[(APP_BASE - FLASH) as usize + 0x900] ^= 1;
    let left = with_package(&app);
    assert!(rescue_flashes(&mut model, &left, &mounted(&left)));
}
