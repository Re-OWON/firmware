//! Bus probe replies: `REG`, `DSET`, `DMA?`.
use super::raw;
use crate::{Line, ReplyText};

/// `REG <r> <v>` (read: the value read; write: the value written) as the record `%REG <r> <v>`.
pub fn reg(reg: u8, value: u16) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "REG", &[u32::from(reg), u32::from(value)])
}

/// `DSET <d> bus <SNCTL0>/<SNWTCFG0>` (the EXMC write timing read back) as the record `%DSET <d> <ctl> <wt>`.
pub fn dset(d: u8, ctl: u32, wt: u32) -> impl ReplyText {
    move |out: &mut Line| raw::put_words(out, "DSET", &[u32::from(d), ctl, wt])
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

/// `XR n <n> wrong <n> be <hex4> b06 <hex4> us <us> bus <ctl>/<wt>[ first <i> <hex4>]` as the record `%XR <n> <wrong> <be> <b06> <us> <ctl> <wt>
/// <has first> <i> <got>`.
pub fn xr(t: &ReadTest) -> impl ReplyText + '_ {
    move |out: &mut Line| {
        let (i, got) = t.first.unwrap_or((0, 0));
        raw::put_words(
            out,
            "XR",
            &[
                t.n,
                t.wrong,
                u32::from(t.first_image_id),
                u32::from(t.first_build),
                t.us,
                t.ctl,
                t.wt,
                u32::from(t.first.is_some()),
                i,
                u32::from(got),
            ],
        );
    }
}

/// The results of the `DMA?` probe (fw console_cmd/probe.rs): every `*_ok` = the transfer returned Ok.
pub struct DmaProbe {
    /// Words equal to 1 of the 64 reads of register 0x49, and the first word.
    pub ones: usize,
    pub first: u16,
    pub r49_ok: bool,
    pub canary: bool,
    pub fixed_src: bool,
    pub src_ok: bool,
    pub fixed_dst: bool,
    pub dst_ok: bool,
    pub fpga_w_ok: bool,
    pub v92_ok: bool,
    pub cycles_92: u32,
    pub v92_first: u16,
    pub v92_last: u16,
    /// Value changes in the 1024 reads of register 0x92.
    pub changes: usize,
    pub gray: bool,
    /// The kind word of the last image load (None = not this fw's image) and whether register 0x92
    /// (a page-1 row, kind-gated: absent rows read 0) exists on it; the host judges `changes` only with row 0x92 present.
    pub kind: Option<u16>,
    pub row_92: Option<bool>,
}

/// The record `%DMA <ones> <first> <r49 ok> <canary> <fixed src> <src ok> <fixed dst> <dst ok>
/// <fpga_w ok> <v92 ok> <cycles> <v92 first> <v92 last> <changes> <gray> <has kind> <kind> <row92:
/// 0 none, 1 absent, 2 present>` (the host decoder prints the text form).
pub fn dma(p: &DmaProbe) -> impl ReplyText + '_ {
    move |out: &mut Line| {
        let row92 = match p.row_92 {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        };
        raw::put_words(
            out,
            "DMA",
            &[
                p.ones as u32,
                u32::from(p.first),
                u32::from(p.r49_ok),
                u32::from(p.canary),
                u32::from(p.fixed_src),
                u32::from(p.src_ok),
                u32::from(p.fixed_dst),
                u32::from(p.dst_ok),
                u32::from(p.fpga_w_ok),
                u32::from(p.v92_ok),
                p.cycles_92,
                u32::from(p.v92_first),
                u32::from(p.v92_last),
                p.changes as u32,
                u32::from(p.gray),
                u32::from(p.kind.is_some()),
                u32::from(p.kind.unwrap_or(0)),
                row92,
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

    #[test]
    fn dma_text_and_worst_case() {
        let p = DmaProbe {
            ones: 64,
            first: 1,
            r49_ok: true,
            canary: true,
            fixed_src: true,
            src_ok: true,
            fixed_dst: true,
            dst_ok: false,
            fpga_w_ok: true,
            v92_ok: true,
            cycles_92: 24_600,
            v92_first: 0x1000,
            v92_last: 0x1fff,
            changes: 6,
            gray: true,
            kind: Some(1),
            row_92: Some(false),
        };
        assert_eq!(text(dma(&p)), "%DMA 40 1 1 1 1 1 1 0 1 1 6018 1000 1fff 6 1 1 1 1\r\n");
        let w = DmaProbe {
            ones: 64,
            first: u16::MAX,
            r49_ok: false,
            canary: false,
            fixed_src: false,
            src_ok: false,
            fixed_dst: false,
            dst_ok: false,
            fpga_w_ok: false,
            v92_ok: false,
            cycles_92: u32::MAX,
            v92_first: u16::MAX,
            v92_last: u16::MAX,
            changes: 1023,
            gray: false,
            kind: Some(u16::MAX),
            row_92: Some(true),
        };
        text(dma(&w));
        text(dma(&DmaProbe { kind: None, row_92: None, ..w }));
    }
}
