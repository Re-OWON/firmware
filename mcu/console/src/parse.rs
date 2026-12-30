//! The console grammar interpreter: `parse_line` walks the rows of parse/table.rs, reads a numeric
//! argument itself and gives the row's action. A new command is one row there; an argument that
//! needs a parser has it in args.rs. The commands and replies are the table in
//! mcu/console/README.md.

use super::args::*;
use super::*;

mod table;
#[cfg(test)]
pub(crate) use table::grammar_rows;
use table::*;

/// One complete console line (not empty) -> its action. A first byte `*` or `:` (no table row
/// starts so) marks a SCPI program message, the whole line; else the first table row that takes the
/// line, else `ERR unknown command`.
pub(crate) fn parse_line(line: &[u8]) -> Action<'_> {
    if let [b'*' | b':', ..] = line {
        return Action::Scpi(line);
    }
    for (name, row) in rows() {
        let Some(rest) = behind(line, row.key) else { continue };
        let arg = match (row.kind, rest) {
            (Kind::Rest | Kind::Number, _) | (_, []) => rest,
            (Kind::Words, [b' ', words @ ..]) => words,
            _ => continue,
        };
        let mut n = 0;
        if row.kind == Kind::Number {
            match dec(arg) {
                Some(v) if v >= row.lo && v <= row.hi => n = v,
                _ => return Action::Reply(Reply::Text(row.err)),
            }
        }
        let mut out = Action::None;
        return match action(name, arg, n, &mut out) {
            Some(()) => out,
            None => Action::Reply(Reply::Text(row.err)),
        };
    }
    err_unknown_command()
}

/// `ERR line too long` (the line overflowed the buffer); here so its literal is a `parse` named
/// static (cold).
pub(crate) fn err_line_too_long() -> Action<'static> {
    Action::Reply(Reply::Text(lit!(b"ERR line too long")))
}

/// `ERR unknown command` (no grammar row took the line).
pub(crate) fn err_unknown_command() -> Action<'static> {
    Action::Reply(Reply::Text(lit!(b"ERR unknown command")))
}
