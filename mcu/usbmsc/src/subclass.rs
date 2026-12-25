//! USB Mass Storage subclasses

#[cfg(all(feature = "bbb", feature = "scsi"))]
use crate::subclass::scsi::{Scsi, ScsiCommand};
#[cfg(all(feature = "scsi", feature = "bbb"))]
use {
    crate::transport::bbb::{BulkOnly, BulkOnlyError},
    crate::transport::{CommandStatus, TransportError},
    core::borrow::BorrowMut,
    usb_device::bus::UsbBus,
};

#[cfg(feature = "scsi")]
use usb_device::{
    bus::InterfaceNumber,
    control::RequestType,
    control::{Recipient, Request},
};

#[cfg(feature = "scsi")]
pub mod scsi;

#[cfg(feature = "scsi")]
pub(crate) fn is_class_request_for_interface(req: &Request, interface: InterfaceNumber) -> bool {
    req.request_type == RequestType::Class
        && req.recipient == Recipient::Interface
        && req.index == u16::from(u8::from(interface))
}

/// The subclass' command and a LUN it is addressed to
pub struct Command<'a, Kind, Class> {
    #[cfg_attr(
        not(all(feature = "bbb", feature = "scsi")),
        expect(dead_code, reason = "read by the Bulk-Only SCSI command methods only")
    )]
    class: &'a mut Class,
    pub kind: Kind,
    pub lun: u8,
}

/// [SCSI] over [Bulk Only Transport] command
///
/// [SCSI]: crate::subclass::scsi::Scsi
/// [Bulk Only Transport]: crate::transport::bbb::BulkOnly
#[cfg(all(feature = "bbb", feature = "scsi"))]
impl<'a, 'alloc, Bus: UsbBus + 'alloc, Buf: BorrowMut<[u8]>>
    Command<'a, ScsiCommand, Scsi<BulkOnly<'alloc, Bus, Buf>>>
{
    /// [crate::transport::bbb::BulkOnly::read_data]
    pub fn read_data(&mut self, dst: &mut [u8]) -> Result<usize, TransportError<BulkOnlyError>> {
        self.class.transport.read_data(dst)
    }

    /// [crate::transport::bbb::BulkOnly::takes_host_data]
    pub fn takes_host_data(&self) -> bool {
        self.class.transport.takes_host_data()
    }

    /// [crate::transport::bbb::BulkOnly::host_data_complete]
    pub fn host_data_complete(&self) -> bool {
        self.class.transport.host_data_complete()
    }

    /// [crate::transport::bbb::BulkOnly::write_data]
    pub fn write_data(&mut self, src: &[u8]) -> Result<usize, TransportError<BulkOnlyError>> {
        self.class.transport.write_data(src)
    }

    /// [crate::transport::bbb::BulkOnly::try_write_data_all]
    pub fn try_write_data_all(&mut self, src: &[u8]) -> Result<(), TransportError<BulkOnlyError>> {
        self.class.transport.try_write_data_all(src)
    }

    /// Mark command as successful (0x00)
    ///
    /// # Arguments
    /// * num_bytes_processed - the actual number of bytes the device has actually processed.
    ///   The `dCBWDataTransferLength - num_bytes_processed` is what is going to be sent
    ///   in the CSW
    pub fn pass(self, num_bytes_processed: u32) {
        self.class.transport.set_status(CommandStatus::Passed, num_bytes_processed);
    }

    /// Mark command as failed (0x01)
    ///
    /// # Arguments
    /// * num_bytes_processed - the actual number of bytes the device has actually processed.
    ///   The `dCBWDataTransferLength - num_bytes_processed` is what is going to be sent
    ///   in the CSW
    pub fn fail(self, num_bytes_processed: u32) {
        self.class.transport.set_status(CommandStatus::Failed, num_bytes_processed);
    }

    /// Mark command as phase-failed (0x02)
    pub fn fail_phase(self) {
        self.class.transport.set_status(CommandStatus::PhaseError, 0);
    }
}
