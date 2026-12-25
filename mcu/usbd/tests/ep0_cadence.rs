//! Case: an EP0 SETUP that arrives while the status ZLP
//! of the previous control transfer is still unread (the main loop's pass is long, no `poll()` for > 5 ms).
//!
//! Main's reading of the review's "section (3)" (that section is not in the review file): the case = a new EP0 SETUP
//! arrives while CTR_RX of an earlier OUT / status ZLP is still pending. Three hardware models (model/mod.rs): Discard
//! (host retries; the poll-time driver survives), AcceptUnflagged (variant S: the poll-time driver reads the ZLP, finds
//! COUNT 8, BufferOverflow, no re-arm -> EP0 dead until the next SETUP), AckDrop (variant D: the SETUP is gone, the
//! host's IN tokens are NAKed until its 5 s timeout). The poll-time driver (commit 6c5ae591a, test commit
//! 938bce0d5) FAILs AcceptUnflagged and AckDrop and PASSes Discard; the interrupt-time capture PASSes all
//! three: the interrupt entry clears CTR_RX of the ZLP and re-arms EP0 within the interrupt latency, before the next
//! SETUP can arrive.
//!
//! Unit evidence: variant S VERIFIED - 59/400 EP0 requests lost
//! with the take loop on; in every failing window EP0R = 0x6260 (CTR_RX 0, STAT_RX NAK, SETUP 0,
//! STAT_TX NAK), COUNT0_RX = 8, buffer = the lost SETUP. So `AcceptUnflagged` = the real GD32F303;
//! the other two models stay as guards. Each model runs with both triggers (`SetupBlockedWhen`:
//! CTR_RX set / CTR_RX set or STAT_RX NAK), as the log does not separate them.

mod model;

use model::fw::{DEVICE_DESCRIPTOR_LENGTH, Fw, GET_DEVICE_DESCRIPTOR, PASS_US};
use model::{Handshake, SetupBlockedWhen, SetupWhileRxPending, Variant, all_variants};

/// the long main loop pass (no poll) around the status ZLP and the next SETUP
const LONG_PASS_US: u64 = 6_000;

/// Back-to-back control transfers, the second SETUP right after the first one's status ZLP inside one long main pass.
/// Returns (second request answered, third request answered = EP0 alive afterwards).
fn back_to_back_in_long_pass(variant: Variant) -> (bool, bool) {
    let mut fw = Fw::boot(variant);
    fw.bus_reset();

    // request 1, ordinary cadence up to its data stage end
    assert_eq!(
        fw.host_setup(GET_DEVICE_DESCRIPTOR),
        Handshake::Ack,
        "{variant:?}: request 1 SETUP"
    );
    let first = fw.data_stage(DEVICE_DESCRIPTOR_LENGTH, fw.now_us + model::fw::HOST_TIMEOUT_US);
    assert!(model::fw::is_device_descriptor(&first), "{variant:?}: request 1 data stage");

    // long main pass: the status ZLP of request 1, then the SETUP of request 2, no poll in between. The model has no time:
    // `host_out` runs the interrupt entry at once (the ZLP is re-armed before the SETUP), so the SETUP is never blocked
    // here and LONG_PASS_US only moves the host clock. With the entry late (model `host_out` without `interrupt`) the
    // variants differ: Discard NAKs the SETUP, AckDrop and AcceptUnflagged lose the second request (checked 12-25).
    assert_eq!(fw.host_out(0, &[]), Handshake::Ack, "{variant:?}: status ZLP of request 1");
    let second_acked = fw.host_setup(GET_DEVICE_DESCRIPTOR) == Handshake::Ack;
    fw.now_us += LONG_PASS_US;
    let second =
        fw.finish_control_in(GET_DEVICE_DESCRIPTOR, second_acked, DEVICE_DESCRIPTOR_LENGTH);

    let third = fw.get_device_descriptor();
    assert_eq!(fw.interrupt_left_requested, 0, "{variant:?}: interrupt line left requested");
    (model::fw::is_device_descriptor(&second), third)
}

fn variant(setup: SetupWhileRxPending, blocked_when: SetupBlockedWhen) -> Variant {
    Variant { setup, blocked_when }
}

#[test]
fn ordinary_cadence_all_variants() {
    for v in all_variants() {
        let mut fw = Fw::boot(v);
        fw.bus_reset();
        for _ in 0..3 {
            assert!(fw.get_device_descriptor(), "{v:?}: ordinary request");
            fw.pass(PASS_US);
        }
        let counters = fw.peripheral().ep0_counters();
        assert_eq!(
            (counters.setups, counters.zlp_acks, counters.out_without_setup),
            (3, 3, 0),
            "{v:?}"
        );
    }
}

#[test]
fn setup_during_long_pass_discard() {
    for blocked_when in [SetupBlockedWhen::RxPending, SetupBlockedWhen::RxPendingOrNak] {
        assert_eq!(
            back_to_back_in_long_pass(variant(SetupWhileRxPending::Discard, blocked_when)),
            (true, true)
        );
    }
}

#[test]
fn setup_during_long_pass_accept_unflagged() {
    for blocked_when in [SetupBlockedWhen::RxPending, SetupBlockedWhen::RxPendingOrNak] {
        let v = variant(SetupWhileRxPending::AcceptUnflagged, blocked_when);
        assert_eq!(back_to_back_in_long_pass(v), (true, true), "{v:?}");
    }
}

#[test]
fn setup_during_long_pass_ack_drop() {
    for blocked_when in [SetupBlockedWhen::RxPending, SetupBlockedWhen::RxPendingOrNak] {
        let v = variant(SetupWhileRxPending::AckDrop, blocked_when);
        assert_eq!(back_to_back_in_long_pass(v), (true, true), "{v:?}");
    }
}
