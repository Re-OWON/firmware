//! The fw side of the tests: bus + UsbDevice built, then the USBD interrupt unmasked (fw order),
//! then main loop passes that call `UsbDevice::poll`. The interrupt entry
//! `Peripheral::on_interrupt` runs after every hardware event while the model requests the
//! interrupt line (on the chip it preempts the main loop within microseconds).

use usb_device::bus::UsbBusAllocator;
use usb_device::class::UsbClass;
use usb_device::device::{
    StringDescriptors, UsbDevice, UsbDeviceBuilder, UsbDeviceState, UsbVidPid,
};
use usbd::{Peripheral, UsbBus};

use super::{Handshake, UsbdModel, Variant};

pub type Bus = UsbBus<UsbdModel>;

/// GET_DESCRIPTOR(DEVICE), wLength 18: three 8-byte IN packets (bMaxPacketSize0 = 8, the usb-device
/// default).
pub const GET_DEVICE_DESCRIPTOR: [u8; 8] = [0x80, 0x06, 0x00, 0x01, 0x00, 0x00, 18, 0];
pub const DEVICE_DESCRIPTOR_LENGTH: usize = 18;
/// main loop pass time of an ordinary pass and the host's control-transfer timeout (Linux usbtmc
/// and usbfs: 5 s), in model microseconds
pub const PASS_US: u64 = 1_000;
pub const HOST_TIMEOUT_US: u64 = 5_000_000;

pub struct Fw {
    peripheral: &'static Peripheral<UsbdModel>,
    device: UsbDevice<'static, Bus>,
    /// interrupt entries after which the model still requested the line (on the chip: an interrupt
    /// storm)
    pub interrupt_left_requested: u32,
    pub interrupt_entries: u32,
    pub now_us: u64,
}

/// Peripheral and bus allocator; classes are allocated from it before `Fw::build`.
pub fn allocator(
    variant: Variant,
) -> (&'static Peripheral<UsbdModel>, &'static UsbBusAllocator<Bus>) {
    let peripheral = super::leaked_peripheral(variant);
    (peripheral, Box::leak(Box::new(UsbBus::new(peripheral))))
}

impl Fw {
    pub fn boot(variant: Variant) -> Fw {
        let (peripheral, bus) = allocator(variant);
        Fw::build(peripheral, bus)
    }

    pub fn build(
        peripheral: &'static Peripheral<UsbdModel>,
        bus: &'static UsbBusAllocator<Bus>,
    ) -> Fw {
        let device = UsbDeviceBuilder::new(bus, UsbVidPid(0x5345, 0x1234))
            .strings(&[StringDescriptors::default().product("model")])
            .unwrap()
            .build();
        let mut fw =
            Fw { peripheral, device, interrupt_left_requested: 0, interrupt_entries: 0, now_us: 0 };
        fw.interrupt();
        fw
    }

    /// The enumeration-descriptor test device: all three strings set (manufacturer, product,
    /// serial) and IADs on, like the fw's builder call in fw/src/pass/boot.rs.
    pub fn build_three_strings(
        peripheral: &'static Peripheral<UsbdModel>,
        bus: &'static UsbBusAllocator<Bus>,
    ) -> Fw {
        let device = UsbDeviceBuilder::new(bus, UsbVidPid(0x5345, 0x1234))
            .composite_with_iads()
            .strings(&[StringDescriptors::default()
                .manufacturer("Re:OWON")
                .product("HDS307S")
                .serial_number("SN0001")])
            .unwrap()
            .build();
        let mut fw =
            Fw { peripheral, device, interrupt_left_requested: 0, interrupt_entries: 0, now_us: 0 };
        fw.interrupt();
        fw
    }

    pub fn state(&self) -> UsbDeviceState {
        self.device.state()
    }

    pub fn model(&self) -> &UsbdModel {
        self.peripheral.hardware()
    }

    pub fn peripheral(&self) -> &'static Peripheral<UsbdModel> {
        self.peripheral
    }

    /// The USBD_LP interrupt: one entry while the line is requested.
    pub fn interrupt(&mut self) {
        if self.model().interrupt_requested() {
            self.peripheral.on_interrupt();
            self.interrupt_entries += 1;
            if self.model().interrupt_requested() {
                self.interrupt_left_requested += 1;
            }
        }
    }

    /// One main loop pass: `UsbDevice::poll` with `classes`.
    pub fn pass_with(&mut self, classes: &mut [&mut dyn UsbClass<Bus>], pass_us: u64) -> bool {
        let polled = self.device.poll(classes);
        self.now_us += pass_us;
        polled
    }

    pub fn pass(&mut self, pass_us: u64) {
        self.pass_with(&mut [], pass_us);
    }

    pub fn host_setup(&mut self, packet: [u8; 8]) -> Handshake {
        let h = self.model().host_setup(0, packet);
        self.interrupt();
        h
    }

    pub fn host_out(&mut self, ep: usize, data: &[u8]) -> Handshake {
        let h = self.model().host_out(ep, data);
        self.interrupt();
        h
    }

    pub fn host_in(&mut self, ep: usize) -> Handshake {
        let h = self.model().host_in(ep);
        self.interrupt();
        h
    }

    pub fn bus_reset(&mut self) {
        self.model().host_bus_reset();
        self.interrupt();
        self.pass(PASS_US);
    }

    /// The bus goes into suspend; the next pass sees it.
    pub fn suspend(&mut self) {
        self.model().host_suspend();
        self.interrupt();
    }

    /// The host resumes the bus; the next pass sees it.
    pub fn resume(&mut self) {
        self.model().host_resume();
        self.interrupt();
    }

    /// Data stage of a control IN transfer whose SETUP the device ACKed: IN tokens until a short
    /// packet or `length` bytes, a main pass after each packet and each NAK. `None` = no data
    /// within the 5 s timeout.
    pub fn data_stage(&mut self, length: usize, deadline: u64) -> Option<Vec<u8>> {
        self.pass(PASS_US);
        let mut data = Vec::new();
        loop {
            if self.now_us > deadline {
                return None;
            }
            match self.host_in(0) {
                Handshake::Data(packet) => {
                    let short = packet.len() < 8;
                    data.extend_from_slice(&packet);
                    self.pass(PASS_US);
                    if short || data.len() >= length {
                        return Some(data);
                    }
                }
                Handshake::Nak => self.pass(PASS_US),
                _ => return None,
            }
        }
    }

    /// Host side of a control IN transfer after its first SETUP attempt: retry a SETUP that got no
    /// handshake, the data stage, then the status ZLP (NAKed until the device re-arms EP0). `None`
    /// = timeout (errno 110 on the host).
    pub fn finish_control_in(
        &mut self,
        packet: [u8; 8],
        mut setup_acked: bool,
        length: usize,
    ) -> Option<Vec<u8>> {
        let deadline = self.now_us + HOST_TIMEOUT_US;
        while !setup_acked {
            if self.now_us > deadline {
                return None;
            }
            self.pass(PASS_US);
            setup_acked = self.host_setup(packet) == Handshake::Ack;
        }
        let data = self.data_stage(length, deadline)?;
        loop {
            if self.now_us > deadline {
                return None;
            }
            match self.host_out(0, &[]) {
                Handshake::Ack => return Some(data),
                Handshake::Nak => self.pass(PASS_US),
                _ => return None,
            }
        }
    }

    /// A control request without data stage (SETUP, then the status IN ZLP, NAKed until the device
    /// has answered); the classes are polled on every pass. false = no answer within the host's
    /// timeout.
    pub fn control_no_data(
        &mut self,
        classes: &mut [&mut dyn UsbClass<Bus>],
        packet: [u8; 8],
    ) -> bool {
        let deadline = self.now_us + HOST_TIMEOUT_US;
        while self.host_setup(packet) != Handshake::Ack {
            if self.now_us > deadline {
                return false;
            }
            self.pass_with(classes, PASS_US);
        }
        self.pass_with(classes, PASS_US);
        while self.now_us <= deadline {
            match self.host_in(0) {
                Handshake::Data(data) if data.is_empty() => {
                    self.pass_with(classes, PASS_US);
                    return true;
                }
                Handshake::Nak => {
                    self.pass_with(classes, PASS_US);
                }
                _ => return false,
            }
        }
        false
    }

    /// One GET_DESCRIPTOR(DEVICE) at the ordinary cadence; true = the 18-byte device descriptor
    /// came back.
    pub fn get_device_descriptor(&mut self) -> bool {
        let acked = self.host_setup(GET_DEVICE_DESCRIPTOR) == Handshake::Ack;
        is_device_descriptor(&self.finish_control_in(
            GET_DEVICE_DESCRIPTOR,
            acked,
            DEVICE_DESCRIPTOR_LENGTH,
        ))
    }
}

pub fn is_device_descriptor(data: &Option<Vec<u8>>) -> bool {
    matches!(data, Some(d) if d.len() == DEVICE_DESCRIPTOR_LENGTH && d[0] == 18 && d[1] == 1)
}
