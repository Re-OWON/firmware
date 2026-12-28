//! USB Mass Storage class for [usb-device](https://crates.io/crates/usb-device): SCSI over the
//! Bulk-Only Transport. Derived from usbd-storage 4.0.0 (MIT, Andrii Pohrebniak,
//! <https://github.com/apohrebniak/usbd-storage>); the licence text is in `LICENSE`, the changes
//! and the Cargo features (`scsi`, `bbb`) are in `README.md`.
//!
//! Subclasses: [SCSI], or your own over the [Transport](crate::transport::Transport) trait.
//! Transports: [Bulk Only], or your own over the same trait.

// Link the feature-gated modules when present, falling back to the parent module otherwise so the
// crate docs resolve regardless of enabled features.
#![cfg_attr(feature = "scsi", doc = "[SCSI]: crate::subclass::scsi")]
#![cfg_attr(not(feature = "scsi"), doc = "[SCSI]: crate::subclass")]
#![cfg_attr(feature = "bbb", doc = "[Bulk Only]: crate::transport::bbb")]
#![cfg_attr(not(feature = "bbb"), doc = "[Bulk Only]: crate::transport")]
#![cfg_attr(not(test), no_std)]

#[cfg(feature = "bbb")]
pub(crate) mod buffer;
pub mod subclass;
pub mod transport;

/// USB Mass Storage Class code
pub const CLASS_MASS_STORAGE: u8 = 0x08;
