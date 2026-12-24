#![cfg_attr(not(test), no_std)]
//! The files crate hands plain data (`files::Outcome`, `files::refs::RefQuery`); the console crate formats reply lines
//! (`console::reply::save`, `console::reply::refs`). This crate is the one place that maps the one onto the other, so the
//! mapping is host-tested (fw `console_cmd::file_reply` is a thin cold wrapper around `file_reply`).

/// What `file_reply` formats: a finished / refused file save (CSV, screenshot) or the `REF?` data.
pub enum FileReply<'a> {
    Save(&'a files::Outcome),
    Ref(&'a files::refs::RefQuery),
}

/// The console reply of a files result: `SAVE <name> <note> ms <ms> bytes <len>` / `SAVE <name> <note> ms <ms>` (screenshot) and
/// `REF mask ..` (console::reply::save / console::reply::refs). The fw wrapper keeps the call out of line (main-loop
/// frame gate); the function itself has no state.
pub fn file_reply(r: FileReply<'_>) -> console::Action {
    match r {
        FileReply::Save(o) => match o.tail {
            files::SaveTail::Bytes(len) => console::reply::save::bytes(o.name, o.note.word(), o.ms, len),
            files::SaveTail::None => console::reply::save::plain(o.name, o.note.word(), o.ms),
        },
        FileReply::Ref(q) => {
            use console::reply::refs::Slot;
            use fpgamap::refwave::Stale;
            let mut slots = [Slot::Empty; fpgamap::refwave::SLOTS];
            for (out, s) in slots.iter_mut().zip(q.read_slots()) {
                *out = match s {
                    Ok(i) => Slot::Saved((i.source, i.range, i.tb, i.probe, i.crc)),
                    Err(Stale::Empty) => Slot::Empty,
                    Err(Stale::OtherFormat) => Slot::Format,
                    Err(Stale::Lost) => Slot::Lost,
                };
            }
            console::reply::refs::query(q.mask, &slots[..q.read_slots().len()], q.err)
        }
    }
}

#[cfg(test)]
mod tests;
