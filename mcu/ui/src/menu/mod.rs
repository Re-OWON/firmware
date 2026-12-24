//! The soft-key menu: the menu tree of the HDS300 user manual, driven by the front-panel keys,
//! drawn as the bottom soft-key bar over F1..F4 (the keys sit in one row under the LCD). Look: four
//! boxes at pitch 80 px, rows MENU_Y0..=239, title line white, value line below.
//! The menu owns only the menu-visible settings as option indices (`Setting`); it reports every
//! change and every action as an `Event` for the instrument (fw) to apply. Values that are not
//! options (levels, positions) are not here.
//! Modules: `defs` (menu tree, item rules), `state` (the `Menu` navigation
//! state and key handling), `inputs` (what the menu shows but does not own), `item_note` (the
//! item-box note), `draw` (bar view, panels); every public item is re-exported here.
use crate::draw::{Area, rect, text};
use crate::softkeys::box_cols;
use crate::{Code, Frame, palette};
use fpgamap::acq::{TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES, TrigKind, trig_time_ns};
use fpgamap::bode::BodeItem;
use fpgamap::channel::ChannelId;
use fpgamap::decode_menu::DecodeItem;

/// The saved option values and their rules are model items (scope_core::user, R3); their old paths stay.
pub use fpgamap::user::{
    FileKind, LENGTH_32K, LENGTH_64K, SETTINGS, Setting, UserSettings, appended_values, choices,
    coerce_length, length_64k_allowed, saved_form,
};

/// Front-panel keys (defined in the model layer, scope_core::key; the old path ui::menu::Key stays).
pub use fpgamap::key::Key;

mod defs;
mod draw;
mod inputs;
mod item_note;
mod seg_plan;
mod state;

pub use defs::*;
pub use draw::*;
pub use inputs::*;
pub use seg_plan::*;
pub use state::*;
