//! `CalibIo`: the boot write and the texts of `CALIB?` (the file itself: settings tests_calib.rs).
use super::*;
use crate::calib::CalibIo;
use settings::calib::LEN;

/// The master part of the made-up calibration record, zeros behind it.
fn area() -> [u8; LEN] {
    let (mut a, master) =
        ([0; LEN], &crate::test_drive::record::TABLE[scope_core::fe::MASTER_SHIFT..]);
    a[..master.len()].copy_from_slice(master);
    a
}

fn booted(d: &mut Ram, flash: &[u8; LEN]) -> CalibIo {
    let mut io = CalibIo::new();
    io.open(d, &mut [0; SECTOR as usize], flash);
    io
}

#[test]
fn query_names_every_state() {
    let (mut d, a) = (ram(), area());
    assert_eq!(CalibIo::new().query(&mut d, &a), ("no copy", ""));
    let io = booted(&mut d, &a);
    let n = d.writes;
    assert_eq!(io.query(&mut d, &a), ("copy equal", ""));
    let mut other = a;
    other[9000] = 1; // behind the record
    assert_eq!(booted(&mut d, &other).query(&mut d, &other), ("copy equal", ""));
    other[100] ^= 1;
    assert_eq!(booted(&mut d, &other).query(&mut d, &other), ("copy differs", ""));
    let erased = [0xFF; LEN];
    assert_eq!(
        booted(&mut d, &erased).query(&mut d, &erased),
        ("copy differs", "Calibration in the flash damaged")
    );
    assert_eq!(d.writes, n);
    let at = (0..d.d.len()).step_by(4096).find(|&i| d.d[i..i + 4] == *b"CALB").unwrap();
    d.d[at + 100] ^= 1;
    assert_eq!(io.query(&mut d, &a), ("copy damaged", ""));
    d.refuse = true;
    assert_eq!(io.query(&mut d, &a), ("ERR", "USB busy"));
}

#[test]
fn refused_boot_says_why() {
    let a = area();
    let mut d = ram();
    let erased = [0xFF; LEN];
    assert_eq!(
        booted(&mut d, &erased).query(&mut d, &erased),
        ("no copy", "Calibration in the flash damaged")
    );

    let (v, mut buf) = (Volume::mount(&mut d).unwrap(), [0; SECTOR as usize]);
    let (_, free) = v.largest_free_run(&mut d, &mut buf).unwrap();
    v.create(&mut d, &mut buf, "", "FULL.BIN", free).unwrap();
    assert_eq!(booted(&mut d, &a).query(&mut d, &a), ("no copy", "Drive full"));

    let mut d = ram();
    v.create(&mut d, &mut buf, "SYSTEM", "CALIB.BIN", 1).unwrap();
    assert_eq!(
        booted(&mut d, &a).query(&mut d, &a),
        ("copy damaged", "Wrong size, delete the file")
    );

    d.present = false;
    assert_eq!(booted(&mut d, &a).query(&mut d, &a), ("no copy", "No drive"));
}
