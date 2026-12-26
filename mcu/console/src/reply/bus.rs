//! Bus probe replies: `REG`, `DSET`, `XR`.
use super::raw::{self, words};
use crate::{Line, ReplyText};

/// `REG <r> <v>` (read: the value read; write: the value written) as the record `%REG <r> <v>`.
pub fn reg(reg: u8, value: u16) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "REG", &words![reg, value])
}

/// `DSET <d> bus <SNCTL0>/<SNWTCFG0>` (the EXMC write timing read back) as the record
/// `%DSET <d> <ctl> <wt>`.
pub fn dset(d: u8, ctl: u32, wt: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "DSET", &words![d, ctl, wt])
}

/// The results of the `XR?` bus read test.
pub struct ReadTest {
    /// Reads done (alternating the registers IMAGE_ID / BUILD), reads that differed from the first,
    /// and the first value read of each register.
    pub n: u32,
    pub wrong: u32,
    pub first_image_id: u16,
    pub first_build: u16,
    /// Duration in us and the EXMC read / write timing words.
    pub us: u32,
    pub ctl: u32,
    pub wt: u32,
    /// The first wrong read: its index and value.
    pub first: Option<(u32, u16)>,
}

/// `XR n <n> wrong <n> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt>[ first <i> <hex4>]` as the
/// record `%XR <n> <wrong> <be> <b06> <us> <ctl> <wt> <has first> <i> <got>`.
pub fn xr(t: &ReadTest) -> impl ReplyText + '_ {
    move |out: &mut Line| {
        let (i, got) = t.first.unwrap_or((0, 0));
        raw::put_words(
            out,
            "XR",
            &words![
                t.n,
                t.wrong,
                t.first_image_id,
                t.first_build,
                t.us,
                t.ctl,
                t.wt,
                t.first.is_some(),
                i,
                got,
            ],
        );
    }
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use crate::reply::text;

    #[test]
    fn reg_dset_text() {
        assert_eq!(text(reg(73, 65535)), "%REG 49 ffff\r\n");
        assert_eq!(text(reg(255, 0)), "%REG ff 0\r\n");
        assert_eq!(text(dset(8, 0x0123_4567, 0xdead_beef)), "%DSET 8 1234567 -21524111\r\n");
    }

    #[test]
    fn xr_text_and_worst_case() {
        let t = ReadTest {
            n: 100,
            wrong: 0,
            first_image_id: 0x1234,
            first_build: 0xabcd,
            us: 55,
            ctl: 0x0123_4567,
            wt: 0xdead_beef,
            first: None,
        };
        assert_eq!(text(xr(&t)), "%XR 64 0 1234 abcd 37 1234567 -21524111 0 0 0\r\n");
        let t = ReadTest { wrong: 2, first: Some((7, 0xff)), ..t };
        assert_eq!(text(xr(&t)), "%XR 64 2 1234 abcd 37 1234567 -21524111 1 7 ff\r\n");
        let m = u32::MAX;
        text(xr(&ReadTest {
            n: m,
            wrong: m,
            first_image_id: u16::MAX,
            first_build: u16::MAX,
            us: m,
            ctl: m,
            wt: m,
            first: Some((m, u16::MAX)),
        }));
    }
}
