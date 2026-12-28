//! The endpoints of each interface, as the host knows them: read from the configuration descriptor
//! while its packets go out on endpoint 0. usb-device tells the bus no interface numbers, and the
//! host reads the whole descriptor before it selects a configuration or an interface.

use crate::registers::{ENDPOINT_COUNT, EP_TOGGLE_RX, EP_TOGGLE_TX};

/// Interfaces with a number from here on are not followed: SET_INTERFACE leaves their toggles.
const INTERFACE_COUNT: usize = 8;

const DESCRIPTOR_INTERFACE: u8 = 4;
const DESCRIPTOR_ENDPOINT: u8 = 5;

/// Endpoint numbers by direction: bit n = endpoint n.
#[derive(Clone, Copy, Default)]
struct EndpointSet {
    out: u8,
    in_: u8,
}

/// Position in a configuration descriptor that is on its way to the host.
#[derive(Clone, Copy, Default)]
struct Reader {
    /// Offset of the next byte in the descriptor it belongs to.
    offset: u8,
    length: u8,
    kind: u8,
    /// The interface whose descriptors follow.
    interface: Option<u8>,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct InterfaceEndpoints {
    sets: [EndpointSet; INTERFACE_COUNT],
    reader: Option<Reader>,
}

impl InterfaceEndpoints {
    pub(crate) const fn new() -> Self {
        InterfaceEndpoints { sets: [EndpointSet { out: 0, in_: 0 }; INTERFACE_COUNT], reader: None }
    }

    /// A control request begins. Only the answer of GET_DESCRIPTOR(CONFIGURATION) is read. What is
    /// known stays: the descriptor is constant, and a host may read only its first bytes again.
    pub(crate) fn setup_received(&mut self, setup: &[u8]) {
        self.reader = matches!(setup, [0x80, 0x06, _, 0x02, ..]).then(Reader::default);
    }

    /// The device loaded `packet` into endpoint 0 for the host.
    pub(crate) fn control_packet_loaded(&mut self, packet: &[u8]) {
        let Some(mut reader) = self.reader else { return };
        for &byte in packet {
            match (reader.offset, reader.kind) {
                (0, _) => reader.length = byte,
                (1, _) => reader.kind = byte,
                // bInterfaceNumber
                (2, DESCRIPTOR_INTERFACE) => reader.interface = Some(byte),
                // bEndpointAddress
                (2, DESCRIPTOR_ENDPOINT) => self.add(reader.interface, byte),
                _ => {}
            }
            reader.offset += 1;
            if reader.offset >= reader.length {
                reader.offset = 0;
            }
        }
        self.reader = Some(reader);
    }

    fn add(&mut self, interface: Option<u8>, address: u8) {
        let index = address & 0x0f;
        let set = interface.and_then(|number| self.sets.get_mut(usize::from(number)));
        if let Some(set) = set.filter(|_| usize::from(index) < ENDPOINT_COUNT) {
            let direction = if address & 0x80 != 0 { &mut set.in_ } else { &mut set.out };
            *direction |= 1 << index;
        }
    }

    /// The toggle bits (`EP_TOGGLE_RX`, `EP_TOGGLE_TX`) of each endpoint number of `interface`.
    pub(crate) fn toggles(&self, interface: u8) -> [u16; ENDPOINT_COUNT] {
        let set = self.sets.get(usize::from(interface)).copied().unwrap_or_default();
        core::array::from_fn(|index| {
            let rx = if set.out >> index & 1 != 0 { EP_TOGGLE_RX } else { 0 };
            let tx = if set.in_ >> index & 1 != 0 { EP_TOGGLE_TX } else { 0 };
            rx | tx
        })
    }
}
