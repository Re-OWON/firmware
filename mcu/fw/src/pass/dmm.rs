//! Mode switch (scope / DMM / GEN) and the DMM link service.
use crate::Hw;
use crate::pass::state::{DmmRequest, Mode, UiState};

/// DMM: mode requests, the link's plan steps and chip events; the plan slot and the leave state are
/// the session's
/// (`dmm::Session::next_plan`, `close_due`). True = the screen changed.
#[inline(never)]
pub(crate) fn dmm_service(
    hw: &mut Hw,
    ui: &mut UiState,
    app: &mut app::command::App,
    ms: u32,
) -> bool {
    let Hw { dmm: link, rcu, port_a, gpiob, gpiod, fpga, .. } = hw;
    let d = &mut ui.dmm_ui;
    let mut redraw = false;
    // Redraw only when what the screen shows changes (not once per chip frame)
    let shown_before = (app.mode() == Mode::Dmm).then(|| ui::dmm_screen::view(d));
    match app.take_dmm_request() {
        Some(DmmRequest::Enter) => {
            link.open(rcu, port_a, gpiob, gpiod, fpga);
            link.abort();
            link.skip_frames(ms);
            // open and abort just ran: the link takes the plan
            // (dmm_link::tests run_is_taken_after_open_only)
            let _ = link.run(d.enter(), ms);
            redraw = true;
        }
        Some(DmmRequest::Leave) => {
            let plan = d.leave();
            link.abort();
            d.leave_running(link.run(plan, ms));
        }
        None => {}
    }
    if d.close_due(link.busy()) {
        // Leave plan done: receive ring off; the chip stays powered (dmm_link::close, the leave
        // plan).
        link.close();
    }
    if let Some(p) = d.next_plan(link.busy()) {
        // closed link = DMM mode left: a queued key / frame plan has no chip to steer and is
        // dropped (the next entry plan restarts the chip; dmm_link::tests
        // run_is_taken_after_open_only)
        let _ = link.run(p, ms);
    }
    while link.poll(ms, gpiob, gpiod, fpga) {
        d.start_timeout();
    }
    if let Some((bytes, n)) = link.take_newest(ms) {
        d.frame_in(&bytes[..n]);
    }
    redraw || shown_before.is_some_and(|shown| shown != ui::dmm_screen::view(d))
}
