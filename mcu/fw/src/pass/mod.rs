//! Application layer of the fw crate: the main loop's state structs and pass functions (one module per owner) and the
//! helpers they call. Placement: `scpi_link` is cold (memory.x slow block by module pattern).
pub(crate) mod acq;
pub(crate) mod battery;
pub(crate) mod boot;
pub(crate) mod diag;
pub(crate) mod files;
pub(crate) mod fpga_update;
pub(crate) mod image;
pub(crate) mod keys;
pub(crate) mod measure;
pub(crate) mod modes;
pub(crate) mod notes;
pub(crate) mod power;
pub(crate) mod scpi_link;
pub(crate) mod screen;
pub(crate) mod selfcal;
pub(crate) mod shadow;
pub(crate) mod state;
pub(crate) mod timers;
pub(crate) mod usb_io;
