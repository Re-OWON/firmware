//! The data-toggle resets of USB 2.0 9.1.1.5 and 9.4.5 that the usb-device core does not do, as a class without
//! endpoints: CLEAR_FEATURE(ENDPOINT_HALT) puts the endpoint back to DATA0, and SET_CONFIGURATION puts every endpoint
//! of the configuration back to DATA0 (a host may set the same configuration again without a bus reset).
//! It sits first in the class list, in the application and in the rescue alike.
//!
//! Why a class and not `UsbBus::set_stalled`: the storage class unstalls both of its endpoints after every command
//! status (usbd-storage bbb.rs `set_status`), and usb-device unstalls EP0 after every SETUP, where the toggle must stay
//! DATA1. A reset there would clear the toggles between commands. The control request is the one event that carries it.
//! The class never accepts or rejects a request: the standard handling of usb-device acknowledges it.

use usb_device::class::{ControlOut, UsbClass};
use usb_device::control::{Recipient, Request, RequestType};

use crate::registers::{ENDPOINT_COUNT, EP_TOGGLE_RX, EP_TOGGLE_TX};
use crate::{Hardware, Peripheral};

pub struct ToggleReset<'a, H> {
    peripheral: &'a Peripheral<H>,
}

impl<'a, H: Hardware> ToggleReset<'a, H> {
    pub const fn new(peripheral: &'a Peripheral<H>) -> Self {
        ToggleReset { peripheral }
    }
}

impl<B: usb_device::bus::UsbBus, H: Hardware> UsbClass<B> for ToggleReset<'_, H> {
    fn control_out(&mut self, xfer: ControlOut<B>) {
        let req = xfer.request();
        if req.request_type != RequestType::Standard {
            return;
        }
        if req.recipient == Recipient::Endpoint && req.request == Request::CLEAR_FEATURE && req.value == Request::FEATURE_ENDPOINT_HALT {
            // endpoint 0 keeps its toggle (its stages set it); only the endpoints of the classes
            let index = usize::from(req.index & 0x0f);
            if (1..ENDPOINT_COUNT).contains(&index) {
                let toggle = if req.index & 0x80 != 0 { EP_TOGGLE_TX } else { EP_TOGGLE_RX };
                self.peripheral.reset_data_toggles(index..index + 1, toggle);
            }
        } else if req.recipient == Recipient::Device && req.request == Request::SET_CONFIGURATION {
            self.peripheral.reset_data_toggles(1..ENDPOINT_COUNT, EP_TOGGLE_RX | EP_TOGGLE_TX);
        }
    }
}
