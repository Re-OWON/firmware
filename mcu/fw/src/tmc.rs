//! USBTMC-USB488 interface of the composite device: the usb-device class around the protocol state
//! machine (mcu/usbtmc) and the SCPI engine (instrument.rs). Interface FE/03/01, Bulk-OUT + Bulk-IN 64 B,
//! Interrupt-IN 2 B (READ_STATUS_BYTE answers). Linux binds it with the usbtmc driver (/dev/usbtmcN), VISA as USB0::...::INSTR.
//!
//! Main loop order per pass: `device.poll(..)`, then `service(scpi, instrument)`: Bulk-OUT is read only while the
//! state machine can take a packet (else the endpoint NAKs), a complete message executes at once, then the Bulk-IN
//! packet is queued and a READ_STATUS_BYTE of this pass is answered on Interrupt-IN with the status after that message.
//!
//! stm32-usbd `set_stalled(false)` leaves the data toggle as it is, USB 2.0 9.4.5 wants DATA0 after a
//! CLEAR_FEATURE(ENDPOINT_HALT): control_out resets DTOG of the addressed endpoint (any but EP0: usbd-storage stalls its
//! bulk endpoints too; this class is polled first) and leaves the request to usb-device (unstall).

use scpi::{Full, Output, Reply, Run, ScpiSession, Transport};
use usb_device::class_prelude::*;
use usb_device::control::{Recipient, Request, RequestType};
use usbtmc::{OutResult, Sink, Target, Tmc, PACKET};

use crate::instrument::Instrument;

/// Program message input (bytes after the transfer headers).
pub const INPUT_SIZE: usize = 512;
/// Response buffer of one message.
pub const OUTPUT_SIZE: usize = 1024;
pub type State = Tmc<INPUT_SIZE, OUTPUT_SIZE>;

/// Interrupt-IN polling interval (ms, full speed).
const INTERRUPT_INTERVAL_MS: u8 = 1;

pub struct TmcClass<'a, B: UsbBus> {
    interface: InterfaceNumber,
    bulk_out: EndpointOut<'a, B>,
    bulk_in: EndpointIn<'a, B>,
    interrupt_in: EndpointIn<'a, B>,
    state: &'a mut State,
}

/// usbtmc `respond`/`resume` closure result of a session run: Some(true) = the message ended, None = suspended.
fn held_or_ended(run: Option<Run>) -> Option<bool> {
    match run {
        Some(Run::Suspended) => None,
        // None (refused) cannot happen: `service` starts no message while the session is busy
        Some(Run::Complete) | None => Some(true),
    }
}

/// scpi Output into the USBTMC response buffer.
struct ResponseOut<'s, 'a>(&'s mut Sink<'a>);

impl Output for ResponseOut<'_, '_> {
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Full> {
        self.0.write(bytes).map_err(|()| Full)
    }

    fn room(&self) -> usize {
        self.0.room()
    }
}

/// Overflow: the whole reply is dropped (the response leaves only after the message ends), then the empty line.
impl Reply for ResponseOut<'_, '_> {
    fn overflowed(&mut self) {
        self.0.clear();
        let _ = self.0.write(b"\n"); // 1 byte into the emptied buffer: cannot fail
    }
}

impl<'a, B: UsbBus> TmcClass<'a, B> {
    pub fn new(alloc: &'a UsbBusAllocator<B>, state: &'a mut State) -> Self {
        TmcClass {
            interface: alloc.interface(),
            bulk_out: alloc.bulk(PACKET as u16),
            bulk_in: alloc.bulk(PACKET as u16),
            interrupt_in: alloc.interrupt(usbtmc::INTERRUPT_PACKET, INTERRUPT_INTERVAL_MS),
            state,
        }
    }

    /// One main-loop pass (after `device.poll`). `run` executes a complete message on the session (the caller builds
    /// the run's device: scpi_sync facts + the App view). A message starts only while the session is not busy (either
    /// transport's suspended message); a suspended one waits here (request held, Bulk-OUT NAKs) for `resume`, except a
    /// flushed one (`flush`): Bulk-OUT takes the host's requests for its partial response (usbtmc `can_receive`).
    pub fn service(
        &mut self,
        scpi: &mut ScpiSession<Instrument>,
        run: impl FnOnce(&mut ScpiSession<Instrument>, &[u8], &mut dyn Reply) -> Option<Run>,
    ) {
        let mut packet = [0u8; PACKET];
        while self.state.can_receive() {
            let Ok(n) = self.bulk_out.read(&mut packet) else { break };
            if self.state.bulk_out(&packet[..n]) == OutResult::Stall {
                self.bulk_out.stall();
                break;
            }
        }
        // A device clear (INITIATE_CLEAR in this pass's poll): the loop above read every packet that was waiting in
        // Bulk-OUT and the state machine dropped them (sent before the clear); the clear is taken here, before
        // `respond`, so a command sent after it runs on the cleared engine and is not cleared again.
        if self.state.take_cleared() {
            scpi.device_clear(Transport::Usbtmc); // a CDC message's suspension is not this transport's to drop
        }
        if self.state.take_overrun() {
            scpi.push_error(scpi::Error::INPUT_BUFFER_OVERRUN);
        }
        // a response larger than OUTPUT_SIZE is dropped whole: -400 (the session's overflow rule, ResponseOut)
        let interrupted = if scpi.busy() {
            None
        } else {
            self.state.respond(|message, sink| {
                held_or_ended(run(scpi, message, &mut ResponseOut(sink)))
            })
        };
        if interrupted == Some(true) {
            scpi.push_error(scpi::Error::QUERY_INTERRUPTED);
        }
        if let Some(n) = self.state.in_packet(&mut packet) {
            if self.bulk_in.write(&packet[..n]).is_ok() {
                self.state.in_sent();
            }
        }
        if self.state.take_unterminated() {
            scpi.push_error(scpi::Error::QUERY_UNTERMINATED);
        }
        // a READ_STATUS_BYTE of this pass's poll gets the status after this pass's message (A) and
        // leaves in the same pass
        self.state.answer_status_byte(scpi.status_byte(false), scpi.status_byte(true));
        if let Some(notification) = self.state.interrupt_packet() {
            if self.interrupt_in.write(&notification).is_ok() {
                self.state.interrupt_sent();
            }
        }
    }

    /// The suspended message's reply does not fit OUTPUT_SIZE (a `:DECode:DATA?` page): its partial response leaves
    /// now, `drained` = it left (the glue resumes the message then).
    pub fn flush(&mut self) {
        self.state.flush();
    }

    pub fn drained(&self) -> bool {
        self.state.drained()
    }

    /// Continues the suspended message if it is this transport's (`run`: scpi_sync + the read-out outcome, then
    /// `ScpiSession::resume`).
    /// The state machine dropped it meanwhile (device clear, USB reset): the session's suspension is dropped too.
    pub fn resume(&mut self, scpi: &mut ScpiSession<Instrument>, run: impl FnOnce(&mut ScpiSession<Instrument>, &[u8], &mut dyn Reply) -> Run) {
        if scpi.owner() != Some(Transport::Usbtmc) {
            return;
        }
        let alive = self.state.resume(|message, sink| {
            held_or_ended(Some(run(scpi, message, &mut ResponseOut(sink))))
        });
        if !alive {
            scpi.device_clear(Transport::Usbtmc);
        }
    }

    fn target(&self, req: &Request) -> Option<Target> {
        match req.recipient {
            Recipient::Interface if req.index == u8::from(self.interface) as u16 => Some(Target::Interface),
            Recipient::Endpoint if req.index == u8::from(self.bulk_out.address()) as u16 => Some(Target::BulkOut),
            Recipient::Endpoint if req.index == u8::from(self.bulk_in.address()) as u16 => Some(Target::BulkIn),
            _ => None,
        }
    }
}

impl<B: UsbBus> UsbClass<B> for TmcClass<'_, B> {
    fn get_configuration_descriptors(&self, writer: &mut DescriptorWriter) -> usb_device::Result<()> {
        writer.interface(self.interface, usbtmc::CLASS, usbtmc::SUBCLASS, usbtmc::PROTOCOL_USB488)?;
        writer.endpoint(&self.bulk_out)?;
        writer.endpoint(&self.bulk_in)?;
        writer.endpoint(&self.interrupt_in)
    }

    fn reset(&mut self) {
        self.state.reset();
    }

    fn control_in(&mut self, xfer: ControlIn<B>) {
        let req = *xfer.request();
        if req.request_type != RequestType::Class {
            return;
        }
        let Some(target) = self.target(&req) else { return };
        let mut buf = [0u8; 24];
        // a Bulk-IN packet waiting in the FIFO now (the endpoint register, not an IN-complete flag: usb-device
        // handles this SETUP before the IN-complete of the same poll, B)
        let in_fifo_loaded = crate::usb::USBD.in_packet_waiting(self.bulk_in.address());
        let _ = match self.state.control_in(req.request, req.value, target, in_fifo_loaded, &mut buf) {
            Some(n) => xfer.accept_with(&buf[..n.min(req.length as usize)]),
            None => xfer.reject(),
        };
    }

    fn control_out(&mut self, xfer: ControlOut<B>) {
        let req = *xfer.request();
        if req.request_type == RequestType::Standard
            && req.recipient == Recipient::Endpoint
            && req.request == Request::CLEAR_FEATURE
            && req.value == Request::FEATURE_ENDPOINT_HALT
            && (1..usbd::registers::ENDPOINT_COUNT as u16).contains(&(req.index & 0x0f))
        {
            crate::usb::USBD.reset_data_toggle(EndpointAddress::from((req.index & 0x8f) as u8));
        }
        // not accepted: usb-device's standard handling unstalls the endpoint and acknowledges
    }
}
