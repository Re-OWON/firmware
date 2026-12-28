//! May a console read-back run now (`ReadBack::admit`).

use super::*;
use core::fmt::Write;
use fpgamap::image::Loaded;
use scope_core::readout::{Claim, Holder, ReadOut};

/// A command that reads the glass back (rows 0x60-0x65) or uploads bands over a screenshot save.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadBack {
    Shot,
    Pixels,
    Screen,
    Frame,
    Screenshot(ShotTarget),
    /// `SHADOW?` after finished spans: the composite read-back is compared with the take-run's own
    /// spans.
    TakeRunCompare,
}

/// Why a read-back does not run; its reply text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// A holder of the read-out refuses it: `ERR <command> busy`.
    Busy(ReadBack),
    /// A band push fails while the screen is drawn for the read-back, so the glass is part new,
    /// part old: `ERR <command> screen not complete, retry`.
    GlassCut(ReadBack),
    /// The FPGA image is not this app's; `read` = its id and map_rev:
    /// `ERR <command> needs the fpga image ..`.
    WrongImage { command: ReadBack, read: fpgamap::image::ImageId },
}

impl ReplyText for Refusal {
    fn write(self, out: &mut Line) {
        match self {
            Refusal::Busy(command) => {
                let _ = write!(out, "ERR {} busy\r\n", command.word());
            }
            Refusal::GlassCut(command) => {
                let _ = write!(out, "ERR {} screen not complete, retry\r\n", command.word());
            }
            Refusal::WrongImage { command, read } => out.say(crate::reply::screen::wrong_image(
                command.word(),
                fpgamap::image::EXPECTED,
                read,
            )),
        }
    }
}

impl ReadBack {
    /// The read-back of a screen command; None = it needs neither the image nor the read-out.
    pub fn of(cmd: &ScreenCmd) -> Option<ReadBack> {
        Some(match cmd {
            ScreenCmd::Shot(_) => ReadBack::Shot,
            ScreenCmd::Pixels(_) => ReadBack::Pixels,
            ScreenCmd::TestScreen(_) => ReadBack::Screen,
            ScreenCmd::Frame => ReadBack::Frame,
            ScreenCmd::Screenshot(target) => ReadBack::Screenshot(*target),
            _ => return None,
        })
    }

    /// The command word of the refusals.
    fn word(self) -> &'static str {
        match self {
            ReadBack::Shot => "SHOT?",
            ReadBack::Pixels => "PIX?",
            ReadBack::Screen => "SCREEN",
            ReadBack::Frame => "FRAME?",
            ReadBack::Screenshot(_) => "SCREENSHOT",
            ReadBack::TakeRunCompare => "SHADOW?",
        }
    }

    /// Refused on an image that is not this app's: only an image of this app's map has the rows
    /// 0x60-0x65, on another one the read-back would wait for a ready that never comes.
    pub fn check_image(self, image: &Loaded) -> Result<(), Refusal> {
        if image.is_match() {
            return Ok(());
        }
        Err(Refusal::WrongImage { command: self, read: image.id_rev() })
    }

    /// The one gate of every read-back: the image first, then the read-out arbiter as a `Shot`
    /// reader. Ok(Some(claim)) = it runs and the handler holds the claim until it returns; Ok(None)
    /// = a screenshot, which takes no claim here: the USB target only waits for a flash save's end,
    /// and that save claims `Shot` itself at its request.
    pub fn admit<'a>(
        self,
        image: &Loaded,
        readout: &'a ReadOut,
    ) -> Result<Option<Claim<'a>>, Refusal> {
        match self {
            // Only upload bands.
            ReadBack::Screen | ReadBack::Frame => {}
            ReadBack::Shot
            | ReadBack::Pixels
            | ReadBack::Screenshot(_)
            | ReadBack::TakeRunCompare => self.check_image(image)?,
        }
        let claim = match self {
            ReadBack::Screenshot(target) => {
                let busy = match target {
                    ShotTarget::Usb => readout.is_held(Holder::Shot),
                    ShotTarget::Flash => readout.refusing(Holder::Shot).is_some(),
                };
                (!busy).then_some(None)
            }
            _ => readout.claim(Holder::Shot).map(Some),
        };
        claim.ok_or(Refusal::Busy(self))
    }
}
