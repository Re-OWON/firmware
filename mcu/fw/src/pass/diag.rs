//! Diagnostics: the per-pass events poll (the XR / XW bus tests, PHASE / PLOG, S1* and SREAD replies live in console_cmd).
use crate::pass::state::{DiagState, UiState};

/// The events register 0x0F is read once per main-loop pass (the v3 image only: 0x0F has no events
/// meaning on any other image), the read bits are cleared and the error bits counted (`LOOP?` 'events').
#[inline(never)]
pub(crate) fn pass_events(fpga: &mut impl fpgamap::Bus, ui: &UiState, diag: &mut DiagState) {
    if ui.image.is_match() {
        diag.events.poll(fpga, crate::readout::get());
    }
}
