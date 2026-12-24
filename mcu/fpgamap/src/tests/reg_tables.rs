//! Host tests of fpgamap: register map tables: Reg32 word order, front-end slices, start rows, unit
//! test rows.
use super::*;

fn slice_mask(reg: u8) -> u16 {
    W_SLICES
        .iter()
        .filter(|s| s.0 == reg)
        .map(|&(_, lo, w)| (((1u32 << w) - 1) << lo) as u16)
        .fold(0, |a, m| a | m)
}

#[test]
fn reg32_low_word_first() {
    let mut b = Rec::default();
    SAMPLE_RELOAD.write(&mut b, 0x1234_5678u32);
    assert_eq!(b.writes(), vec![(SAMPLE_RELOAD.lo(), 0x5678), (SAMPLE_RELOAD.hi(), 0x1234)]);
    assert_eq!(SAMPLE_RELOAD.hi(), 0x21);
}

#[test]
fn front_end_fields_match_slices() {
    // each field set alone fills exactly one generated slice of FE_CH1; all set = the union of the
    // slices
    let zero = FrontEnd { coupling: 0, atten: false, bw_limit: false, gain: 0 };
    let parts = [
        FrontEnd { coupling: 3, ..zero }.word(),
        FrontEnd { atten: true, ..zero }.word(),
        FrontEnd { bw_limit: true, ..zero }.word(),
        FrontEnd { gain: 7, ..zero }.word(),
    ];
    let slices: Vec<u16> = W_SLICES
        .iter()
        .filter(|s| s.0 == crate::regs::addr::FE_CH1)
        .map(|&(_, lo, w)| (((1u32 << w) - 1) << lo) as u16)
        .collect();
    assert_eq!(parts.to_vec(), slices);
    assert_eq!(
        FrontEnd { coupling: 3, atten: true, bw_limit: true, gain: 7 }.word(),
        slice_mask(crate::regs::addr::FE_CH2)
    );
}

#[test]
fn slices_disjoint_and_in_word() {
    let mask = |&(_, lo, w): &(u8, u8, u8)| (((1u32 << w) - 1) << lo) as u16;
    for (i, slice) in W_SLICES.iter().enumerate() {
        let (reg, lo, w) = *slice;
        assert!(w >= 1 && u32::from(lo) + u32::from(w) <= 16, "0x{reg:02X}");
        for (j, other) in W_SLICES.iter().enumerate() {
            if j != i && other.0 == reg {
                assert_eq!(mask(slice) & mask(other), 0, "0x{reg:02X} slices overlap");
            }
        }
    }
}

/// The rows the acquisition start writes / polls (recorder, trigger, fectl windows) are distinct
/// addresses.
#[test]
fn start_rows_are_unique() {
    let rows = [
        CMD_ARM,
        RUN,
        ROLL,
        STOP_REQ,
        CMD_RUN_HOLD,
        PRE,
        POST,
        RING_LOG2,
        SEQUENCE,
        STATUS,
        SAMPLE_RELOAD.lo(),
        SAMPLE_RELOAD.hi(),
        INTERLEAVE,
        PEAK,
        CH_ENABLE,
        FE_CH1,
        FE_CH2,
        OFFSET_CH1,
        OFFSET_CH2,
        CMD_FORCE,
        TRIG_SOURCE,
        TRIG_SLOPE,
        TRIG_SWEEP,
        TRIG_LEVEL_MODE,
        TRIG_HI_CH1,
        TRIG_LO_CH1,
        TRIG_HI_CH2,
        TRIG_LO_CH2,
        TRIG_MEAN_CH1,
        TRIG_MEAN_CH2,
    ];
    for (i, a) in rows.iter().enumerate() {
        assert!(!rows[..i].contains(a), "0x{a:02X} twice");
    }
}

/// Every word of a wide value is a settings row with a write slice.
#[test]
fn wide_values_are_settings_rows() {
    for g in WIDE_ROWS {
        for a in g.iter() {
            assert!(W_SLICES.iter().any(|s| s.0 == *a), "word 0x{a:02X} has no write slice");
        }
    }
}

/// The SWEEP row takes the enum's number as it is: Single = 2.
#[test]
fn sweep_single_is_row_value_two() {
    assert_eq!(Sweep::Single as u16, 2);
}

/// Unit test rows (generated from regmap_v3.TEST_ROWS): unique, by address, the revision row at
/// 0x90, page 1
/// (0x91-0x9F) in the debug and the unit image, every other one in the unit image only,
/// none on a row the start writes.
#[test]
#[expect(
    clippy::assertions_on_constants,
    reason = "the assertion pins a compile-time layout / table fact next to the code that relies \
        on it; a const assertion would hide it from the test report"
)]
fn unit_test_rows_generated() {
    use regs::test_rows::*;
    assert_eq!(UT_REV, 0x90);
    assert!(ROWS.windows(2).all(|w| w[0].0 < w[1].0), "unique, by address");
    let (debug, unit) = (1 << regs::image_kind::DEBUG, 1 << regs::image_kind::UNIT);
    assert!(
        ROWS.iter()
            .all(|&(a, m)| m == if (0x91..=0x9F).contains(&a) { debug | unit } else { unit })
    );
    assert!(ROWS.contains(&(UT_REV, unit)));
    assert!(UNIT_REV > 0, "0 = a full image without the bank");
    for a in
        [CMD_ARM, RUN, STATUS, FE_CH1, CMD_TAKE, RECORD_FIFO, IMAGE_ID, MAP_REV, CMD_STATS_SNAP]
    {
        assert!(!ROWS.iter().any(|r| r.0 == a), "0x{a:02X}");
    }
}
