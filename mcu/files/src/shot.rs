//! Screenshot (console SCREENSHOT FLASH, Save -> File -> Image): IMAGE<n>.BMP in the drive root
//! (names image1..8, a format the original firmware also writes), filled by `fpgamap::glass::shot`
//! one cluster per main-loop pass, built in the lent MSC block. An existing IMAGE<n>.BMP of the BMP
//! size is written over; a new one is created. The block with the BMP header is written last. Write
//! order and what a power cut leaves: README.md, section "shot".

// A failed new file would be full size over stale clusters, hence the removal. The SPI0 flash is
// used only while no MSC transfer runs (usb_disk::Disk::lend), as the settings saver does. Generic
// over the drive (`Lend`) and the FPGA bus (host tests tests/shot.rs); fw shot_io.rs passes
// drive::Drive, FpgaBus and the read-out arbiter.

use crate::partial::Partial;
use crate::{FileName, FileResult, Lend, LendDeadline, Outcome, SaveTail};
use fat::{Sector, Volume};
use scope_core::readout::{Claim, Holder, ReadOut};

use fpgamap::Bus;
use fpgamap::glass::readback::Waiter;
use fpgamap::glass::shot::{FILE_BYTES, FILE_CLUSTERS, Poll, Shot};

/// Which step of a cluster failed.
enum ClusterError {
    Capture,
    Write,
}

#[derive(Clone, Copy)]
struct Open {
    file: Partial,
    name: FileName,
    started_ms: u32,
    /// The file was created by this save (not an existing one rewritten in place).
    created: bool,
}

/// The save's phase: nothing, the file asked for, the file open and the capture writing, the file
/// of a failed save to remove (outcome already given; needs neither the frame upload nor the Shot
/// claim).
enum Phase {
    Idle,
    Request {
        name: FileName,
        /// The first pass of the request (the drive may refuse its lend for a while).
        since_ms: Option<u32>,
    },
    Open(Open),
    Remove(Partial),
}

pub struct ShotIo {
    shot: Shot,
    phase: Phase,
    deadline: LendDeadline,
    /// The Shot claim of the read-out arbiter, from the request to the end of the save.
    claim: Option<Claim<'static>>,
}

impl Default for ShotIo {
    fn default() -> Self {
        Self::new()
    }
}

impl ShotIo {
    pub const fn new() -> Self {
        ShotIo { shot: Shot::new(), phase: Phase::Idle, deadline: LendDeadline::new(), claim: None }
    }

    /// A capture or its file writes are running: the overlay must not change (main holds the frame
    /// upload).
    pub fn active(&self) -> bool {
        matches!(self.phase, Phase::Request { .. } | Phase::Open(_))
    }

    /// Nothing runs and nothing is left to do (the file of a failed save waits to be removed:
    /// `poll` must still be called).
    pub fn idle(&self) -> bool {
        matches!(self.phase, Phase::Idle)
    }

    /// The picture file while it is not whole: a new one from its creation to its last cluster (or
    /// its removal), an older one of that name from the first cluster written over it.
    pub(crate) fn unfinished(&self) -> Option<Partial> {
        match &self.phase {
            Phase::Open(o)
                if (u32::from(!o.created)..FILE_CLUSTERS)
                    .contains(&self.shot.clusters_written()) =>
            {
                Some(o.file)
            }
            Phase::Remove(file) => Some(*file),
            _ => None,
        }
    }

    /// `FileSave::cut` of the screenshot: the power drops or the scope restarts.
    pub fn cut(&self, drive: &mut impl Lend) {
        if let Some(file) = self.unfinished() {
            crate::remove_unfinished(drive, &file, 0);
        }
    }

    /// Save -> File -> Save with Type = Image; `number` = File no. setting (0 = image1). false =
    /// not taken (one runs or its failed file is still to remove, or `readout` refuses the Shot
    /// claim); the running save is not disturbed.
    #[must_use]
    pub fn request(&mut self, number: u8, readout: &'static ReadOut) -> bool {
        if !self.idle() {
            return false;
        }
        let Some(claim) = readout.claim(Holder::Shot) else { return false };
        self.claim = Some(claim);
        self.phase = Phase::Request { name: FileName::Image(number), since_ms: None };
        true
    }

    /// One pass of the save; the claim is released with the save's end.
    pub fn poll(
        &mut self,
        fpga: &mut impl Bus,
        ms: u32,
        waiter: &mut impl Waiter,
        drive: &mut impl Lend,
    ) -> Option<Outcome> {
        let o = self.poll_save(fpga, ms, waiter, drive);
        if !self.active() {
            self.claim = None;
        }
        o
    }

    fn poll_save(
        &mut self,
        fpga: &mut impl Bus,
        ms: u32,
        waiter: &mut impl Waiter,
        drive: &mut impl Lend,
    ) -> Option<Outcome> {
        if let Phase::Remove(file) = &self.phase {
            if crate::remove_failed(drive, file, 0) {
                self.phase = Phase::Idle;
            }
            return None;
        }
        if let Phase::Request { name, since_ms } = &mut self.phase {
            let (name, since) = (*name, *since_ms.get_or_insert(ms));
            if !drive.present() {
                self.phase = Phase::Idle;
                return Some(outcome(FileResult::NoDrive, name, since, ms));
            }
            let r = drive.lend(|d, sector| open(d, sector, name.text(&mut [0; 12])));
            match self.deadline.settle(r, ms) {
                Err(false) => return None, // MSC transfer in progress: next pass
                Err(true) => {
                    self.phase = Phase::Idle;
                    return Some(outcome(FileResult::Busy, name, since, ms));
                }
                Ok(Err(note)) => {
                    self.phase = Phase::Idle;
                    return Some(outcome(note, name, since, ms));
                }
                Ok(Ok((file, created))) => {
                    if created {
                        drive.medium_changed();
                    }
                    self.shot.start(ms);
                    self.phase = Phase::Open(Open { file, name, started_ms: since, created });
                    return None;
                }
            }
        }
        let Phase::Open(o) = &self.phase else { return None };
        // a file of this save, or an older one it has written to
        let mut remove = o.created || self.shot.clusters_written() > 0;
        let note = match self.shot.poll(ms) {
            Poll::Busy => return None,
            Poll::Cluster(c) => {
                let shot = &mut self.shot;
                let mut wrote = false; // a block went to the drive
                let r = drive.lend(|d, sector: &mut Sector| {
                    let block = file_block(c);
                    let mut write = |block, sector: &Sector| {
                        wrote = true;
                        let r = o.file.volume.write_block(d, "", &o.file.entry, block, sector);
                        r.map_err(|_| ClusterError::Write)?;
                        if !o.created {
                            d.file_rewritten();
                        }
                        Ok(())
                    };
                    let mut zeroed = c != 0; // 1st capture before the older file is zeroed
                    loop {
                        let f = shot.fill(fpga, block, sector, waiter);
                        f.map_err(|_| ClusterError::Capture)?;
                        if zeroed {
                            break;
                        }
                        zeroed = true;
                        sector.fill(0);
                        write(0, sector)?;
                    }
                    write(block, sector)
                });
                remove |= wrote;
                match self.deadline.settle(r, ms) {
                    Err(false) => return None, // MSC transfer in progress: next pass
                    Err(true) => {
                        self.shot.abort();
                        FileResult::Busy
                    }
                    Ok(Ok(())) => {
                        self.shot.written();
                        return None;
                    }
                    Ok(Err(ClusterError::Capture)) => FileResult::WriteError, // fill failed
                    Ok(Err(ClusterError::Write)) => {
                        self.shot.abort();
                        FileResult::WriteError
                    }
                }
            }
            Poll::Done => FileResult::Saved,
            Poll::Failed(_) => FileResult::WriteError,
        };
        // the host drops a view it read before or during the shot (also after an in-place rewrite).
        drive.medium_changed();
        let r = outcome(note, o.name, o.started_ms, ms);
        self.phase =
            if remove && note != FileResult::Saved { Phase::Remove(o.file) } else { Phase::Idle };
        Some(r)
    }
}

/// The file block written `step`-th: block 0 with the BMP header is the last one.
fn file_block(step: u32) -> u32 {
    (step + 1) % FILE_CLUSTERS
}

/// Find or create the file (None from lend = busy).
fn open<D: fat::Disk>(
    d: &mut D,
    sector: &mut Sector,
    name: &str,
) -> Result<(Partial, bool), FileResult> {
    let volume = Volume::mount(d).map_err(|_| FileResult::NotUsable)?;
    // Exists: another file under this name, never overwritten
    volume
        .open_len(d, sector, name, FILE_BYTES)
        .map(|(entry, created)| (Partial { volume, entry }, created))
        .map_err(crate::open_error)
}

fn outcome(note: FileResult, name: FileName, started_ms: u32, ms: u32) -> Outcome {
    Outcome::new(note, name, started_ms, ms, SaveTail::None)
}
