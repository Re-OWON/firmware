//! Host test of the file names (`FileName::text`).
use super::*;

/// A name that takes the File no.
type Numbered = fn(u8) -> FileName;

/// Every name in the order of File no. 1 to 8. A wrong one would hide the files a user saved
/// before, or write over another file; a number past the last means the last file.
#[test]
fn every_file_has_its_name() {
    let numbered: [(Numbered, [&str; 8]); 4] = [
        (
            FileName::Wave,
            [
                "WAVE1.CSV",
                "WAVE2.CSV",
                "WAVE3.CSV",
                "WAVE4.CSV",
                "WAVE5.CSV",
                "WAVE6.CSV",
                "WAVE7.CSV",
                "WAVE8.CSV",
            ],
        ),
        (
            FileName::Image,
            [
                "IMAGE1.BMP",
                "IMAGE2.BMP",
                "IMAGE3.BMP",
                "IMAGE4.BMP",
                "IMAGE5.BMP",
                "IMAGE6.BMP",
                "IMAGE7.BMP",
                "IMAGE8.BMP",
            ],
        ),
        (
            FileName::Log,
            [
                "LOG1.CSV", "LOG2.CSV", "LOG3.CSV", "LOG4.CSV", "LOG5.CSV", "LOG6.CSV", "LOG7.CSV",
                "LOG8.CSV",
            ],
        ),
        (
            |n| crate::arb::file_name(n + 1),
            [
                "ARB1.CSV", "ARB2.CSV", "ARB3.CSV", "ARB4.CSV", "ARB5.CSV", "ARB6.CSV", "ARB7.CSV",
                "ARB8.CSV",
            ],
        ),
    ];
    for (file, names) in numbered {
        for (n, name) in (0..).zip(names) {
            assert_eq!(file(n).text(&mut [0; 12]), name);
        }
        assert_eq!(file(8).text(&mut [0; 12]), names[7]);
    }
    for (file, name) in
        [(FileName::Fft, "FFT.CSV"), (FileName::Bode, "BODE.CSV"), (FileName::Decode, "DECODE.CSV")]
    {
        assert_eq!(file.text(&mut [0; 12]), name);
    }
}
