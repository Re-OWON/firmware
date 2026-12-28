//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

/// The armed key of the open page asks: title, consequence lines and "Fn: confirm   Return:
/// cancel".
// Use: a prompt is up.
#[inline(never)]
pub(super) fn panel_draw(f: &mut Frame, p: &PanelView) {
    let (slot, act) = (p.slot, p.act);
    let text_of = panel_text(act);
    let mut parts = text_of.split('\n');
    panel_frame(f, PANEL_AREA, parts.next().unwrap_or(""));
    for (line, y) in parts.zip(PANEL_LINE_Y) {
        text(f, line, PANEL_TEXT_X, y, Code::WHITE);
    }
    // "F<n>: confirm   Return: cancel", the armed key named
    let key = [b'F', b'1' + (slot & 3)];
    let key = core::str::from_utf8(&key).unwrap_or("");
    text(f, key, PANEL_TEXT_X, PANEL_KEY_Y, crate::look::TEXT_DIM);
    text(
        f,
        slow_str!(": confirm   Return: cancel"),
        PANEL_TEXT_X + crate::draw::text_width(key),
        PANEL_KEY_Y,
        crate::look::TEXT_DIM,
    );
}

/// The Self-cal run panel: the caller draws it while `Menu::selfcal_running` (the item box holds
/// the "Running" note, set at the run's start, cleared by its end and cancel paths,
/// `selfcal_note`).
// Use: a Self-cal runs.
#[inline(never)]
pub fn selfcal_panel(f: &mut Frame) {
    panel_frame(f, PANEL_AREA, slow_str!("Self-cal"));
    text(
        f,
        slow_str!("Self-cal running - any key cancels"),
        PANEL_TEXT_X,
        PANEL_LINE_Y[0],
        Code::WHITE,
    );
    text(
        f,
        slow_str!("Keep CH1 and CH2 disconnected."),
        PANEL_TEXT_X,
        PANEL_LINE_Y[1],
        Code::WHITE,
    );
    text(f, slow_str!("Any key: cancel"), PANEL_TEXT_X, PANEL_KEY_Y, crate::look::TEXT_DIM);
}
