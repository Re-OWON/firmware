//! The flash chips as files of one directory: each file is a whole chip and has its exact size.

use ramloader::fpga_image::SPI1_SIZE;
use ramloader::layout::{CALIBRATION, DRIVE_BYTES, FLASH_BASE, OPT, Space};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;
use std::path::Path;

/// One chip: its file, and the address of its first byte in the space.
struct Chip {
    name: &'static str,
    space: Space,
    start: u32,
    size: u32,
}

const CHIPS: [Chip; 4] = [
    Chip {
        name: "internal.bin",
        space: Space::Internal,
        start: FLASH_BASE,
        size: CALIBRATION.end - FLASH_BASE,
    },
    Chip {
        name: "option.bin",
        space: Space::Internal,
        start: OPT.start,
        size: OPT.end - OPT.start,
    },
    Chip { name: "drive.bin", space: Space::Spi0, start: 0, size: DRIVE_BYTES },
    Chip { name: "fpga.bin", space: Space::Spi1, start: 0, size: SPI1_SIZE },
];

pub struct ChipFiles([File; CHIPS.len()]);

impl ChipFiles {
    /// Opens the files and hands the content of each to `load` with its space and first address.
    pub fn open(
        dir: &Path,
        mut load: impl FnMut(Space, u32, &[u8]) -> Result<(), String>,
    ) -> Result<ChipFiles, String> {
        let mut files = Vec::new();
        for Chip { name, space, start, size } in CHIPS {
            let path = dir.join(name);
            let fault = |fault: std::io::Error| format!("{}: {fault}", path.display());
            let file = OpenOptions::new().read(true).write(true).open(&path).map_err(fault)?;
            let found = file.metadata().map_err(fault)?.len();
            if found != u64::from(size) {
                return Err(format!("{}: {found} bytes, not {size}", path.display()));
            }
            let mut bytes = vec![0; size as usize];
            file.read_exact_at(&mut bytes, 0).map_err(fault)?;
            load(space, start, &bytes)?;
            files.push(file);
        }
        files.try_into().map(ChipFiles).map_err(|_| "a chip without a file".into())
    }

    pub fn write(&self, space: Space, address: u32, bytes: &[u8]) -> Result<(), String> {
        let end = address + bytes.len() as u32;
        let (chip, file) = CHIPS
            .iter()
            .zip(&self.0)
            .find(|(chip, _)| {
                chip.space == space && chip.start <= address && end <= chip.start + chip.size
            })
            .ok_or_else(|| format!("no file holds {space:?} {address:#x}"))?;
        file.write_all_at(bytes, u64::from(address - chip.start))
            .map_err(|fault| format!("{}: {fault}", chip.name))
    }
}
