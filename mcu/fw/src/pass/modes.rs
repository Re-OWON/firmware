//! Mode switch (scope / DMM / GEN) and the DMM link service.
use crate::{dmm_link, gpio, ports};
use crate::pass::state::{DmmRequest, Mode, UiState};

/// DMM: mode requests, the link's plan steps and chip events; the plan slot and the leave state are the session's
/// (`dmm::Session::next_plan`, `close_due`). True = the screen changed.
#[inline(never)]
#[cfg_attr(target_os = "none", optimize(size))] // cold, fw crate at "s" (the hot path keeps s)
pub(crate) fn dmm_service(
    ui: &mut UiState,
    app: &mut app::command::App,
    link: &mut dmm_link::DmmLink,
    rcu: &ports::Rcu,
    port_a: &mut gpio::PortA,
    gpiob: &ports::PortB,
    gpiod: &ports::PortD,
    fpga: &mut impl fpgamap::Bus,
    ms: u32,
) -> bool {
    let d = &mut ui.dmm_ui;
    let mut redraw = false;
    // Redraw only when what the screen shows changes (not once per chip frame)
    let shown_before = ui::dmm_screen::view(d);
    match app.take_dmm_request() {
        Some(DmmRequest::Enter) => {
            link.open(rcu, port_a, gpiob, gpiod, fpga);
            link.abort();
            link.skip_frames(ms);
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
        let _ = link.run(p, ms);
    }
    while let Some(e) = link.poll(ms, gpiob, gpiod, fpga) {
        match e {
            // 0xBB / 0xEE answer only the 0xCC start, which we do not send (dmm::mode_plan):
            // counted only
            dmm_link::LinkEvent::Chip(dmm::Event::Start(_)) => {}
            // frames are consumed below, newest only (dmm::POLL_MS)
            dmm_link::LinkEvent::Chip(dmm::Event::Frame(_)) => {}
            dmm_link::LinkEvent::StartTimeout => d.start_timeout(),
        }
    }
    if let Some((bytes, n)) = link.take_newest(ms) {
        d.frame_in(&bytes[..n]);
    }
    redraw || (app.mode() == Mode::Dmm && ui::dmm_screen::view(d) != shown_before)
}
