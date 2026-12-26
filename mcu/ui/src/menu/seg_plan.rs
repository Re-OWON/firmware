//! The segment state before the FPGA rows (fw `pass::screen::seg_sync`), beside `SegShown`, which
//! it fills.
use super::{Menu, MenuId, SegShown};
use fpgamap::acquire::SegmentView;
use scope_core::setup::SegLp;
use scope_core::user::SEG_CHOICE_MAX;

/// The most segments one record holds; the count and the capacity are clamped to it (`SegShown`
/// carries both in a u8).
const SEG_CAP: u32 = 16;

/// The segment state before the FPGA rows (fw `pass::screen::seg_sync`): the effective count of
/// the shown
/// setup and the capacity (`SegShown::max`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SegPlan {
    /// Effective segment count of the shown setup (1 = segments inactive).
    pub count: u8,
    /// A started segmented record: the FPGA rows (SEG_COUNT, the shown segment's time) are read.
    pub started: bool,
    /// The capacity >= any effective count: the user Setup at the largest choice while HOR page 3
    /// shows (the Segments
    /// item clamps and wraps at it), else the last one (at least `count`).
    pub max: u8,
}

/// The segment plan of `menu` for the shown setup (`running`, else `user`). None = nothing
/// segmented and HOR
/// page 3 not shown (no work, no FPGA read).
pub fn seg_plan(
    menu: &Menu,
    user: &scope_core::setup::Setup,
    running: Option<scope_core::setup::Setup>,
) -> Option<SegPlan> {
    let page3 = menu.current().is_some_and(|(m, page)| m.id == MenuId::Hor && page == 2);
    let shown = running.unwrap_or(*user);
    let last = menu.segments();
    if shown.seg_lp.segments() == 0 && !page3 && last.count <= 1 {
        return None;
    }
    let count = if shown.seg_lp.segments() == 0 {
        1
    } else {
        shown.acq().derive().segments().min(SEG_CAP) as u8
    };
    let max = if page3 {
        scope_core::setup::Setup { seg_lp: SegLp::of_segments(SEG_CHOICE_MAX), ..*user }
            .acq()
            .derive()
            .segments()
            .min(SEG_CAP)
            .max(u32::from(count)) as u8
    } else {
        last.max.max(count)
    };
    Some(SegPlan { count, started: running.is_some() && count > 1, max })
}

impl SegPlan {
    /// The shown segment state with the FPGA rows `rows` (zeros unless `started`) of the idle
    /// STATUS read `held`.
    pub fn shown(self, held: bool, rows: SegmentView) -> SegShown {
        SegShown {
            count: self.count,
            max: self.max,
            held: self.started && held,
            finished: rows.count,
            k: rows.index,
            ts_clocks: rows.time_clocks,
        }
    }
}
