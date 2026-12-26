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
    let (reply, exempt) = exempt_passes(&mut h, "SHOT?");
    assert!(reply.contains("%SHOT"), "SHOT?: {reply:?}");
    assert_eq!(exempt, 1, "SHOT?: its one pass");
    // A chunked flash read holds its pass
    let (reply, exempt) = exempt_passes(&mut h, "S1CRC? 0 100");
    assert!(reply.contains("%S1CRC"), "{reply:?}");
    assert_eq!(exempt, 1, "S1CRC?: its one pass");
}
