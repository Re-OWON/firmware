//! The soft-key menu: the menu tree of the HDS300 user manual (docs/28-stock-screen-layout.md 'Menu tree'), driven by
//! the front-panel keys, drawn as the bottom soft-key bar over F1..F4 (the keys sit in one row under the LCD).
//!
//! Look (docs/28-stock-screen-layout.md 'Menu bar'): four boxes, pitch 80 px, rows MENU_Y0..=239, fill = the band background, rounded top
//! corners, title line white, value line below; the current option of a choice sits on a light-grey highlight.
//! HYPOTHESIS: the scope menu uses the bar of the manual's multimeter figure (p27); no stock shot shows a scope menu yet.
//!
//! The menu owns only the menu-visible settings as option indices (`Setting`); it reports every change and every
//! action as an `Event` for the instrument (fw) to apply. Values that are not options (levels, positions) are not here.
//!
//! Modules: `route` (key routing), `defs` (the menu tree and its item rules), `state` (the `Menu` navigation state and
//! its key handling), `draw` (the bar view and the panels). Every public item keeps its old `ui::menu::` path.
use crate::draw::{rect, text, Area};
use crate::softkeys::box_cols;
use crate::{palette, Code, Frame};
use fpgamap::acq::{trig_time_ns, TrigKind, TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES};
use fpgamap::decode_menu::DecodeItem;

/// The saved option values and their rules are model items (scope_core::user, R3); their old paths stay.
pub use fpgamap::user::{
    appended_values, choices, coerce_length, length_64k_allowed, saved_form, Setting, UserSettings, LENGTH_32K, LENGTH_64K,
    SETTINGS,
};

/// Front-panel keys (defined in the model layer, scope_core::key; the old path ui::menu::Key stays).
pub use fpgamap::key::Key;

mod defs;
mod draw;
mod state;

pub use defs::*;
pub use draw::*;
pub use state::*;
