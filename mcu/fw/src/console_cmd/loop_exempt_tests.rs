//! Host tests (FWHOST harness) of the passes that `LOOP?` counts apart: a test command that holds
//! its pass must not read as a slow main loop.
use super::host_harness::Harness;

/// The reply of `line` and the passes counted as exempt while it ran.
fn exempt_passes(h: &mut Harness, line: &str) -> (String, u32) {
    let before = h.s.diag.loop_stat.exempt;
    let reply = h.line(line);
    (reply, h.s.diag.loop_stat.exempt - before)
}

#[test]
fn a_command_that_holds_its_pass_is_no_loop_sample() {
    let mut h = Harness::boot(crate::test_drive::drive());
    let (_, exempt) = exempt_passes(&mut h, "NOTE?");
    assert_eq!(exempt, 0, "a query answered at once is a sample");
    for (line, record) in [("XR 1000", "%XR"), ("SHOT?", "%SHOT")] {
        let (reply, exempt) = exempt_passes(&mut h, line);
        assert!(reply.contains(record), "{line}: {reply:?}");
        assert_eq!(exempt, 1, "{line}: its one pass");
    }
    // FWA-31: a chunked flash read holds its pass
    let (reply, exempt) = exempt_passes(&mut h, "S1CRC? 0 100");
    assert!(reply.contains("%S1CRC"), "{reply:?}");
    assert_eq!(exempt, 1, "S1CRC?: its one pass");
    // XW holds its pass for its frames: the harness cannot run them (raw bus and DMA writes), so
    // the refusal of a foreign image (same arm, the flag is set before the handler) stands for it
    h.s.hw.fpga.ungated().0.rows.answer(fpgamap::regs::IMAGE_ID.addr(), 0x53C3);
    let (reply, exempt) = exempt_passes(&mut h, "XW 4 1");
    assert!(reply.starts_with("ERR XW"), "{reply:?}");
    assert_eq!(exempt, 1, "XW: its one pass");
}
