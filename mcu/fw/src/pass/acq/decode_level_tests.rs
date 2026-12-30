//! Host test (FWHOST harness + the fpga-model FIFO): the thresholds of a running decode over a
//! change of V/div and of the vertical position, on the runs the loop's own start builds
//! (`loop_run`).
use super::held_short_tests::{Model, loop_run};
use crate::console_cmd::host_harness::Harness;
use app::command::Command;
use scope_core::decode::job::LIVE_PERIOD_MS;
use scope_core::decode::menu::{DEFAULT, DecodeItem, Protocol, with_protocol};
use scope_core::setup::Setup;

/// The bytes on the bus.
const SENT: [u32; 2] = [0xA5, 0x3C];

fn apply(h: &mut Harness, command: Command) {
    let (app, mut ports) = h.s.acq.app_view(&mut h.s.hw.fpga);
    app.apply(command, &mut ports).unwrap();
}

/// The user turns `change` of the running acquisition.
fn turn(h: &mut Harness, change: fn(&mut Setup)) {
    let mut setup = *h.s.acq.app.user();
    change(&mut setup);
    apply(h, Command::SetUser(setup));
    assert_eq!(h.s.acq.app.acq_setup().expect("a setup").ch, setup.ch);
}

/// A record of `setup`: SPI, clock on CH1 (-50 / 50), data on CH2 at the codes `data` (low, high);
/// `SENT` from the trigger on, or the quiet bus.
fn spi_record(setup: &Setup, data: [i8; 2], burst: bool) -> Model {
    const HALF_BIT: usize = 8;
    let regs = setup.acq().derive();
    let (ring, trig) = (regs.regs.ring_log2(), regs.trig_sample as usize);
    let len = fpga_model::Record::capacity(fpga_model::Fmt::Dual, ring);
    let (mut a, mut b) = (vec![-50; len], vec![data[0]; len]);
    if burst {
        let bits = SENT.iter().flat_map(|byte| (0..8).rev().map(move |bit| byte >> bit & 1));
        let halves = bits.flat_map(|bit| [(-50, bit), (50, bit)]);
        for (i, (clock, bit)) in halves.enumerate() {
            let at = trig + i * HALF_BIT;
            a[at..at + HALF_BIT].fill(clock);
            b[at..at + HALF_BIT].fill(data[bit as usize]);
        }
    }
    let record = fpga_model::Record::new(fpga_model::Fmt::Dual, ring, 0, [&a, &b], Some((trig, 0)));
    let status = fpgamap::regs::status::STOPPED | fpgamap::regs::status::DONE_ANY;
    fpga_model::RegFile::with(fpga_model::Take::held(vec![record], status))
}

/// One loop run over such a record; the bytes the bus row lists then.
fn record(h: &mut Harness, data: [i8; 2], burst: bool) -> Vec<u32> {
    h.ms += LIVE_PERIOD_MS;
    let setup = h.s.acq.app.acq_setup().expect("a setup");
    let mut m = spi_record(&setup, data, burst);
    loop_run(h.s.acq, &mut m, &setup, h.ms).expect("the run starts");
    h.s.acq.decode.entries().0.iter().map(|e| e.value).collect()
}

/// V/div or the position of the data channel is turned while the bus is quiet: the next burst is
/// not read at the levels of the old picture (all its bits on one side of them: 00 or FF listed for
/// every byte), the one after it is listed.
#[test]
fn a_vertical_change_drops_the_decode_levels() {
    // the data line's codes: before, and after the change
    const BEFORE: [i8; 2] = [0, 40];
    const V_DIV: fn(&mut Setup) = |s| s.ch[1].range += 2;
    const POSITION: fn(&mut Setup) = |s| s.ch[1].pos += 25;
    for (what, change, after) in [("V/div", V_DIV, [0, 10]), ("position", POSITION, [25, 65])] {
        let mut h = Harness::boot(crate::test_drive::drive());
        turn(&mut h, |s| s.ch[1].on = true);
        let spi = with_protocol(DecodeItem::Decode.put(DEFAULT, 1), Protocol::Spi);
        apply(&mut h, Command::SetDecode(spi));
        let _ = record(&mut h, BEFORE, true);
        assert_eq!(record(&mut h, BEFORE, true), SENT, "{what}: running");
        assert_eq!(record(&mut h, BEFORE, false), [], "{what}: quiet");
        turn(&mut h, change);
        assert_eq!(record(&mut h, after, false), [], "{what}: quiet, changed");
        assert_eq!(record(&mut h, after, true), [], "{what}: the first burst");
        assert_eq!(record(&mut h, after, true), SENT, "{what}: the second");
    }
}
