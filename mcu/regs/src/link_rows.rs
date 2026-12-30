//! The rows only an image for a board with a link to an LVDS ADC has
//! (`docs/developer/50-lvds-board.md`, "Rows added to interface v3"): the link and its set-up buses.
//! Every other image reads 0 there and ignores a write. The link boards share the rows; they come
//! from the generated table of the board hds2102_ls, which every build has: the code that uses them
//! compiles for each board and runs only on a link board.
mod table {
    #![expect(dead_code, reason = "of the table of the board only the rows below are used here")]
    include!(concat!(env!("OUT_DIR"), "/regs_link_rows.rs"));
}
pub use table::{
    CMD_LANE_CLEAR, CMD_LANE_SNAP, LANE_ALIGN_A, LANE_ALIGN_B, LANE_PICK, LANE_SNAP, LINK_CTL,
    LINK_RATE, LINK_STATUS, SETUP24_HI, SETUP24_LO, SETUP32_HI, SETUP32_LO, lane_pick, link_ctl,
    setup24_hi,
};

/// Bits of `LINK_STATUS`.
pub mod link_status {
    pub use super::table::link_status::*;
    /// The capture PLL is locked now: the value field of the row.
    pub const PLL0_LOCKED: u16 = super::LINK_STATUS.mask();
}

/// Parts of the one field of `LANE_ALIGN_A` and `LANE_ALIGN_B`.
pub mod lane_align {
    /// Bit k: lane k and lane 0 of the group did not turn over together since the clear.
    pub const LANES_OFF: u16 = 0x00FF;
    /// Lane 0 turned over since the clear.
    pub const LANE_0_TOGGLED: u16 = 1 << 8;
}
