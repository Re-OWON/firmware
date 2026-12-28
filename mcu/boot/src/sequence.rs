//! What a start leads to: the app, or the serial port that takes the RAM loader.

use crate::{Chip, app};
use settings::crash_count::RESCUE_AT;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Start the app and keep this count of restarts.
    App { restarts: u32 },
    /// Open the port. The count is forgotten: the start after it tries the app again.
    Port,
}

/// `key_held` = System key at power-on, `restarts` = restarts by the watchdog in a row, this start
/// included. The app starts only without the key, below `RESCUE_AT` restarts and when it is valid.
pub fn next(chip: &mut impl Chip, key_held: bool, restarts: u32) -> Next {
    if key_held || restarts >= RESCUE_AT || app::valid_app(chip).is_none() {
        Next::Port
    } else {
        Next::App { restarts }
    }
}
