//! The one CRC32 of the app (settings clusters, the journal of the user drive, FPGA image check,
//! reference-waveform records, record fingerprints). Host tests (cwd `mcu/`): `cargo test -p crc32
//! --target x86_64-unknown-linux-gnu`.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

/// The CRC register after 4 zero-fed bits for each nibble value (reflected polynomial 0xEDB8_8320).
const NIBBLE: [u32; 16] = {
    let mut t = [0u32; 16];
    let mut n = 0;
    while n < 16 {
        let mut c = n as u32;
        let mut bit = 0;
        while bit < 4 {
            c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            bit += 1;
        }
        t[n] = c;
        n += 1;
    }
    t
};

/// CRC32 (IEEE, reflected, = Python zlib.crc32): `crc32(crc32(0, a), b) == crc32(0, a ++ b)`.
/// Two table steps per byte (low nibble, then high nibble).
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in bytes {
        c ^= u32::from(b);
        c = (c >> 4) ^ NIBBLE[(c & 15) as usize];
        c = (c >> 4) ^ NIBBLE[(c & 15) as usize];
    }
    !c
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bit-at-a-time definition of the same CRC.
    fn crc32_bitwise(crc: u32, bytes: &[u8]) -> u32 {
        let mut c = !crc;
        for &b in bytes {
            c ^= u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }

    #[test]
    fn nibble_steps_equal_the_bitwise_definition() {
        let data: std::vec::Vec<u8> =
            (0..1000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        for start in [0, 1, 0xDEAD_BEEF, u32::MAX] {
            for len in [0, 1, 2, 7, 255, 1000] {
                assert_eq!(crc32(start, &data[..len]), crc32_bitwise(start, &data[..len]));
            }
        }
    }

    #[test]
    fn check_value_matches_zlib() {
        assert_eq!(crc32(0, b""), 0);
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"1234"), b"56789"), 0xCBF4_3926);
    }
}
