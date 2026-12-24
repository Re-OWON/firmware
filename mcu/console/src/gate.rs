//! May a console read-back run now (`ReadBack::admit`), and which commands hold the main-loop pass (`holds_pass`).

use super::*;
use fpgamap::image::Loaded;
use fpgamap::readout::{Claim, Holder, ReadOut};

/// A command that reads the glass back (rows 0x60-0x65) or uploads bands over a screenshot save.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ReadBack {
    Shot,
    Pixels,
    BusWriteTest,
    Screen,
    Frame,
    Screenshot(ShotTarget),
    /// `SHADOW?` after finished spans: the composite read-back is compared with the shadow's own spans.
    ShadowCompare,
}

/// Why a read-back does not run; its reply text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refusal {
    /// A holder of the read-out refuses it: `ERR <command> busy`.
    Busy(ReadBack),
    /// The FPGA image is not this app's; `read` = its id and map_rev: `ERR <command> needs the fpga image ..`.
    WrongImage { command: ReadBack, read: (u16, u16) },
}

impl ReplyText for Refusal {
    fn write(self, out: &mut Line) {
        match self {
            Refusal::Busy(command) => {
                let _ = write!(out, "ERR {} busy\r\n", command.word());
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
            ScreenCmd::BusWriteTest(_) => ReadBack::BusWriteTest,
            ScreenCmd::Screen(_) => ReadBack::Screen,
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
            ReadBack::BusWriteTest => "XW",
            ReadBack::Screen => "SCREEN",
            ReadBack::Frame => "FRAME?",
            ReadBack::Screenshot(_) => "SCREENSHOT",
            ReadBack::ShadowCompare => "SHADOW?",
        }
    }

    /// Refused on an image that is not this app's: only an image of this app's map has the rows 0x60-0x65, on another one
    /// the read-back would wait for a ready that never comes.
    pub fn check_image(self, image: &Loaded) -> Result<(), Refusal> {
        if image.is_match() {
            return Ok(());
        }
        Err(Refusal::WrongImage { command: self, read: image.id_rev() })
    }

    /// The one gate of every read-back: the image first, then the read-out arbiter as a `Shot` reader. Ok(Some(claim)) =
    /// it runs and the handler holds the claim until it returns; Ok(None) = a screenshot, which takes no claim here: the
    /// USB target only waits for a flash save's end, and that save claims `Shot` itself at its request.
    pub fn admit<'a>(
        self,
        image: &Loaded,
        readout: &'a ReadOut,
    ) -> Result<Option<Claim<'a>>, Refusal> {
        match self {
            // They only upload bands: no image check.
            ReadBack::Screen | ReadBack::Frame => {}
            // Its handler reads the image from the FPGA again and checks that one.
            ReadBack::BusWriteTest => {}
            ReadBack::Shot
            | ReadBack::Pixels
            | ReadBack::Screenshot(_)
            | ReadBack::ShadowCompare => self.check_image(image)?,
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

/// LOOP? (fw console_cmd/loop_stat.rs): the test commands whose handler holds its main-loop pass for a whole read-back of the glass,
/// so that pass is exempt (as a save): SHOT? (finish the sweep + the 0x60-0x65 composite compare, 0.7-0.9 s on the
/// unit), FRAME?, SCREENSHOT [FLASH] (its request pass finishes a full sweep), XR (BusReadTest). A refused one (busy) is a short
/// pass marked too: harmless. PIX? (16 words) stays counted.
pub fn holds_pass(action: &Action) -> bool {
    matches!(
        action,
        Action::Screen(ScreenCmd::Shot(_))
            | Action::Screen(ScreenCmd::Frame)
            | Action::Screen(ScreenCmd::Screenshot(_))
            | Action::Probe(ProbeCmd::BusReadTest(_))
    )
}
