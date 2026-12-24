//! Busy and hold rules of the console read-out commands: which `Action`s are refused while a screenshot / CSV save holds the read-out
//! (`screenshot_busy`, `readback_claim`) and which hold the main-loop pass (`holds_pass`).

use super::*;

impl ScreenCmd {
    /// The busy reply of a command that reads back or uploads the glass (SHOT?, PIX?, XW, SCREENSHOT, SCREEN, FRAME?),
    /// None = no such command, never refused by the busy gates.
    pub(crate) fn busy_line(&self) -> Option<&'static str> {
        match self {
            ScreenCmd::Shot(_) => Some("ERR SHOT? busy"),
            ScreenCmd::Pixels(_) => Some("ERR PIX? busy"),
            ScreenCmd::BusWriteTest(_) => Some("ERR XW busy"),
            ScreenCmd::Screenshot(_) => Some("ERR SCREENSHOT busy"),
            ScreenCmd::Screen(_) => Some("ERR SCREEN busy"),
            ScreenCmd::Frame => Some("ERR FRAME? busy"),
            _ => None,
        }
    }
}

impl ScreenCmd {
    /// The command word of a read-back that needs this app's FPGA image (SHOT?, PIX?, SCREENSHOT); None = any other command.
    fn image_word(&self) -> Option<&'static str> {
        match self {
            ScreenCmd::Shot(_) => Some("SHOT?"),
            ScreenCmd::Pixels(_) => Some("PIX?"),
            ScreenCmd::Screenshot(_) => Some("SCREENSHOT"),
            _ => None,
        }
    }
}

/// SHOT?, PIX? and SCREENSHOT read the screenshot rows 0x60-0x65, which only an image of this app's map has: on an image whose
/// state is not Match they would wait for a ready that never comes. The refusal at once, the wording of `XW` on a wrong
/// image (`reply::screen::wrong_image`); None = the command runs (it is no such read-back, or the image matches).
pub fn image_refusal(cmd: &ScreenCmd, image: &fpgamap::image::Loaded) -> Option<Action> {
    let word = cmd.image_word().filter(|_| !image.is_match())?;
    Some(crate::reply::screen::wrong_image(
        word,
        fpgamap::image::EXPECTED,
        (image.id, image.map_rev),
    ))
}

/// The one busy gate: the busy reply of a read-back command when `busy`, else None (run the command). A flash screenshot
/// save (fw shot_io::ShotIo::active) owns 0x60-0x65 over many passes (0x65 = 1 until its last cluster) and holds the frame
/// upload, so a second read-back (its own 0x65 = 0 at the end, a band upload first) would corrupt the BMP.
fn busy_reply(action: &Action, busy: bool) -> Option<Action> {
    match action {
        Action::Screen(cmd) if busy => cmd.busy_line().map(reply),
        _ => None,
    }
}

/// SHOT? / PIX? / XW read the screenshot buffer 0x60-0x65 as a `Shot` reader of the read-out arbiter
/// (fpgamap::readout rule table: `Shot` is refused by a Shot save and by a CSV save), not by the Shot save's own flag:
/// every holder the table lets refuse `Shot` refuses them; SCREEN n and FRAME? upload bands over the same save and take
/// the same claim, with the `ScreenCmd::busy_line` reply. Ok(Some(claim)) = the command
/// runs and holds the claim for its handler (dropped on return), Ok(None) = not a 0x60-0x65 compare / dump command (no
/// claim), Err(the busy reply) = refused. SCREENSHOT [USB|FLASH] has its own gate (`screenshot_busy`).
#[expect(
    clippy::result_large_err,
    reason = "the Err value is the console Action that is sent as the reply anyway; it is built only on the refusal path and moved once to the caller"
)]
pub fn readback_claim<'a>(
    cmd: &ScreenCmd,
    readout: &'a fpgamap::readout::ReadOut,
) -> Result<Option<fpgamap::readout::Claim<'a>>, Action> {
    let Some(busy) = cmd.busy_line().filter(|_| !matches!(cmd, ScreenCmd::Screenshot(_))) else {
        return Ok(None);
    };
    match readout.claim(fpgamap::readout::Holder::Shot) {
        Some(claim) => Ok(Some(claim)),
        None => Err(reply(busy)),
    }
}

/// `SHADOW?` after finished spans compares the composite read-back of the glass (rows 0x60-0x65) with the shadow's own
/// spans: the same image check and `Shot` claim as SHOT?. Ok(claim) = it runs and holds the claim until it returns,
/// Err(the reply) = the wrong-image refusal or the busy reply.
#[expect(
    clippy::result_large_err,
    reason = "the Err value is the console Action that is sent as the reply anyway; it is built only on the refusal path and moved once to the caller"
)]
pub fn shadow_readback_claim<'a>(
    readout: &'a fpgamap::readout::ReadOut,
    image: &fpgamap::image::Loaded,
) -> Result<fpgamap::readout::Claim<'a>, Action> {
    if !image.is_match() {
        return Err(crate::reply::screen::wrong_image(
            "SHADOW?",
            fpgamap::image::EXPECTED,
            (image.id, image.map_rev),
        ));
    }
    readout.claim(fpgamap::readout::Holder::Shot).ok_or_else(|| reply("ERR SHADOW? busy"))
}

/// The busy gate of SCREENSHOT (fw/src/console_cmd/screen.rs `screenshot`): the USB target only reads the glass back to the console, so it
/// is busy only while a flash screenshot save holds the read-back (`shot_held` = the Shot holder); the flash target also
/// takes the BMP file's frame and needs the read-out arbiter free of a CSV save (`shot_refused` = `refusing(Shot)` is
/// some: a Shot or Csv holder). Other actions: `shot_held`.
pub fn screenshot_busy(action: &Action, shot_held: bool, shot_refused: bool) -> Option<Action> {
    match action {
        Action::Screen(ScreenCmd::Screenshot(ShotTarget::Flash)) => {
            busy_reply(action, shot_refused)
        }
        _ => busy_reply(action, shot_held),
    }
}

/// The busy reply of SCREENSHOT FLASH when the save's request was refused after the gate (`screenshot_busy`) let it
/// through (fw shot_io `ShotIo::request` = false): the same line as the gate's.
pub fn screenshot_refused() -> Action {
    reply(ScreenCmd::Screenshot(ShotTarget::Flash).busy_line().unwrap_or("ERR SCREENSHOT busy"))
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
