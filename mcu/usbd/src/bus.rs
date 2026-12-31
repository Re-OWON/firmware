// Derived from stm32-usbd 0.8.0 (its bus, endpoint and endpoint_memory modules), MIT License,
// Copyright (c) 2018 Matti Virkkunen. Full licence text: lib.rs.
//! `usb_device::bus::UsbBus` for the GD32F303 USBD.

use core::cell::Cell;

use critical_section::Mutex;
use usb_device::bus::{PollResult, UsbBus as _, UsbBusAllocator};
use usb_device::endpoint::{EndpointAddress, EndpointType};
use usb_device::{Result, UsbDirection, UsbError};

use crate::interface_endpoints::InterfaceEndpoints;
use crate::registers::*;
use crate::{Hardware, Latches, PACKET_RAM_SIZE, Peripheral};

/// One packet buffer in packet RAM (USB-local byte address, size in bytes).
#[derive(Clone, Copy)]
struct Buffer {
    address: usize,
    capacity: usize,
}

#[derive(Clone, Copy, Default)]
struct Endpoint {
    ep_type: Option<EndpointType>,
    out_buffer: Option<Buffer>,
    in_buffer: Option<Buffer>,
}

/// usb-device bus over one [`Peripheral`].
pub struct UsbBus<H: 'static> {
    peripheral: &'static Peripheral<H>,
    endpoints: [Endpoint; ENDPOINT_COUNT],
    /// next free packet RAM byte (the descriptor table takes the first 8 B per endpoint)
    next_free_packet_ram: usize,
    interfaces: Mutex<Cell<InterfaceEndpoints>>,
}

/// COUNTx_RX buffer-size bits for an OUT buffer of at least `size` bytes: (rounded size,
/// BL_SIZE/NUM_BLOCK bits).
fn rx_buffer_size(size: usize) -> Result<(usize, u16)> {
    if size <= 62 {
        // units of 2 bytes, 0 = 0 bytes
        let size = (size + 1) & !0x01;
        Ok((size, ((size >> 1) << 10) as u16))
    } else if size <= 1024 {
        // BL_SIZE = 1: units of 32 bytes, 0 = 32 bytes
        let size = (size + 31) & !0x1f;
        Ok((size, (0x8000 | (((size >> 5) - 1) << 10)) as u16))
    } else {
        Err(UsbError::EndpointMemoryOverflow)
    }
}

/// EP_TYPE field bits for a usb-device endpoint type (control 01, isochronous 10, bulk 00,
/// interrupt 11).
fn type_bits(ep_type: EndpointType) -> u16 {
    const BITS: [u16; 4] = [0b01, 0b10, 0b00, 0b11];
    BITS[usize::from(ep_type.to_bm_attributes() & 0b11)] << EP_TYPE_SHIFT
}

impl<H: Hardware> UsbBus<H> {
    /// Clock on and the bus allocator for usb-device.
    #[inline(never)]
    pub fn new(peripheral: &'static Peripheral<H>) -> UsbBusAllocator<Self> {
        peripheral.hardware.enable_clock();
        UsbBusAllocator::new(UsbBus {
            peripheral,
            endpoints: [Endpoint::default(); ENDPOINT_COUNT],
            next_free_packet_ram: ENDPOINT_COUNT * 8,
            interfaces: Mutex::new(Cell::new(InterfaceEndpoints::new())),
        })
    }

    fn hw(&self) -> &H {
        &self.peripheral.hardware
    }

    /// The packet buffer of `ep_addr`'s direction, `None` for an endpoint nobody allocated.
    fn buffer(&self, ep_addr: EndpointAddress) -> Option<Buffer> {
        let ep = self.endpoints.get(ep_addr.index())?;
        if ep_addr.is_in() { ep.in_buffer } else { ep.out_buffer }
    }

    fn epr(&self, index: usize) -> u16 {
        self.hw().read_register(endpoint_register(index))
    }

    fn write_epr(&self, index: usize, value: u16) {
        self.hw().write_register(endpoint_register(index), value);
    }

    fn set_status_rx(&self, index: usize, status: EndpointStatus) {
        let epr = self.epr(index);
        self.write_epr(index, epr_set_status_rx(epr, status));
    }

    fn set_status_tx(&self, index: usize, status: EndpointStatus) {
        let epr = self.epr(index);
        self.write_epr(index, epr_set_status_tx(epr, status));
    }

    /// The OUT buffer of the endpoint holds a packet, latched or not yet seen by the interrupt
    /// entry.
    fn packet_unread(&self, index: usize, latches: &Latches) -> bool {
        let latched = u32::from(latches.out_received) & (1 << index) != 0;
        let status_packet = index == 0 && latches.ep0_zlp_rearmed;
        self.epr(index) & EP_TRANSFER_RX != 0 || latched && !status_packet
    }

    /// `read` of one endpoint. A latched packet belongs to the main loop until the endpoint is
    /// armed again; only on EP0 a SETUP may overwrite it, so the caller holds interrupts off there.
    fn read_packet(&self, index: usize, buffer: Buffer, buf: &mut [u8]) -> Result<usize> {
        let bit = 1u8 << index;
        let status_packet = self.peripheral.update(|latches| {
            if latches.out_received & bit == 0 {
                return Err(UsbError::WouldBlock);
            }
            // status ZLP, acknowledged and re-armed by the interrupt entry (COUNT0_RX may already
            // belong to a newer packet)
            let status_packet = index == 0 && latches.ep0_zlp_rearmed;
            if status_packet {
                latches.ep0_zlp_rearmed = false;
                latches.out_received &= !bit;
            }
            Ok(status_packet)
        })?;
        if status_packet {
            return Ok(0);
        }
        // length first: on overflow nothing is consumed (latch kept, endpoint not re-armed)
        let count =
            usize::from(self.hw().read_packet_ram(descriptor_count_rx(index)) & COUNT_RX_RECEIVED);
        if count > buf.len() {
            return Err(UsbError::BufferOverflow);
        }
        self.copy_from_packet_ram(buffer.address, &mut buf[..count]);
        let mut setup = false;
        let result = self.peripheral.update(|latches| {
            // before the endpoint is armed: the next packet sets the latch again
            latches.out_received &= !bit;
            if index == 0 {
                setup = latches.setup_received;
                latches.setup_received = false;
            }
            let epr = self.epr(index);
            if epr & EP_TRANSFER_RX != 0 {
                // a SETUP got stored during the copy (it is accepted while STAT_RX is NAK), of a
                // SETUP or of a control data packet: this copy may be torn; the interrupt entry
                // latches the SETUP once the critical section ends
                return Err(UsbError::WouldBlock);
            }
            // a halt set since the packet came in stays: its end arms the endpoint
            if status_rx(epr) == EndpointStatus::Nak {
                self.write_epr(index, epr_set_status_rx(epr, EndpointStatus::Valid));
            }
            Ok(count)
        });
        if setup && matches!(result, Ok(8)) {
            self.update_interfaces(|interfaces| interfaces.setup_received(&buf[..8]));
            self.restart_endpoints_for_request(&buf[..8]);
        }
        result
    }

    fn update_interfaces<R>(&self, change: impl FnOnce(&mut InterfaceEndpoints) -> R) -> R {
        critical_section::with(|cs| {
            let cell = self.interfaces.borrow(cs);
            let mut interfaces = cell.get();
            let result = change(&mut interfaces);
            cell.set(interfaces);
            result
        })
    }

    /// USB 2.0 9.4.5 / 9.1.1.5 restarts (usb-device does none) at the SETUP read, before any class
    /// sees the request: `02 01 00 00 ep ..` CLEAR_FEATURE(ENDPOINT_HALT) = DATA0 for that
    /// direction of endpoint 1..; `00 09 ..` SET_CONFIGURATION = DATA0 and no halt for all but
    /// endpoint 0; `01 0b 00 00 if 00 ..` SET_INTERFACE = DATA0 and no halt for the endpoints of
    /// that interface (usb-device refuses every alternate setting but 0, so another one restarts
    /// nothing). The end of a halt keeps an unread OUT packet, as in `set_stalled`. CLEAR_FEATURE
    /// leaves the halt to usb-device. Not in `set_stalled` (storage unstalls after every command
    /// status).
    fn restart_endpoints_for_request(&self, setup: &[u8]) {
        match *setup {
            [0x02, 0x01, 0, 0, a, ..] if a & 0x0f != 0 => {
                let ep = usize::from(a & 0x0f);
                let toggles = if a & 0x80 != 0 { EP_TOGGLE_TX } else { EP_TOGGLE_RX };
                self.peripheral.reset_data_toggles(ep..ep + 1, toggles);
            }
            [0x00, 0x09, ..] => {
                for index in 1..ENDPOINT_COUNT {
                    self.restart_endpoint(index, EP_TOGGLE_RX | EP_TOGGLE_TX);
                }
            }
            [0x01, 0x0b, 0, 0, interface, 0, ..] => {
                let toggles = self.update_interfaces(|interfaces| interfaces.toggles(interface));
                for (index, toggles) in toggles.into_iter().enumerate().skip(1) {
                    self.restart_endpoint(index, toggles);
                }
            }
            _ => {}
        }
    }

    /// DATA0 and no halt for the directions of endpoint `index` named by `toggles`.
    fn restart_endpoint(&self, index: usize, toggles: u16) {
        self.peripheral.reset_data_toggles(index..index + 1, toggles);
        for (toggle, direction) in
            [(EP_TOGGLE_RX, UsbDirection::Out), (EP_TOGGLE_TX, UsbDirection::In)]
        {
            if toggles & toggle != 0 {
                self.set_stalled(EndpointAddress::from_parts(index, direction), false);
            }
        }
    }

    fn allocate_buffer(&mut self, size: usize) -> Result<Buffer> {
        let address = self.next_free_packet_ram;
        if address + size > PACKET_RAM_SIZE {
            return Err(UsbError::EndpointMemoryOverflow);
        }
        self.next_free_packet_ram += size;
        Ok(Buffer { address, capacity: size })
    }

    /// Copy `buf.len()` bytes out of packet RAM at `address`.
    fn copy_from_packet_ram(&self, address: usize, buf: &mut [u8]) {
        for (i, pair) in buf.chunks_mut(2).enumerate() {
            let word = self.hw().read_packet_ram(address + 2 * i).to_le_bytes();
            pair.copy_from_slice(&word[..pair.len()]);
        }
    }

    fn copy_to_packet_ram(&self, address: usize, buf: &[u8]) {
        for (i, pair) in buf.chunks(2).enumerate() {
            let mut word = [0u8; 2];
            word[..pair.len()].copy_from_slice(pair);
            self.hw().write_packet_ram(address + 2 * i, u16::from_le_bytes(word));
        }
    }

    /// Endpoint register to its type and address, CTR flags cleared, OUT valid / IN NAK (or
    /// disabled without a buffer).
    fn configure_endpoint(&self, index: usize) {
        let ep = &self.endpoints[index];
        let Some(ep_type) = ep.ep_type else { return };
        // CTR flags written 0 (cleared), toggle fields 0 (unchanged), EP_KIND 0
        self.write_epr(index, type_bits(ep_type) | index as u16);
        self.set_status_rx(
            index,
            if ep.out_buffer.is_some() { EndpointStatus::Valid } else { EndpointStatus::Disabled },
        );
        self.set_status_tx(
            index,
            if ep.in_buffer.is_some() { EndpointStatus::Nak } else { EndpointStatus::Disabled },
        );
    }
}

impl<H: Hardware> usb_device::bus::UsbBus for UsbBus<H> {
    fn alloc_ep(
        &mut self,
        ep_dir: UsbDirection,
        ep_addr: Option<EndpointAddress>,
        ep_type: EndpointType,
        max_packet_size: u16,
        _interval: u8,
    ) -> Result<EndpointAddress> {
        for index in ep_addr.map(|a| a.index()..a.index() + 1).unwrap_or(1..ENDPOINT_COUNT) {
            if index >= ENDPOINT_COUNT {
                break;
            }
            // an endpoint number carries one type for both directions; it is claimed only when a
            // buffer is allocated, so a failed allocation leaves the number free
            if self.endpoints[index].ep_type.is_some_and(|t| t != ep_type) {
                continue;
            }
            match ep_dir {
                UsbDirection::Out if self.endpoints[index].out_buffer.is_none() => {
                    let (size, size_bits) = rx_buffer_size(usize::from(max_packet_size))?;
                    let buffer = self.allocate_buffer(size)?;
                    self.endpoints[index].ep_type = Some(ep_type);
                    self.endpoints[index].out_buffer = Some(buffer);
                    self.hw().write_packet_ram(descriptor_address_rx(index), buffer.address as u16);
                    self.hw().write_packet_ram(descriptor_count_rx(index), size_bits);
                    return Ok(EndpointAddress::from_parts(index, ep_dir));
                }
                UsbDirection::In if self.endpoints[index].in_buffer.is_none() => {
                    let buffer =
                        self.allocate_buffer((usize::from(max_packet_size) + 1) & !0x01)?;
                    self.endpoints[index].ep_type = Some(ep_type);
                    self.endpoints[index].in_buffer = Some(buffer);
                    self.hw().write_packet_ram(descriptor_address_tx(index), buffer.address as u16);
                    self.hw().write_packet_ram(descriptor_count_tx(index), 0);
                    return Ok(EndpointAddress::from_parts(index, ep_dir));
                }
                _ => {}
            }
        }
        Err(match ep_addr {
            Some(_) => UsbError::InvalidEndpoint,
            None => UsbError::EndpointOverflow,
        })
    }

    fn enable(&mut self) {
        critical_section::with(|_| {
            let hw = self.hw();
            hw.write_register(CONTROL, hw.read_register(CONTROL) & !CONTROL_POWER_DOWN);
            hw.startup_delay();
            hw.write_register(BUFFER_TABLE, 0);
            let control = (hw.read_register(CONTROL) & !CONTROL_FORCE_RESET)
                | CONTROL_RESET_ENABLE
                | CONTROL_SUSPEND_ENABLE
                | CONTROL_WAKEUP_ENABLE
                | CONTROL_TRANSFER_ENABLE;
            hw.write_register(CONTROL, control);
            hw.write_register(INTERRUPT_FLAGS, 0);
        });
    }

    fn reset(&self) {
        self.peripheral.update(|latches| {
            let hw = self.hw();
            hw.write_register(INTERRUPT_FLAGS, 0);
            hw.write_register(DEVICE_ADDRESS, DEVICE_ENABLE);
            // packets latched before the bus reset are void
            latches.out_received = 0;
            latches.in_complete = 0;
            latches.withdrawn = 0;
            latches.setup_received = false;
            latches.ep0_zlp_rearmed = false;
            for index in 0..ENDPOINT_COUNT {
                self.configure_endpoint(index);
            }
        });
    }

    fn set_device_address(&self, addr: u8) {
        critical_section::with(|_| {
            let hw = self.hw();
            let daddr = hw.read_register(DEVICE_ADDRESS) & !DEVICE_ADDRESS_MASK;
            hw.write_register(DEVICE_ADDRESS, daddr | (u16::from(addr) & DEVICE_ADDRESS_MASK));
        });
    }

    /// Events from the interrupt entry's latches only (no register access): bus events first,
    /// suspend last (a latched suspend is the newest of them, see `Peripheral::on_interrupt`), then
    /// endpoint data. OUT/SETUP bits stay set until `read()` consumes the packet (as CTR_RX did in
    /// stm32-usbd); IN-complete bits are reported once.
    fn poll(&self) -> PollResult {
        self.peripheral.update(|latches| {
            for (event, result) in [
                (&mut latches.wakeup, PollResult::Resume),
                (&mut latches.reset, PollResult::Reset),
                (&mut latches.suspend, PollResult::Suspend),
            ] {
                if core::mem::take(event) {
                    return result;
                }
            }
            let ep_in_complete = u16::from(core::mem::take(&mut latches.in_complete));
            let ep_out = u16::from(latches.out_received);
            let ep_setup = u16::from(latches.setup_received); // EP0 = bit 0
            if ep_out | ep_in_complete == 0 {
                PollResult::None
            } else {
                PollResult::Data { ep_out, ep_in_complete, ep_setup }
            }
        })
    }

    /// On an endpoint of `Peripheral::withdraw_on_out` nothing is loaded behind an OUT packet that
    /// is still unread: it is older than what that packet asks for.
    fn write(&self, ep_addr: EndpointAddress, buf: &[u8]) -> Result<usize> {
        let index = ep_addr.index();
        let Some(buffer) = self.buffer(ep_addr) else {
            return Err(UsbError::InvalidEndpoint);
        };
        if buf.len() > buffer.capacity {
            return Err(UsbError::BufferOverflow);
        }
        match status_tx(self.epr(index)) {
            EndpointStatus::Nak => {}
            // EP0: usb-device halts it to refuse a request and writes again only for the next
            // SETUP, which ends that halt (USB 2.0 8.5.3.4)
            EndpointStatus::Stall if index == 0 => {}
            _ => return Err(UsbError::WouldBlock),
        }
        // Interrupts stay on for the copy: the interrupt entry touches no IN buffer. It changes
        // STAT_TX of an endpoint of `withdraw_on_out`, so that is set with interrupts off.
        self.copy_to_packet_ram(buffer.address, buf);
        self.hw().write_packet_ram(descriptor_count_tx(index), buf.len() as u16);
        let loaded = self.peripheral.update(|latches| {
            let withdraws = self.peripheral.withdraws_on_out(1 << index);
            let loaded = !(withdraws && self.packet_unread(index, latches));
            if loaded {
                self.set_status_tx(index, EndpointStatus::Valid);
            }
            loaded
        });
        if !loaded {
            return Err(UsbError::WouldBlock);
        }
        if index == 0 {
            self.update_interfaces(|interfaces| interfaces.control_packet_loaded(buf));
        }
        Ok(buf.len())
    }

    fn read(&self, ep_addr: EndpointAddress, buf: &mut [u8]) -> Result<usize> {
        let index = ep_addr.index();
        let Some(buffer) = self.buffer(ep_addr) else {
            return Err(UsbError::InvalidEndpoint);
        };
        if index == 0 {
            critical_section::with(|_| self.read_packet(index, buffer, buf))
        } else {
            self.read_packet(index, buffer, buf)
        }
    }

    /// A halt request for an endpoint number or direction without a buffer (the host chooses the
    /// number) changes no register.
    fn set_stalled(&self, ep_addr: EndpointAddress, stalled: bool) {
        self.peripheral.update(|latches| {
            if self.buffer(ep_addr).is_none() || self.is_stalled(ep_addr) == stalled {
                return;
            }
            let index = ep_addr.index();
            match (stalled, ep_addr.direction()) {
                (true, UsbDirection::In) => self.set_status_tx(index, EndpointStatus::Stall),
                (true, UsbDirection::Out) => self.set_status_rx(index, EndpointStatus::Stall),
                (false, UsbDirection::In) => self.set_status_tx(index, EndpointStatus::Nak),
                // an unread packet keeps its buffer: `read` arms the endpoint
                (false, UsbDirection::Out) if self.packet_unread(index, latches) => {
                    self.set_status_rx(index, EndpointStatus::Nak);
                }
                (false, UsbDirection::Out) => self.set_status_rx(index, EndpointStatus::Valid),
            }
        });
    }

    fn is_stalled(&self, ep_addr: EndpointAddress) -> bool {
        if self.buffer(ep_addr).is_none() {
            return false;
        }
        let epr = self.epr(ep_addr.index());
        let status = match ep_addr.direction() {
            UsbDirection::In => status_tx(epr),
            UsbDirection::Out => status_rx(epr),
        };
        status == EndpointStatus::Stall
    }

    /// usb-device calls this after the bus SUSPEND event: FSUSP stops the peripheral clock until a
    /// wake-up (`on_interrupt` clears FSUSP on WAKEUP, `resume` on a remote wake-up).
    fn suspend(&self) {
        critical_section::with(|_| {
            let hw = self.hw();
            hw.write_register(CONTROL, hw.read_register(CONTROL) | CONTROL_FORCE_SUSPEND);
        });
    }

    fn resume(&self) {
        critical_section::with(|_| {
            let hw = self.hw();
            hw.write_register(
                CONTROL,
                hw.read_register(CONTROL) & !(CONTROL_FORCE_SUSPEND | CONTROL_LOW_POWER),
            );
        });
    }
}
