//! Bus probe replies: `REG`.
use super::raw::{self, words};
use crate::{Line, ReplyText};

/// `REG <r> <v>` (read: the value read; write: the value written) as the record `%REG <r> <v>`.
pub fn reg(reg: u8, value: u16) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "REG", &words![reg, value])
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    #[test]
    fn reg_text() {
        assert_eq!(text(reg(73, 65535)), "%REG 49 ffff\r\n");
        assert_eq!(text(reg(255, 0)), "%REG ff 0\r\n");
    }
}
