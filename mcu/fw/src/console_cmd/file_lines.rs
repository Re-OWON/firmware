//! The console lines of a files result: maps `files::Outcome` and `files::refs::RefQuery` (plain
//! data) onto `console::reply::save` / `console::reply::refs`. Host-tested here.

/// What `file_reply` formats: a finished / refused file save (CSV, screenshot) or the `REF?` data.
pub(crate) enum FileReply<'a> {
    Save(&'a files::Outcome),
    #[cfg_attr(
        not(any(test, feature = "debug-cmds")),
        expect(dead_code, reason = "debug-cmds off: only the console REF? builds it")
    )]
    Ref(&'a files::refs::RefQuery),
}

/// The console reply of a files result: `SAVE <name> <note> ms <ms> bytes <len>` / `SAVE <name>
/// <note> ms <ms>` (screenshot) and `REF mask ..`. The one place that maps the plain data of the
/// files crate (it has no console dependency) onto the reply lines; the function has no state.
pub(super) fn file_reply(r: FileReply<'_>) -> impl console::ReplyText + '_ {
    move |out: &mut console::Line| match r {
        FileReply::Save(o) => match o.tail {
            files::SaveTail::Bytes(len) => {
                out.say(console::reply::save::bytes(o.name, o.note.word(), o.ms, len));
            }
            files::SaveTail::None => {
                out.say(console::reply::save::plain(o.name, o.note.word(), o.ms));
            }
        },
        FileReply::Ref(q) => {
            use console::reply::refs::{Slot, SlotFields};
            use fpgamap::refwave::Stale;
            let mut slots = [Slot::Empty; fpgamap::refwave::SLOTS];
            for (slot, s) in slots.iter_mut().zip(q.read_slots()) {
                *slot = match s {
                    Ok((i, crc)) => Slot::Saved(SlotFields {
                        source: i.source,
                        range: i.range,
                        tb: i.tb,
                        probe: i.probe,
                        crc: *crc,
                    }),
                    Err(Stale::Empty) => Slot::Empty,
                    Err(Stale::OtherFormat) => Slot::Format,
                    Err(Stale::Lost) => Slot::Lost,
                };
            }
            out.say(console::reply::refs::query(q.mask, &slots[..q.read_slots().len()], q.err));
        }
    }
}
