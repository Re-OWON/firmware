//! Host tests of the FRAME? hold (frame_hold.rs): valid at once, becomes valid, timeout, ordering, wrap.
use crate::frame_hold::{FrameHold, FrameHoldStep::*, FRAME_HOLD_TIMEOUT_MS as T};

#[test]
fn valid_at_once_serves_without_holding() {
    let mut h = FrameHold::new();
    assert_eq!(h.request(1000, true), Serve);
    assert!(!h.waiting());
    assert_eq!(h.step(1001, true), Idle);
}

#[test]
fn becomes_valid_serves_at_that_step() {
    let mut h = FrameHold::new();
    assert_eq!(h.request(1000, false), Idle);
    assert!(h.waiting());
    assert_eq!(h.step(1010, false), Idle);
    assert_eq!(h.step(1050, false), Idle);
    assert_eq!(h.step(1060, true), Serve);
    assert!(!h.waiting());
    assert_eq!(h.step(1061, true), Idle);
}

#[test]
fn timeout_serves_as_invalid() {
    let mut h = FrameHold::new();
    assert_eq!(h.request(1000, false), Idle);
    assert_eq!(h.step(1000 + T - 1, false), Idle);
    assert_eq!(h.step(1000 + T, false), Serve);
    assert!(!h.waiting());
}

#[test]
fn timeout_across_the_ms_wrap() {
    let mut h = FrameHold::new();
    let t0 = u32::MAX - 10;
    assert_eq!(h.request(t0, false), Idle);
    assert_eq!(h.step(t0.wrapping_add(T - 1), false), Idle);
    assert_eq!(h.step(t0.wrapping_add(T), false), Serve);
}

#[test]
fn second_request_waits_behind_the_first_and_gets_its_own_wait() {
    let mut h = FrameHold::new();
    assert_eq!(h.request(0, false), Idle);
    // valid now, but one waits before it: held, order kept
    assert_eq!(h.request(5, true), Idle);
    assert_eq!(h.step(6, true), Serve);
    assert!(h.waiting());
    assert_eq!(h.step(7, false), Idle);
    assert_eq!(h.step(6 + T, false), Serve);
    assert!(!h.waiting());
}
