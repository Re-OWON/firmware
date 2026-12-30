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
        FileReply::Save(o) => {
            let mut text = [0; 12];
            let name = o.name.text(&mut text);
            match o.tail {
                files::SaveTail::Bytes(len) => {
                    out.say(console::reply::save::bytes(name, o.note.word(), o.ms, len));
                }
                files::SaveTail::None => {
                    out.say(console::reply::save::plain(name, o.note.word(), o.ms));
                }
            }
        }
        FileReply::Ref(q) => out.say(console::reply::refs::query(q.mask, q.read_slots(), q.err)),
    }
}
