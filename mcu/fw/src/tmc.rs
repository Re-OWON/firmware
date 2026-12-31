//! USBTMC interface (USB488 subclass) of the composite device: the usb-device class around the
//! protocol state machine (`mcu/usbtmc`) and the SCPI engine (`instrument.rs`). Interface FE/03/01,
//! Bulk-OUT + Bulk-IN 64 B, Interrupt-IN 2 B (READ_STATUS_BYTE answers). Linux binds it with the
//! usbtmc driver (/dev/usbtmcN), VISA as USB0::...::INSTR. Per pass: `device.poll(..)`, then
//! `service(scpi, run)`: Bulk-OUT is read only while the state machine can take a packet (else the
//! endpoint NAKs), a complete message executes at once, then the Bulk-IN packet is queued and a
//! READ_STATUS_BYTE of this pass is answered on Interrupt-IN with the status after that message.

use scpi::{Full, Output, Reply, Run, ScpiSession, Transport};
use usb_device::class_prelude::*;
use usb_device::control::{Recipient, Request, RequestType};
use usbtmc::{CONTROL_REPLY_MAX, MessageRun, MessageStart, OutResult, PACKET, Sink, Target, Tmc};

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

/// The state machine's view of a session run.
fn held_or_ended(run: Option<Run>) -> MessageRun {
    match run {
        Some(Run::Suspended) => MessageRun::Suspended,
        // None (refused) cannot happen: `service` starts no message while the session is busy
        Some(Run::Complete) | None => MessageRun::Complete,
    }
}

/// scpi Output into the USBTMC response buffer.
struct ResponseOut<'s, 'a>(&'s mut Sink<'a>);

impl Output for ResponseOut<'_, '_> {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Full> {
        self.0.write(bytes).map_err(|usbtmc::Full| Full)
    }

    fn room(&self) -> usize {
        self.0.room()
    }

    fn written(&mut self) -> &mut [u8] {
        self.0.written()
    }

    fn truncate(&mut self, len: usize) {
        self.0.truncate(len);
    }
}

/// Overflow: the whole reply is dropped (the response leaves only after the message ends), then the
/// empty line.
impl Reply for ResponseOut<'_, '_> {
    fn overflowed(&mut self) {
        self.0.clear();
        let _ = self.0.write(b"\n"); // 1 byte into the emptied buffer: cannot fail
    }
}

impl<'a, B: UsbBus> TmcClass<'a, B> {
    /// Bulk-OUT and Bulk-IN get one endpoint number, which the withdrawal goes by.
    pub fn new(alloc: &'a UsbBusAllocator<B>, state: &'a mut State) -> Self {
        let class = TmcClass {
            interface: alloc.interface(),
            bulk_out: alloc.bulk(PACKET as u16),
            bulk_in: alloc.bulk(PACKET as u16),
            interrupt_in: alloc.interrupt(usbtmc::INTERRUPT_PACKET, INTERRUPT_INTERVAL_MS),
            state,
        };
        crate::usb::USBD.withdraw_on_out(class.bulk_in.address());
        class
    }

    /// One main-loop pass (after `device.poll`). `run` executes a complete message on the session
    /// (the caller builds the run's device: remote_facts facts + the App view). A message starts
    /// only while the session is not busy (either transport's suspended message); a suspended one
    /// waits here (request held, Bulk-OUT NAKs) for `resume`, except a flushed one (`flush`):
    /// Bulk-OUT takes the host's requests for its partial response (usbtmc `can_receive`).
    pub fn service(
        &mut self,
        scpi: &mut ScpiSession<Instrument>,
        run: impl FnOnce(&mut ScpiSession<Instrument>, &[u8], &mut dyn Reply) -> Option<Run>,
    ) {
        if !crate::usb::USBD.in_packet_waiting(self.bulk_in.address()) {
            self.state.packet_collected();
        }
        self.receive();
        // A device clear (INITIATE_CLEAR in this pass's poll): the loop above read every packet
        // that was waiting in Bulk-OUT and the state machine dropped them (sent before the clear);
        // the clear is taken here, before `respond`, so a command sent after it runs on the cleared
        // engine and is not cleared again.
        if self.state.take_cleared() {
            // a CDC message's suspension is not this transport's to drop
            scpi.device_clear(Transport::Usbtmc);
        }
        if self.state.take_overrun() {
            scpi.push_error(scpi::Error::INPUT_BUFFER_OVERRUN);
        }
        // a response larger than OUTPUT_SIZE is dropped whole: -400 (the session's overflow rule,
        // ResponseOut)
        let start = if scpi.busy() {
            MessageStart::Nothing
        } else {
            self.state
                .respond(|message, sink| held_or_ended(run(scpi, message, &mut ResponseOut(sink))))
        };
        if start == MessageStart::DroppedUnread {
            scpi.push_error(scpi::Error::QUERY_INTERRUPTED);
        }
        let mut packet = [0u8; PACKET];
        // the endpoint is asked first: a packet is built only when it can be loaded
        if self.state.in_due() && !crate::usb::USBD.in_packet_waiting(self.bulk_in.address()) {
            if let Some(n) = self.state.in_packet(&mut packet) {
                if self.bulk_in.write(&packet[..n]).is_ok() {
                    self.state.in_sent();
                }
            }
        }
        if self.state.take_unterminated() {
            scpi.push_error(scpi::Error::QUERY_UNTERMINATED);
        }
        // a READ_STATUS_BYTE of this pass's poll gets the status after this pass's message and
        // leaves in the same pass
        self.state.answer_status_byte(|message_available| scpi.status_byte(message_available));
        if let Some(notification) = self.state.interrupt_packet() {
            if self.interrupt_in.write(&notification).is_ok() {
                self.state.interrupt_sent();
            }
        }
    }

    /// The packets waiting in Bulk-OUT go to the state machine; one it refuses halts the endpoint.
    /// A Bulk-IN packet still in the endpoint when one came is one the host has left there: the USB
    /// interrupt has withdrawn it.
    fn receive(&mut self) {
        let mut packet = [0u8; PACKET];
        while self.state.can_receive() {
            let Ok(n) = self.bulk_out.read(&mut packet) else { break };
            if crate::usb::USBD.take_withdrawn(self.bulk_in.address()) {
                self.state.packet_withdrawn();
            }
            if self.state.bulk_out(&packet[..n]) == OutResult::Stall {
                self.bulk_out.stall();
                break;
            }
        }
    }

    /// The suspended message's reply does not fit OUTPUT_SIZE (a `:DECode:DATA?` page): its partial
    /// response leaves now, `drained` = it left (the glue resumes the message then).
    pub fn flush(&mut self) {
        self.state.flush();
    }

    pub fn drained(&self) -> bool {
        self.state.drained()
    }

    /// Continues the suspended message if it is this transport's (`run`: remote_facts + the
    /// read-out outcome, then `ScpiSession::resume`). The state machine dropped it meanwhile
    /// (device clear, USB reset): the session's suspension is dropped too.
    pub fn resume(
        &mut self,
        scpi: &mut ScpiSession<Instrument>,
        run: impl FnOnce(&mut ScpiSession<Instrument>, &[u8], &mut dyn Reply) -> Run,
    ) {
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
            Recipient::Interface if req.index == u16::from(u8::from(self.interface)) => {
                Some(Target::Interface)
            }
            Recipient::Endpoint if req.index == u16::from(u8::from(self.bulk_out.address())) => {
                Some(Target::BulkOut)
            }
            Recipient::Endpoint if req.index == u16::from(u8::from(self.bulk_in.address())) => {
                Some(Target::BulkIn)
            }
            _ => None,
        }
    }
}

impl<B: UsbBus> UsbClass<B> for TmcClass<'_, B> {
    fn get_configuration_descriptors(
        &self,
        writer: &mut DescriptorWriter,
    ) -> usb_device::Result<()> {
        writer.interface(
            self.interface,
            usbtmc::CLASS,
            usbtmc::SUBCLASS,
            usbtmc::PROTOCOL_USB488,
        )?;
        writer.endpoint(&self.bulk_out)?;
        writer.endpoint(&self.bulk_in)?;
        writer.endpoint(&self.interrupt_in)
    }

    fn reset(&mut self) {
        self.state.reset();
    }

    /// `read` arms Bulk-OUT before the state machine refuses its packet: the next packet of a
    /// refused transfer may wait behind the halt. It is taken here, before usb-device ends the
    /// halt; read later it would halt the endpoint again.
    fn control_out(&mut self, xfer: ControlOut<B>) {
        let req = xfer.request();
        if req.request_type == RequestType::Standard
            && req.request == Request::CLEAR_FEATURE
            && req.value == Request::FEATURE_ENDPOINT_HALT
            && self.target(req) == Some(Target::BulkOut)
        {
            self.receive();
        }
    }

    fn control_in(&mut self, xfer: ControlIn<B>) {
        let req = *xfer.request();
        if req.request_type != RequestType::Class {
            return;
        }
        let Some(target) = self.target(&req) else { return };
        if target == Target::BulkIn {
            // a request that withdrew the loaded packet is the transfer an abort names
            self.receive();
        }
        let mut buf = [0u8; CONTROL_REPLY_MAX];
        // a Bulk-IN packet waiting in the FIFO now (the endpoint register, not an IN-complete flag:
        // usb-device handles this SETUP before the IN-complete of the same poll)
        let in_fifo_loaded = crate::usb::USBD.in_packet_waiting(self.bulk_in.address());
        let _ =
            match self.state.control_in(req.request, req.value, target, in_fifo_loaded, &mut buf) {
                Some(n) => xfer.accept_with(&buf[..n.min(req.length as usize)]),
                None => xfer.reject(),
            };
    }
}
