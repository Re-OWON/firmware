//! The phase scan's read on the model of the read-out (fpga_model::Take): the window counts from
//! the trigger, a FIFO word holds one sample of each channel.
use fpga_model::{Fmt, Record, RegFile, Take};
use fpgamap::phase::{self, ScanWindow};
use fpgamap::regs::{self, Bus, addr};
use scope_core::readout::{Holder, ReadOut};
use scope_core::setup::Setup;

/// The scan reads 512 points of its own window, whatever window was written before (a pan, another
/// reader). The window is ZIP, 300 (max, min) pairs over the screen with the trigger at pair 150
/// (the user's h_pos does not move it: the scan setup is the default one). The read ends after
/// pair 256. CH1 flips between 0 and -1, so each minimum is negative: 256. CH2 is 0 but for one
/// sample of -100 at the trigger (inside: one negative, one glitch) and one at the end of the
/// record (outside).
#[test]
fn phase_scan_reads_its_own_window() {
    for h_pos_ps in [0i64, 500_000_000] {
        let scan = phase::scan_setup(&Setup { h_pos_ps, ..Setup::default() });
        let acq = scan.acq();
        let n = acq.depth.samples() as usize;
        let ch1: Vec<i8> = (0..n).map(|k| -((k % 2) as i8)).collect();
        let mut ch2 = vec![0i8; n];
        (ch2[acq.derive().trig_sample as usize], ch2[n - 1]) = (-100, -100);
        let record = Record::new(
            Fmt::Dual,
            acq.derive().regs.ring_log2(),
            100,
            [&ch1, &ch2],
            Some((acq.derive().trig_sample as usize, 0)),
        );
        let mut b = RegFile::with(Take::held(vec![record], 0));
        b.set(regs::WIN_OFFSET, 123);
        b.set(regs::WIN_WORDS, 7);
        b.set(regs::ZIP_M1, 0);
        let readout = ReadOut::new();
        let mut claim = readout.claim(Holder::Scan).unwrap();
        let got = phase::measure(&mut b, &mut claim, &ScanWindow::of(&scan), 5, &mut || {});
        assert_eq!(
            got,
            Some(phase::Record { lane_glitches: [0, 1], negative: [256, 1] }),
            "h_pos {h_pos_ps}"
        );
        assert_eq!(b.reads_of(addr::RECORD_FIFO), 512);
        assert_eq!(b.ops().last(), Some(&('w', addr::CMD_RELEASE)));
    }
}
