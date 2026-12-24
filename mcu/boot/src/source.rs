//! The user drive as the update path sees it: read only.

/// The read of the user drive failed; the caller reacts the same for every cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadFault;

/// The user drive, read only: there is no write in this trait, so the update path cannot change the
/// drive.
pub trait Source {
    fn read(&mut self, address: u32, buf: &mut [u8]) -> Result<(), ReadFault>;
}
