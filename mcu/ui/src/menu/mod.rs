//! The soft-key menu: the menu tree of the HDS300 user manual, driven by the front-panel keys,
//! drawn as the bottom soft-key bar over F1..F4 (the keys sit in one row under the LCD): four boxes
//! at pitch 80 px, title line white, value line below. The menu owns only the menu-visible settings
//! as option indices (`Setting`); it reports every change and every action as an `Event` for the
//! instrument (fw) to apply. Values that are not options (levels, positions) are not here. Modules:
//! `defs` (menu tree, item rules), `state` (the `Menu` navigation state and key handling), `inputs`
//! (what the menu shows but does not own), `item_note` (the item-box note), `seg_plan`, `draw` (bar
//! view, panels); every public item is re-exported here.
use crate::draw::{Area, rect, text};
use crate::softkeys::box_cols;
use crate::{Code, Frame, carbon};
use scope_core::acq::{TRIG_BANDS, TRIG_HOLDOFFS, TRIG_TIMES, TrigKind, trig_time_ns};
use scope_core::bode::BodeItem;
use scope_core::channel::ChannelId;
use scope_core::decode::menu::DecodeItem;
use scope_core::words;
use scope_core::words::Words;

/// The saved option values and their rules are model items (`scope_core::user`), re-exported here.
pub use scope_core::user::{
    FileKind, LENGTH_32K, LENGTH_64K, SETTINGS, Setting, UserSettings, appended_values,
    coerce_length, length_64k_allowed, saved_form,
};

/// Front-panel keys (defined in the model layer, `scope_core::key`), re-exported here.
pub use scope_core::key::Key;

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
