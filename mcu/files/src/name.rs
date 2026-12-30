//! The names of the files in the root of the user drive; the text is written where it is read.

/// A file the scope writes or reads by a fixed name. The number is the File no. setting: 0 = the
/// file of number 1, a number above 7 = the file of number 8.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileName {
    Wave(u8),
    Image(u8),
    Log(u8),
    Arb(u8),
    Fft,
    Bode,
    Decode,
}
