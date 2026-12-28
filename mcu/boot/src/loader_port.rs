//! The serial port of the rescue with the RAM loader image it takes (`boot::load`).

use crate::chip::Hardware;
use boot::load::{Load, PACKET_BYTES, Port};
use settings::loader_image::{LINK_ADDR, MAX_LEN};
use usb_device::{bus::UsbBusAllocator, class::UsbClass};
use usbd_serial::CdcAcmClass;

type Bus = usbd::UsbBus<usbd::ChipHardware>;

struct Serial<'a>(CdcAcmClass<'a, Bus>);

impl Port for Serial<'_> {
    fn read(&mut self, packet: &mut [u8; PACKET_BYTES]) -> usize {
        self.0.read_packet(packet).unwrap_or(0)
    }
    fn write(&mut self, packet: &[u8]) -> bool {
        self.0.write_packet(packet).is_ok()
    }
}

pub struct LoaderPort<'a> {
    serial: Serial<'a>,
    load: Load<'static>,
}

impl<'a> LoaderPort<'a> {
    /// Called once per reset: it takes the RAM the image is linked for.
    pub fn new(bus: &'a UsbBusAllocator<Bus>) -> Self {
        // SAFETY: LINK_ADDR..LINK_ADDR + MAX_LEN is free RAM (link.x asserts that the statics end
        // below it and the stack stays above); called once, by `rescue::run`, which never returns.
        let image = unsafe { &mut *(LINK_ADDR as *mut [u8; MAX_LEN]) };
        LoaderPort {
            serial: Serial(CdcAcmClass::new(bus, PACKET_BYTES as u16)),
            load: Load::new(image),
        }
    }

    pub fn class(&mut self) -> &mut dyn UsbClass<Bus> {
        &mut self.serial.0
    }

    /// One pass; Some = the image may be started at this address. A port that is not configured
    /// (cable out, bus reset, suspend) drops the take. `drive_at_rest`: see `Load::poll`.
    pub fn poll(
        &mut self,
        configured: bool,
        chip: &mut Hardware,
        drive_at_rest: bool,
    ) -> Option<u32> {
        if !configured {
            self.load.unplugged();
            return None;
        }
        self.load.poll(&mut self.serial, chip, drive_at_rest)
    }
}
