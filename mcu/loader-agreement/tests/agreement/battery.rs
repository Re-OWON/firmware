//! `ramloader::battery` against `app::low_battery`: the floor and its answer for every reading.

use app::low_battery as owner;
use ramloader::battery as copy;

fn mine(reading: Option<u32>) -> (u8, u32) {
    match copy::flash_floor(reading) {
        Ok(()) => (0, 0),
        Err(copy::Low::Below(mv)) => (1, mv),
        Err(copy::Low::NoReading) => (2, 0),
    }
}

fn theirs(reading: Option<u32>) -> (u8, u32) {
    match owner::flash_floor(reading) {
        Ok(()) => (0, 0),
        Err(owner::Low::Below(mv)) => (1, mv),
        Err(owner::Low::NoReading) => (2, 0),
    }
}

#[test]
fn flash_battery_floor_is_that_of_the_app() {
    assert_eq!(copy::FLASH_MIN_READING_MV, owner::FLASH_MIN_READING_MV);
    for mv in (0..=6000).chain([u32::MAX - 1, u32::MAX]) {
        assert_eq!(mine(Some(mv)), theirs(Some(mv)), "{mv} mV");
    }
    assert_eq!(mine(None), theirs(None));
    assert_eq!((mine(Some(3499)).0, mine(Some(3500)).0, mine(None).0), (1, 0, 2));
}
