//! Screenshot(target flash) (user 12-11; console SCREENSHOT FLASH, Save -> File -> Image): IMAGE<n>.BMP in the drive root (stock names image1..8, ../docs/28), filled by
//! fpgamap::glass::shot one cluster per main-loop pass, built in the lent MSC block (USB, keys and the watchdog are served in between).
//! An existing IMAGE<n>.BMP of the BMP size is overwritten in place; a new one is created (FAT + root entry change ->
//! msc UNIT ATTENTION, the host drops its cached view). The SPI0 flash is used only while no MSC transfer runs
//! (msc::Disk::lend), as the settings saver does.
//! Generic over the drive (`Lend`) and the FPGA bus (host tests tests/shot.rs); fw shot_io.rs passes
//! drive::Drive, FpgaBus and the read-out arbiter.

use crate::{Lend, LendDeadline, Outcome, SaveTail};
use fat::{Entry, Sector, Volume};
use fpgamap::readout::{Claim, Holder, ReadOut};

use fpgamap::Bus;
use fpgamap::glass::readback::READY_TIMEOUT_US;
use fpgamap::glass::shot::{Poll, Shot, FILE_BYTES};

/// Which step of a cluster failed.
enum ClusterError {
    Capture,
    Write,
}

const NAMES: [&str; 8] = numbered_names!("IMAGE", "BMP");

struct Open {
    volume: Volume,
    entry: Entry,
    name: &'static str,
    started_ms: u32,
}

/// The save's phase: nothing, the file name asked for (index in `NAMES`), the file open and the capture writing.
enum Phase {
    Idle,
    Request(usize),
    Open(Open),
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

    /// A capture or its file writes are running: the overlay must not change (main holds the frame upload).
    pub fn active(&self) -> bool {
        !matches!(self.phase, Phase::Idle)
    }

    /// Save -> File -> Save with Type = Image; `number` = File no. setting (0 = image1). Ignored while one runs or
    /// while `readout` refuses the Shot claim.
    pub fn request(&mut self, number: u8, readout: &'static ReadOut) {
        if !self.active() {
            if let Some(claim) = readout.claim(Holder::Shot) {
                self.claim = Some(claim);
                self.phase = Phase::Request((number as usize).min(NAMES.len() - 1));
            }
        }
    }

    /// One pass of the save; the claim is released with the save's end.
    pub fn poll(
        &mut self,
        fpga: &mut impl Bus,
        ms: u32,
        wait_us: impl Fn(u32),
        drive: &mut impl Lend,
    ) -> Option<Outcome> {
        let o = self.poll_save(fpga, ms, wait_us, drive);
        if !self.active() {
            self.claim = None;
        }
        o
    }

    fn poll_save(
        &mut self,
        fpga: &mut impl Bus,
        ms: u32,
        wait_us: impl Fn(u32),
        drive: &mut impl Lend,
    ) -> Option<Outcome> {
        if let Phase::Request(n) = self.phase {
            if !drive.present() {
                self.phase = Phase::Idle;
                return Some(outcome("No drive", NAMES[n], ms, ms, &self.shot));
            }
            let r = drive.lend(|d, sector| open(d, sector, NAMES[n]));
            match self.deadline.settle(r, ms) {
                Err(false) => return None, // MSC transfer in progress: next pass
                Err(true) => {
                    self.phase = Phase::Idle;
                    return Some(outcome("Busy", NAMES[n], ms, ms, &self.shot));
                }
                Ok(Err(note)) => {
                    self.phase = Phase::Idle;
                    return Some(outcome(note, NAMES[n], ms, ms, &self.shot));
                }
                Ok(Ok((volume, entry, created))) => {
                    if created {
                        drive.medium_changed();
                    }
                    self.shot.start(fpga, ms);
                    self.phase = Phase::Open(Open { volume, entry, name: NAMES[n], started_ms: ms });
                    return None;
                }
            }
        }
        let Phase::Open(o) = &self.phase else { return None };
        let note = match self.shot.poll(fpga, ms) {
            Poll::Busy => return None,
            Poll::Cluster(c) => {
                let shot = &mut self.shot;
                let r = drive.lend(|d, sector: &mut Sector| {
                    shot.fill(fpga, c, sector, &wait_us, READY_TIMEOUT_US).map_err(|_| ClusterError::Capture)?;
                    o.volume.write_cluster(d, o.name, &o.entry, c, sector).map_err(|_| ClusterError::Write)
                });
                match self.deadline.settle(r, ms) {
                    Err(false) => return None, // MSC transfer in progress: next pass
                    Err(true) => {
                        self.shot.abort(fpga);
                        "Busy"
                    }
                    Ok(Ok(())) => {
                        self.shot.written();
                        return None;
                    }
                    Ok(Err(ClusterError::Capture)) => "Error", // fill released 0xA5
                    Ok(Err(ClusterError::Write)) => {
                        self.shot.abort(fpga);
                        "Error"
                    }
                }
            }
            // a window accepted without seeing ready 0 (0xA4 stuck at 1) may hold stale pixels.
            Poll::Done if self.shot.readback.zero_missed > 0 => "Error",
            Poll::Done => "Saved",
            Poll::Failed(_) => "Error",
        };
        // the host drops a view it read before or during the shot (also after an in-place rewrite).
        drive.medium_changed();
        let r = outcome(note, o.name, o.started_ms, ms, &self.shot);
        self.phase = Phase::Idle;
        Some(r)
    }
}

/// Find or create the file (None from lend = busy).
fn open<D: fat::Disk>(d: &mut D, sector: &mut Sector, name: &str) -> Result<(Volume, Entry, bool), &'static str> {
    let volume = Volume::mount(d).map_err(|_| "No drive")?;
    // Exists: another file under this name, never overwritten
    volume.open_len(d, sector, name, FILE_BYTES).map(|found| (volume, found.0, found.1)).map_err(crate::note)
}

fn outcome(note: &'static str, name: &'static str, started_ms: u32, ms: u32, s: &Shot) -> Outcome {
    Outcome::new(note, name, started_ms, ms, SaveTail::Ready0 { seen: s.readback.zero_seen, missed: s.readback.zero_missed })
}
