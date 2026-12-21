//! The host take of the record read-out (docs/46 take rows; readout.py mark + TAKE_NEWER_THAN, recorder.py host_rel):
//! CMD_TAKE / CMD_REWINDOW / CMD_RELEASE claim the record, STATUS shows TAKE_READY on a claimed record, TAKE_LEN /
//! TAKE_SHORT read fixed values, the FIFO rows pop the claimed record's lanes.
use crate::{Behaviour, Written};
use regs::addr;
use std::vec::Vec;

/// The take model (one for the take / record / shadow tests).
///
/// - CMD_TAKE drops a held claim and asks for a record: with `held` (a stopped scope holding its record, or a record
///   standing in the FPGA) the newest finished record is claimed at once; else (run mode: the mark) every record
///   finished so far counts as read and only one finishing after the CMD_TAKE is claimed (`finished += 1` from the
///   test, seen at the next STATUS read).
/// - CMD_REWINDOW re-reads the claimed record: READY at once; one without a claim fails the test.
/// - CMD_RELEASE drops the claim.
/// - On every claim / re-window each lane's pop stream restarts: at the WIN_START row written (`from_window`) or at
///   index 0 (a window independent record: every read pops its lane from the start).
/// - STATUS reads `status | TAKE_READY` while the record is claimed, `status` otherwise.
/// - A FIFO_A / FIFO_B pop returns the lane word at the stream position (0 past the end); a pop without READY on a
///   claimed record fails the test. `pops` counts the pops of both lanes.
/// - Bursts (`regs::Burst` on `RegFile<Take>`, burst.rs): burst `fail_after + 1` and later fail at their start;
///   `bursts` counts the started bursts, `burst_pops` their pops.
#[derive(Default)]
pub struct Take {
    /// The record's words per lane (FIFO_A = 0, FIFO_B = 1) in pop order.
    pub lanes: [Vec<u16>; 2],
    /// A claim / re-window starts the pop stream at the written WIN_START (else at 0).
    pub from_window: bool,
    /// CMD_TAKE claims the newest finished record at once (else only one finished after it).
    pub held: bool,
    /// STATUS bits besides TAKE_READY (e.g. STOPPED | DONE_ANY).
    pub status: u16,
    pub take_len: u16,
    pub take_short: u16,
    /// Records finished so far (the test counts a record that finishes).
    pub finished: u32,
    /// The records counted as read at the last CMD_TAKE (the mark).
    pub read_upto: u32,
    /// A CMD_TAKE waits for its record.
    pub pending: bool,
    pub claimed: bool,
    /// TAKE_READY: the claimed record can be popped.
    pub ready: bool,
    /// Each lane's next pop index.
    pub cursor: [usize; 2],
    pub pops: u32,
    /// Bursts after this many fail at their start (None = never).
    pub fail_after: Option<usize>,
    pub bursts: usize,
    pub burst_pops: usize,
}

impl Take {
    /// Run mode without records: no lanes (pops read 0), STATUS only TAKE_READY, a CMD_TAKE waits for `finished`.
    pub fn running() -> Self {
        Take::default()
    }
    /// One finished record held (a stopped scope): CMD_TAKE claims it at once; STATUS shows `status` besides READY.
    pub fn held(lanes: [Vec<u16>; 2], status: u16) -> Self {
        Take { lanes, held: true, status, finished: 1, ..Take::default() }
    }
    /// The lanes from 8-bit sample codes, one sign-extended code per pop (the FIFO word of a code).
    pub fn codes(lanes: [&[i8]; 2]) -> [Vec<u16>; 2] {
        lanes.map(|l| l.iter().map(|&c| c as i16 as u16).collect())
    }

    fn restart(&mut self, written: &Written) {
        let at = if self.from_window { written.or(addr::WIN_START, 0) as usize } else { 0 };
        self.cursor = [at; 2];
    }

    /// A pending CMD_TAKE gets its record once one finished after the mark.
    fn settle(&mut self, written: &Written) {
        if self.pending && self.finished > self.read_upto {
            (self.pending, self.claimed, self.ready) = (false, true, true);
            self.restart(written);
        }
    }
}

impl Behaviour for Take {
    fn write(&mut self, reg: u8, _value: u16, written: &Written) {
        match reg {
            addr::CMD_TAKE => {
                let mark = if self.held { self.finished.saturating_sub(1) } else { self.finished };
                (self.claimed, self.ready, self.pending, self.read_upto) = (false, false, true, mark);
                self.settle(written);
            }
            addr::CMD_REWINDOW => {
                assert!(self.claimed, "re-window without a claim");
                self.ready = true;
                self.restart(written);
            }
            addr::CMD_RELEASE => (self.claimed, self.ready, self.pending) = (false, false, false),
            _ => {}
        }
    }
    fn read(&mut self, reg: u8, written: &Written) -> Option<u16> {
        Some(match reg {
            addr::STATUS => {
                self.settle(written);
                self.status | if self.ready { regs::status::TAKE_READY } else { 0 }
            }
            addr::TAKE_LEN => self.take_len,
            addr::TAKE_SHORT => self.take_short,
            addr::FIFO_A | addr::FIFO_B => {
                assert!(self.ready && self.claimed, "pop without READY on a claimed record");
                let l = (reg == addr::FIFO_B) as usize;
                let v = self.lanes[l].get(self.cursor[l]).copied().unwrap_or(0);
                self.cursor[l] += 1;
                self.pops += 1;
                v
            }
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RegFile;
    use regs::{status, Bus};

    /// Held record from the window: CMD_TAKE claims at once, pops start at WIN_START, CMD_REWINDOW restarts there,
    /// CMD_RELEASE drops READY; TAKE_LEN / TAKE_SHORT read as set.
    #[test]
    fn held_take_pops_from_the_window() {
        let rec: Vec<i8> = (0..10).map(|i| i - 5).collect();
        let mut t = Take::held(Take::codes([&rec, &rec]), status::STOPPED);
        (t.from_window, t.take_len, t.take_short) = (true, 9, 2);
        let mut b = RegFile::with(t);
        b.set(regs::WIN_START, 3);
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED | status::TAKE_READY);
        assert_eq!([b.pop(regs::FIFO_A), b.pop(regs::FIFO_A), b.pop(regs::FIFO_B)], [-2i16 as u16, -1i16 as u16, -2i16 as u16]);
        b.strobe(regs::CMD_REWINDOW);
        assert_eq!(b.pop(regs::FIFO_A), -2i16 as u16);
        assert_eq!((b.read_row(regs::TAKE_LEN), b.read_row(regs::TAKE_SHORT), b.pops), (9, 2, 4));
        b.strobe(regs::CMD_RELEASE);
        assert_eq!(b.read_row(regs::STATUS), status::STOPPED);
        assert!(!b.claimed);
    }

    /// Run mode: CMD_TAKE marks the finished records read, READY only once a later record finished.
    #[test]
    fn running_take_waits_for_a_newer_record() {
        let mut b = RegFile::with(Take { finished: 3, ..Take::running() });
        b.strobe(regs::CMD_TAKE);
        assert_eq!(b.read_row(regs::STATUS), 0);
        b.finished += 1;
        assert_eq!(b.read_row(regs::STATUS), status::TAKE_READY);
        assert_eq!(b.pop(regs::FIFO_A), 0, "no lanes: pops read 0");
    }

    #[test]
    #[should_panic(expected = "pop without READY on a claimed record")]
    fn pop_without_a_claim_fails() {
        RegFile::with(Take::running()).pop(regs::FIFO_A);
    }

    #[test]
    #[should_panic(expected = "re-window without a claim")]
    fn rewindow_without_a_claim_fails() {
        RegFile::with(Take::running()).strobe(regs::CMD_REWINDOW);
    }
}
