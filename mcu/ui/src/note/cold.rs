//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl Message<'_> {
    /// The text of a file result that names no file: the scope screens' note line and the DMM
    /// screen's note line show it (the other results keep their `word`). It sits in `Message`
    /// so that the symbol name matches the cold list.
    #[inline(never)]
    pub(crate) fn nameless_file_text(result: FileResult) -> &'static str {
        match result {
            FileResult::Full => slow_str!("Drive full - not saved"),
            FileResult::Busy => slow_str!("Busy - retry"),
            FileResult::WriteError => slow_str!("Write error - not saved"),
            FileResult::StopFirst => slow_str!("Slow sweep: press Stop, then save"),
            _ => result.word(),
        }
    }
}

impl Note {
    #[inline(never)]
    pub(super) fn put(
        &mut self,
        now_ms: u32,
        tone: Tone,
        span: Span,
        tag: &'static str,
        args: fmt::Arguments,
    ) {
        self.len = 0;
        // an overlong text keeps the characters that fit in MAX_CHARS bytes
        let _ = fmt::write(self, args);
        (self.shown, self.tone, self.span, self.since_ms, self.tag) =
            (true, tone, span, now_ms, tag);
    }

    /// Show the message in place of the note shown now. False = there is no text for it, the
    /// shown note stays.
    #[inline(never)]
    pub fn show(&mut self, now_ms: u32, message: Message) -> bool {
        if let Message::ScopeKey(key) = message {
            debug_assert!(scope_key_refused(key), "{key:?} is no scope key");
        }
        let Some((tone, span)) = message.tone() else { return false };
        self.put(now_ms, tone, span, message.tag(), format_args!("{message}"));
        true
    }
}
