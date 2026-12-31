//! Host-side model of the GD32F303 USBD (STM32F103 USBFS register semantics) and of a host driving
//! it, for the usbd crate's tests. Models only what the driver uses: endpoint registers (CTR
//! write-0-to-clear, DTOG/STAT toggle on a written 1, SETUP read-only), CNTR, ISTR (flags
//! write-0-to-clear, CTR derived from the endpoint CTR bits), DADDR, BTABLE = 0 and the 512 B
//! packet RAM. Data toggles on endpoints 1-7 (a mismatch is ACKed and the packet dropped as a
//! repeat, `Handshake::Discarded`; USB 2.0 8.5.2 / 8.6.4); EP0 is not checked. No address filter,
//! no timing below one host transaction. What the chip does with a SETUP that arrives while EP0 is
//! not ready: `SetupWhileRxPending` and `SetupBlockedWhen` below, `README.md` of the crate.

#![allow(dead_code)]

pub mod fw;

use std::sync::Mutex;

use usbd::registers::*;
use usbd::{Hardware, Peripheral, RegisterModel};

/// What the chip does with an EP0 SETUP that arrives while EP0 is not ready for it. `Discard` = no
/// handshake and not stored (the host retries it); `AcceptUnflagged` = ACKed and stored (COUNT0_RX
/// = 8, buffer = the SETUP, STAT_RX goes to NAK) but CTR_RX and SETUP keep their values; `AckDrop`
/// = ACKed and dropped, nothing changes. The chip behaves as `AcceptUnflagged`, seen with CTR_RX
/// set and STAT_RX NAK (status ZLP received, not yet read); the other two stay as guards.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupWhileRxPending {
    Discard,
    AcceptUnflagged,
    AckDrop,
}

pub const ALL_MODELS: [SetupWhileRxPending; 3] = [
    SetupWhileRxPending::Discard,
    SetupWhileRxPending::AcceptUnflagged,
    SetupWhileRxPending::AckDrop,
];

/// EP0 state in which a SETUP gets the `SetupWhileRxPending` treatment. The tests run both.
/// HYPOTHESIS: CTR_RX set alone is the trigger and STAT_RX NAK alone is not; a capture of a SETUP
/// that arrives with CTR_RX clear and STAT_RX NAK and is stored without its SETUP flag would show
/// it wrong (in the driver's normal flow such a SETUP is flagged once EP0 is re-armed, so the NAK
/// trigger is not excluded).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SetupBlockedWhen {
    /// CTR_RX set (an OUT packet not yet cleared)
    RxPending,
    /// CTR_RX set, or STAT_RX NAK (EP0 not re-armed)
    RxPendingOrNak,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Variant {
    pub setup: SetupWhileRxPending,
    pub blocked_when: SetupBlockedWhen,
}

pub fn all_variants() -> Vec<Variant> {
    let mut v = Vec::new();
    for blocked_when in [SetupBlockedWhen::RxPending, SetupBlockedWhen::RxPendingOrNak] {
        for setup in ALL_MODELS {
            v.push(Variant { setup, blocked_when });
        }
    }
    v
}

/// What the host sees for one transaction.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Handshake {
    Ack,
    Nak,
    Stall,
    /// ACKed but dropped as a repeat: the DATA PID did not match the receiver's toggle (OUT: the
    /// device dropped the packet and kept its toggle; IN: the host dropped it, the device toggled
    /// on the ACK)
    Discarded,
    /// no handshake (endpoint disabled, device not enabled, or a discarded SETUP)
    None,
    Data(Vec<u8>),
}

struct State {
    /// registers by offset / 4 (0x00..=0x50)
    registers: [u16; 21],
    packet_ram: [u16; 256],
    /// the host's DATA PID for the next packet (OUT) / expected from the device (IN), false =
    /// DATA0, by endpoint
    host_out_data1: [bool; ENDPOINT_COUNT],
    host_in_data1: [bool; ENDPOINT_COUNT],
    resets_answered: u32,
}

/// What happens in the middle of a copy; the host may drive the model from it.
type DuringCopy = Box<dyn FnOnce(&UsbdModel) + Send>;

pub struct UsbdModel {
    state: Mutex<State>,
    variant: Variant,
    during_copy: Mutex<Option<DuringCopy>>,
    before_register_write: Mutex<Option<DuringCopy>>,
    /// An OUT packet the host repeats while the endpoint answers NAK.
    repeated_out: Mutex<Option<(usize, Vec<u8>)>>,
}

const fn reg(offset: usize) -> usize {
    offset / 4
}

const TOGGLE_FIELDS: u16 = EP_TOGGLE_RX | EP_STATUS_RX | EP_TOGGLE_TX | EP_STATUS_TX;
const INTERRUPT_FLAG_BITS: u16 = 0x7F00;

impl State {
    fn epr(&self, ep: usize) -> u16 {
        self.registers[reg(endpoint_register(ep))]
    }

    fn set_epr(&mut self, ep: usize, value: u16) {
        self.registers[reg(endpoint_register(ep))] = value;
    }

    fn any_transfer_flag(&self) -> bool {
        (0..ENDPOINT_COUNT).any(|ep| self.epr(ep) & (EP_TRANSFER_RX | EP_TRANSFER_TX) != 0)
    }

    fn ram(&self, address: usize) -> u16 {
        self.packet_ram[address / 2]
    }

    fn set_ram(&mut self, address: usize, value: u16) {
        self.packet_ram[address / 2] = value;
    }

    fn device_enabled(&self) -> bool {
        self.registers[reg(DEVICE_ADDRESS)] & DEVICE_ENABLE != 0
    }

    fn store_rx(&mut self, ep: usize, data: &[u8]) {
        let address = usize::from(self.ram(descriptor_address_rx(ep)));
        for (i, pair) in data.chunks(2).enumerate() {
            let mut word = [0u8; 2];
            word[..pair.len()].copy_from_slice(pair);
            self.set_ram(address + 2 * i, u16::from_le_bytes(word));
        }
        let count = self.ram(descriptor_count_rx(ep));
        self.set_ram(descriptor_count_rx(ep), (count & !COUNT_RX_RECEIVED) | data.len() as u16);
    }

    fn set_status_rx(&mut self, ep: usize, status: EndpointStatus) {
        let epr = self.epr(ep);
        self.set_epr(ep, (epr & !EP_STATUS_RX) | ((status as u16) << EP_STATUS_RX_SHIFT));
    }

    fn set_status_tx(&mut self, ep: usize, status: EndpointStatus) {
        let epr = self.epr(ep);
        self.set_epr(ep, (epr & !EP_STATUS_TX) | ((status as u16) << EP_STATUS_TX_SHIFT));
    }
}

impl UsbdModel {
    pub fn new(variant: Variant) -> Self {
        UsbdModel {
            state: Mutex::new(State {
                registers: [0; 21],
                packet_ram: [0; 256],
                host_out_data1: [false; ENDPOINT_COUNT],
                host_in_data1: [false; ENDPOINT_COUNT],
                resets_answered: 0,
            }),
            variant,
            during_copy: Mutex::new(None),
            before_register_write: Mutex::new(None),
            repeated_out: Mutex::new(None),
        }
    }

    /// The USBD interrupt line (ISR request): an enabled ISTR flag, or CTR with CTRM.
    pub fn interrupt_requested(&self) -> bool {
        let s = self.state.lock().unwrap();
        let control = s.registers[reg(CONTROL)];
        let flags = s.registers[reg(INTERRUPT_FLAGS)];
        let events = flags & control & (FLAG_RESET | FLAG_SUSPEND | FLAG_WAKEUP);
        events != 0 || (control & CONTROL_TRANSFER_ENABLE != 0 && s.any_transfer_flag())
    }

    pub fn endpoint_register(&self, ep: usize) -> u16 {
        self.state.lock().unwrap().epr(ep)
    }

    pub fn count_rx(&self, ep: usize) -> u16 {
        let s = self.state.lock().unwrap();
        s.ram(descriptor_count_rx(ep)) & COUNT_RX_RECEIVED
    }

    /// Bus reset: every endpoint register cleared (no endpoint answers), DADDR = 0, ISTR RESET set.
    pub fn host_bus_reset(&self) {
        let mut s = self.state.lock().unwrap();
        for ep in 0..ENDPOINT_COUNT {
            s.set_epr(ep, 0);
        }
        s.registers[reg(DEVICE_ADDRESS)] = 0;
        s.registers[reg(INTERRUPT_FLAGS)] |= FLAG_RESET;
        s.host_out_data1 = [false; ENDPOINT_COUNT];
        s.host_in_data1 = [false; ENDPOINT_COUNT];
    }

    /// Bus resets the driver has answered (DADDR = enabled, address 0 written).
    pub fn resets_answered(&self) -> u32 {
        self.state.lock().unwrap().resets_answered
    }

    /// The host stops the bus (3 ms without a frame): ISTR SUSP set, the endpoint registers and
    /// toggles stay.
    pub fn host_suspend(&self) {
        self.state.lock().unwrap().registers[reg(INTERRUPT_FLAGS)] |= FLAG_SUSPEND;
    }

    /// The host drives resume on a suspended bus: ISTR WKUP set, the endpoint registers and toggles
    /// stay.
    pub fn host_resume(&self) {
        self.state.lock().unwrap().registers[reg(INTERRUPT_FLAGS)] |= FLAG_WAKEUP;
    }

    /// The host side of CLEAR_FEATURE(ENDPOINT_HALT) (USB 2.0 9.4.5): its toggle for `ep` goes to
    /// DATA0.
    pub fn host_clear_halt(&self, ep: usize, direction_in: bool) {
        let mut s = self.state.lock().unwrap();
        if direction_in {
            s.host_in_data1[ep] = false;
        } else {
            s.host_out_data1[ep] = false;
        }
    }

    /// The host side of SET_CONFIGURATION (USB 2.0 9.1.1.5): every toggle goes to DATA0.
    pub fn host_set_configuration(&self) {
        let mut s = self.state.lock().unwrap();
        s.host_out_data1 = [false; ENDPOINT_COUNT];
        s.host_in_data1 = [false; ENDPOINT_COUNT];
    }

    /// The host side of SET_INTERFACE (USB 2.0 9.1.1.5): the toggles of the interface's endpoints
    /// (number, IN) go to DATA0.
    pub fn host_set_interface(&self, endpoints: &[(usize, bool)]) {
        for &(ep, direction_in) in endpoints {
            self.host_clear_halt(ep, direction_in);
        }
    }

    /// Data toggle bits of an endpoint register: (DTOG_RX, DTOG_TX) = true for DATA1.
    pub fn device_toggles(&self, ep: usize) -> (bool, bool) {
        let epr = self.endpoint_register(ep);
        (epr & EP_TOGGLE_RX != 0, epr & EP_TOGGLE_TX != 0)
    }

    /// SETUP transaction to endpoint `ep` (8 data bytes).
    pub fn host_setup(&self, ep: usize, packet: [u8; 8]) -> Handshake {
        let mut s = self.state.lock().unwrap();
        self.setup_locked(&mut s, ep, packet)
    }

    /// Run `event` once, during the next copy of a data buffer out of or into packet RAM (after its
    /// first half-word).
    pub fn during_next_copy(&self, event: impl FnOnce(&UsbdModel) + Send + 'static) {
        *self.during_copy.lock().unwrap() = Some(Box::new(event));
    }

    /// Run `event` once, just before the next register write takes effect: after the driver read
    /// the register it changes.
    pub fn before_next_register_write(&self, event: impl FnOnce(&UsbdModel) + Send + 'static) {
        *self.before_register_write.lock().unwrap() = Some(Box::new(event));
    }

    fn copy_step(&self, address: usize) {
        if address >= 8 * ENDPOINT_COUNT {
            let event = self.during_copy.lock().unwrap().take();
            if let Some(event) = event {
                event(self);
            }
        }
    }

    /// A SETUP to EP0 the hardware stores while the driver copies a packet.
    pub fn setup_during_next_copy(&self, packet: [u8; 8]) {
        self.during_next_copy(move |model| {
            model.host_setup(0, packet);
        });
    }

    fn setup_locked(&self, s: &mut State, ep: usize, packet: [u8; 8]) -> Handshake {
        if !s.device_enabled() || status_rx(s.epr(ep)) == EndpointStatus::Disabled {
            return Handshake::None;
        }
        let rx_pending = s.epr(ep) & EP_TRANSFER_RX != 0;
        let rx_nak = status_rx(s.epr(ep)) == EndpointStatus::Nak;
        let blocked = match self.variant.blocked_when {
            SetupBlockedWhen::RxPending => rx_pending,
            SetupBlockedWhen::RxPendingOrNak => rx_pending || rx_nak,
        };
        if blocked {
            return match self.variant.setup {
                SetupWhileRxPending::Discard => Handshake::None,
                SetupWhileRxPending::AcceptUnflagged => {
                    s.store_rx(ep, &packet);
                    s.set_status_rx(ep, EndpointStatus::Nak);
                    Handshake::Ack
                }
                SetupWhileRxPending::AckDrop => Handshake::Ack,
            };
        }
        // otherwise a SETUP is accepted whatever STAT_RX says (USB 2.0 8.5.3: a device must accept
        // SETUP)
        s.store_rx(ep, &packet);
        let epr = s.epr(ep);
        s.set_epr(ep, epr | EP_TRANSFER_RX | EP_SETUP);
        s.set_status_rx(ep, EndpointStatus::Nak);
        Handshake::Ack
    }

    /// OUT transaction with `data` (may be empty = ZLP).
    pub fn host_out(&self, ep: usize, data: &[u8]) -> Handshake {
        let mut s = self.state.lock().unwrap();
        if !s.device_enabled() {
            return Handshake::None;
        }
        match status_rx(s.epr(ep)) {
            EndpointStatus::Disabled => Handshake::None,
            EndpointStatus::Stall => Handshake::Stall,
            EndpointStatus::Nak => Handshake::Nak,
            EndpointStatus::Valid => {
                if ep != 0 {
                    let device_data1 = s.epr(ep) & EP_TOGGLE_RX != 0;
                    if device_data1 != s.host_out_data1[ep] {
                        // ACK, nothing stored, DTOG_RX unchanged, still VALID
                        return Handshake::Discarded;
                    }
                    s.host_out_data1[ep] = !device_data1;
                    let epr = s.epr(ep);
                    s.set_epr(ep, epr ^ EP_TOGGLE_RX);
                }
                s.store_rx(ep, data);
                let epr = s.epr(ep);
                s.set_epr(ep, (epr | EP_TRANSFER_RX) & !EP_SETUP);
                s.set_status_rx(ep, EndpointStatus::Nak);
                Handshake::Ack
            }
        }
    }

    /// The host repeats `data` while `ep` answers NAK: it is stored at once when the device arms
    /// the endpoint, before the device's next step.
    pub fn host_out_repeated(&self, ep: usize, data: &[u8]) {
        *self.repeated_out.lock().unwrap() = Some((ep, data.to_vec()));
    }

    /// The register write armed the endpoint of the repeated packet: the packet arrives.
    fn deliver_repeated(&self) {
        let armed = |ep: usize| status_rx(self.endpoint_register(ep)) == EndpointStatus::Valid;
        let packet = self.repeated_out.lock().unwrap().take_if(|(ep, _)| armed(*ep));
        if let Some((ep, data)) = packet {
            self.host_out(ep, &data);
        }
    }

    /// IN transaction: the loaded packet (host ACKs it), or the endpoint's handshake.
    pub fn host_in(&self, ep: usize) -> Handshake {
        let mut s = self.state.lock().unwrap();
        if !s.device_enabled() {
            return Handshake::None;
        }
        match status_tx(s.epr(ep)) {
            EndpointStatus::Disabled => Handshake::None,
            EndpointStatus::Stall => Handshake::Stall,
            EndpointStatus::Nak => Handshake::Nak,
            EndpointStatus::Valid => {
                let address = usize::from(s.ram(descriptor_address_tx(ep)));
                let count = usize::from(s.ram(descriptor_count_tx(ep)) & COUNT_RX_RECEIVED);
                let mut data = Vec::with_capacity(count);
                for i in 0..count {
                    data.push(s.ram(address + (i & !1)).to_le_bytes()[i & 1]);
                }
                let epr = s.epr(ep);
                s.set_epr(ep, epr | EP_TRANSFER_TX);
                s.set_status_tx(ep, EndpointStatus::Nak);
                if ep != 0 {
                    let device_data1 = epr & EP_TOGGLE_TX != 0;
                    let epr = s.epr(ep);
                    // the host's ACK toggles it, whether the host kept the data or not
                    s.set_epr(ep, epr ^ EP_TOGGLE_TX);
                    if device_data1 != s.host_in_data1[ep] {
                        return Handshake::Discarded;
                    }
                    s.host_in_data1[ep] = !device_data1;
                }
                Handshake::Data(data)
            }
        }
    }
}

impl Hardware for UsbdModel {
    fn read_register(&self, offset: usize) -> u16 {
        let s = self.state.lock().unwrap();
        let value = s.registers[reg(offset)];
        if offset == INTERRUPT_FLAGS {
            // CTR and EP_ID (lowest endpoint number with a CTR flag; no isochronous /
            // double-buffered priority)
            let flagged =
                (0..ENDPOINT_COUNT).find(|&ep| s.epr(ep) & (EP_TRANSFER_RX | EP_TRANSFER_TX) != 0);
            let transfer = match flagged {
                Some(ep) => FLAG_TRANSFER | ep as u16,
                None => 0,
            };
            (value & !(FLAG_TRANSFER | FLAG_ENDPOINT_ID)) | transfer
        } else {
            value
        }
    }

    fn write_register(&self, offset: usize, value: u16) {
        let event = self.before_register_write.lock().unwrap().take();
        if let Some(event) = event {
            event(self);
        }
        let mut s = self.state.lock().unwrap();
        let old = s.registers[reg(offset)];
        s.resets_answered += u32::from(offset == DEVICE_ADDRESS && value == DEVICE_ENABLE);
        s.registers[reg(offset)] = if offset < endpoint_register(ENDPOINT_COUNT) {
            let transfer_flags = old & value & (EP_TRANSFER_RX | EP_TRANSFER_TX);
            let toggled = (old ^ value) & TOGGLE_FIELDS;
            transfer_flags | toggled | (value & EP_TYPE_KIND_ADDRESS) | (old & EP_SETUP)
        } else if offset == INTERRUPT_FLAGS {
            old & value & INTERRUPT_FLAG_BITS
        } else {
            value
        };
        drop(s);
        self.deliver_repeated();
    }

    fn read_packet_ram(&self, address: usize) -> u16 {
        let value = self.state.lock().unwrap().ram(address);
        self.copy_step(address);
        value
    }

    fn write_packet_ram(&self, address: usize, value: u16) {
        self.state.lock().unwrap().set_ram(address, value);
        self.copy_step(address);
    }

    fn enable_clock(&self) {}

    fn startup_delay(&self) {}
}

impl RegisterModel for UsbdModel {}

/// A peripheral that lives for the whole test (the fw keeps it in a static).
pub fn leaked_peripheral(variant: Variant) -> &'static Peripheral<UsbdModel> {
    Box::leak(Box::new(Peripheral::new(UsbdModel::new(variant))))
}
