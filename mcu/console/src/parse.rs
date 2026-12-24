//! The console grammar interpreter: `parse_line` walks the rows of parse/table.rs, reads a numeric
//! argument itself and gives the row's action. A new command is one row there; an argument that
//! needs a parser has it in args.rs. The command forms and replies are documented on the `Action`
//! variants in lib.rs.

use super::args::*;
use super::*;

mod table;
#[cfg(test)]
pub(crate) use table::grammar_rows;
use table::*;

/// One complete console line (not empty) -> its action: the first table row that takes the line,
/// else `ERR unknown command`.
#[inline(never)]
pub(crate) fn parse_line(line: &[u8], stat: &dyn Fn(&mut Line)) -> Action {
    let g: &[u8] = &GRAMMAR;
    let mut at = 0;
    let mut next_row = 0;
    while at < g.len() {
        let row = next_row;
        next_row += 1;
        let (kind, klen) = (g[at] >> KIND_SHIFT, usize::from(g[at] & ((1 << KIND_SHIFT) - 1)));
        let key = &g[at + 1..at + 1 + klen];
        at += 1 + klen;
        let mut err: &[u8] = &[];
        let mut range = (0, 0);
        if kind != EXACT {
            let elen = usize::from(g[at]);
            err = &g[at + 1..at + 1 + elen];
            at += 1 + elen;
            if kind == NUMBER {
                range = (
                    u32::from_le_bytes([g[at], g[at + 1], 0, 0]),
                    u32::from_le_bytes([g[at + 2], g[at + 3], g[at + 4], 0]),
                );
                at += 5;
            }
        }
        let Some(rest) = line.strip_prefix(key) else { continue };
        let arg = match (kind, rest) {
            (REST | NUMBER, _) | (_, []) => rest,
            (WORDS, [b' ', words @ ..]) => words,
            _ => continue,
        };
        let mut n = 0;
        if kind == NUMBER {
            match dec(arg) {
                Some(v) if v >= range.0 && v <= range.1 => n = v,
                _ => return reply_lit(err),
            }
        }
        let mut out = Action::None;
        return match action(row, arg, n, stat, &mut out) {
            Some(()) => out,
            None => reply_lit(err),
        };
    }
    err_unknown_command()
}

/// The `ID?` reply.
fn id_line(l: &mut Line) {
    let _ = l
        .put(lit!(b"ID Re:OWON HDS307S "))
        .and_then(|()| l.write_str(VERSION))
        .and_then(|()| l.put(lit!(b"\r\n")));
}

/// `ERR line too long` (the line overflowed the buffer); here so its literal is a `parse` named
/// static (cold).
pub(crate) fn err_line_too_long() -> Action {
    reply_lit(lit!(b"ERR line too long"))
}

/// `ERR unknown command` (no grammar row took the line).
pub(crate) fn err_unknown_command() -> Action {
    reply_lit(lit!(b"ERR unknown command"))
}

/// `reply` for a `lit!` byte literal: the same reply line (the text, then "\r\n"; a cut line ends
/// with CUT_TAIL).
pub fn reply_lit(text: &[u8]) -> Action {
    Action::reply_with(|out| {
        let _ = out.put(text).and_then(|()| out.put(lit!(b"\r\n")));
    })
}
