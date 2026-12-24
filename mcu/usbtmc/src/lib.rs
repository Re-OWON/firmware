//! USBTMC 1.0 + USB488 1.0 device protocol of the HDS307S app, without a USB stack; `no_std`, no
//! allocation. Main types: `Tmc` (the state machine: Bulk-OUT assembly, Bulk-IN transfers, class
//! control requests via `control_in`; its transfer rules are described there) and `Sink` (response
//! writer). The fw glue (fw/src/tmc.rs) moves 64-byte packets between the USB endpoints and this
//! state machine and runs the SCPI engine (crate `scpi`) on each complete message; the command set
//! follows the SCPI reference of the original firmware.
//! Host tests (cwd `mcu/`): `cargo test -p usbtmc --target x86_64-unknown-linux-gnu`.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(test)]
extern crate std;

pub const PACKET: usize = 64;
const HEADER: usize = 12;
/// Size of the Linux usbtmc driver's bulk-IN URB (drivers/usb/class/usbtmc.c USBTMC_BUFSIZE).
const LINUX_URB: usize = 4096;

const DEV_DEP_MSG_OUT: u8 = 1;
const REQUEST_DEV_DEP_MSG_IN: u8 = 2;
const DEV_DEP_MSG_IN: u8 = 2;

/// Class requests (USBTMC Table 15, USB488 Table 9).
pub const INITIATE_ABORT_BULK_OUT: u8 = 1;
pub const CHECK_ABORT_BULK_OUT_STATUS: u8 = 2;
pub const INITIATE_ABORT_BULK_IN: u8 = 3;
pub const CHECK_ABORT_BULK_IN_STATUS: u8 = 4;
pub const INITIATE_CLEAR: u8 = 5;
pub const CHECK_CLEAR_STATUS: u8 = 6;
pub const GET_CAPABILITIES: u8 = 7;
pub const READ_STATUS_BYTE: u8 = 128;

/// USBTMC_status values (USBTMC Table 16, USB488 Table 10).
pub const STATUS_SUCCESS: u8 = 0x01;
pub const STATUS_PENDING: u8 = 0x02;
pub const STATUS_FAILED: u8 = 0x80;
pub const STATUS_TRANSFER_NOT_IN_PROGRESS: u8 = 0x81;
pub const STATUS_INTERRUPT_IN_BUSY: u8 = 0x20;

/// Interface descriptor values: application class, USBTMC subclass, USB488 protocol.
pub const CLASS: u8 = 0xFE;
pub const SUBCLASS: u8 = 0x03;
pub const PROTOCOL_USB488: u8 = 0x01;
/// Interrupt-IN wMaxPacketSize (USB488 3.4: 2-byte notifications).
pub const INTERRUPT_PACKET: u16 = 2;

/// Recipient of a class control request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Interface,
    BulkOut,
    BulkIn,
}

/// What a Bulk-OUT packet needs from the glue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutResult {
    Ok,
    /// Protocol error (bad header, bTag check, unknown MsgID, transfer ended early): halt Bulk-OUT (USBTMC 3.2.2.3).
    Stall,
}

/// How one run of a message ended (the closure of `Tmc::respond` and `Tmc::resume`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRun {
    /// The message ended, its response goes out.
    Complete,
    /// The message ended, its response did not fit: the unsent part is dropped (the fw glue
    /// instead replaces an overflowed reply through `Sink::clear` and reports `Complete`).
    Overflowed,
    /// The message continues in a later main-loop pass through `Tmc::resume`; the host's request
    /// waits and Bulk-OUT NAKs meanwhile.
    Suspended,
}

/// What `Tmc::respond` found to start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageStart {
    /// No message waits, or one still executes.
    Nothing,
    /// The message ran.
    Started,
    /// The message ran and an unread response was dropped before it (the glue queues -410).
    DroppedUnread,
}

/// An assembling DEV_DEP_MSG_OUT transfer.
#[derive(Clone, Copy)]
struct Rx {
    tag: u8,
    data_left: usize,
    pad_left: usize,
    eom: bool,
    received: usize,
}

/// An armed or running Bulk-IN transfer.
#[derive(Clone, Copy)]
struct Tx {
    tag: u8,
    /// Data bytes in this transfer, taken from output[sent_data..].
    n: usize,
    eom: bool,
    total: usize,
    sent: usize,
}

/// Bulk-OUT: DEV_DEP_MSG_OUT transfers are assembled into the input buffer; a transfer with EOM
/// completes a program message, which the main loop executes into the output buffer (`respond`, and
/// `resume` while it is suspended; `flush` sends a partial response meanwhile).
/// REQUEST_DEV_DEP_MSG_IN arms one Bulk-IN transfer
/// (DEV_DEP_MSG_IN header + data + alignment). A reply is one transfer with EOM (up to the
/// request's TransferSize): data lengths 49..52 mod 64 (header + data + alignment = a packet
/// multiple) are not split. A transfer whose total length is a multiple of 64 bytes is terminated
/// by a zero-length packet (USBTMC 3.3; `in_packet` returns it after the last full packet,
/// `in_sent` arms it). A transfer whose wire length would be a multiple of 4096 (data 4081..4084 B:
/// one Linux URB, the driver does not read the ZLP behind it unless the data fills it exactly) is
/// cut 4 bytes short and the tail follows in the next transfer (EOM once, on the last). A request
/// with nothing to answer (the message had no query) gets an empty EOM transfer and the glue queues
/// -420, instead of a host timeout. A new message while a response is unread drops it (glue queues
/// -410, 488.2 6.3.2.3).
///
/// Interrupt-IN (USB488 3.4): READ_STATUS_BYTE answers on it with [0x80 | bTag, STB]; no SRQ (SR0),
/// no REN (RL0), no TRIGGER (DT0). The request (answered inside the USB stack's poll) stores its
/// bTag only; the glue's service builds the packet after the pass's Bulk-OUT message executed
/// (`answer_status_byte`), so MAV / EAV belong to that message. Capabilities: TermChar not
/// supported, 488.2 interface, SCPI device.
pub struct Tmc<const IN: usize, const OUT: usize> {
    input: [u8; IN],
    input_len: usize,
    overrun: bool,
    message_ready: bool,
    rx: Option<Rx>,
    rx_bytes_last: u32,

    output: [u8; OUT],
    out_len: usize,
    /// Output bytes already handed to finished transfers.
    out_sent: usize,
    executing: bool,
    /// The executing message is suspended on a full output buffer (`flush`): its partial response leaves in
    /// transfers without EOM; the next `resume` continues it.
    flushing: bool,

    /// Pending REQUEST_DEV_DEP_MSG_IN (bTag, TransferSize).
    request: Option<(u8, usize)>,
    tx: Option<Tx>,
    /// An aborted transfer ended on a full packet: a ZLP terminates it.
    zlp_due: bool,
    tx_bytes_last: u32,

    interrupt: Option<[u8; 2]>,
    /// bTag of a READ_STATUS_BYTE whose packet `answer_status_byte` builds.
    status_tag: Option<u8>,

    unterminated: bool,
    cleared: bool,
    /// A new message arrived while a flushed response was still unread: the suspended message was dropped (the next
    /// `respond` reports it as -410).
    interrupted: bool,
}

impl<const IN: usize, const OUT: usize> Default for Tmc<IN, OUT> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const IN: usize, const OUT: usize> Tmc<IN, OUT> {
    pub const fn new() -> Self {
        Tmc {
            input: [0; IN],
            input_len: 0,
            overrun: false,
            message_ready: false,
            rx: None,
            rx_bytes_last: 0,
            output: [0; OUT],
            out_len: 0,
            out_sent: 0,
            executing: false,
            flushing: false,
            request: None,
            tx: None,
            zlp_due: false,
            tx_bytes_last: 0,
            interrupt: None,
            status_tag: None,
            unterminated: false,
            cleared: false,
            interrupted: false,
        }
    }

    /// USB reset / deconfigure: drop every transfer and buffer.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// False while a received message waits for execution: the glue leaves Bulk-OUT unread (NAK) until then.
    /// A flushing message (suspended on a full output buffer) takes Bulk-OUT again while no request
    /// waits: its partial response leaves only on the host's REQUEST_DEV_DEP_MSG_IN, which a NAKed Bulk-OUT never
    /// delivered (unit: 0 bytes, 4 read timeouts). A new message there interrupts it (`bulk_out`).
    pub fn can_receive(&self) -> bool {
        !self.message_ready || self.flushing && self.request.is_none() && self.rx.is_none()
    }

    /// One Bulk-OUT packet (`pkt.len() < PACKET` = short packet, end of transfer).
    ///
    /// While a device clear is untaken (`take_cleared`) the packet is dropped: it was sent before the clear, the host
    /// sends nothing until CHECK_CLEAR_STATUS answers SUCCESS (USBTMC 4.2.1.6, HYPOTHESIS: from the spec text; no
    /// unit capture of the order) and the glue reads Bulk-OUT empty before it takes the flag.
    pub fn bulk_out(&mut self, pkt: &[u8]) -> OutResult {
        if self.cleared {
            return OutResult::Ok;
        }
        let short = pkt.len() < PACKET;
        let data = match self.rx {
            Some(_) => pkt,
            // a ZLP after a transfer that ended on a full packet (USB short-packet rule on the host side)
            None if pkt.is_empty() => return OutResult::Ok,
            None => {
                if pkt.len() < HEADER || pkt[1] != !pkt[2] || pkt[1] == 0 {
                    return self.refuse();
                }
                let tag = pkt[1];
                let size = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]) as usize;
                match pkt[0] {
                    DEV_DEP_MSG_OUT => {
                        if self.message_ready {
                            // only while flushing (`can_receive`): the host sends a new message instead of reading the
                            // rest, the suspended query and its unsent response are dropped (488.2 6.3.2.3, -410)
                            self.drop_output();
                            self.executing = false;
                            self.message_done();
                            self.interrupted = true;
                        }
                        let pad = (4 - size % 4) % 4;
                        self.rx = Some(Rx {
                            tag,
                            data_left: size,
                            pad_left: pad,
                            eom: pkt[8] & 1 != 0,
                            received: 0,
                        });
                        &pkt[HEADER..]
                    }
                    REQUEST_DEV_DEP_MSG_IN => {
                        self.request = Some((tag, size));
                        return OutResult::Ok;
                    }
                    _ => return self.refuse(),
                }
            }
        };
        let Some(mut rx) = self.rx else { return OutResult::Stall };
        let take = data.len().min(rx.data_left);
        for &b in &data[..take] {
            if self.input_len < IN {
                self.input[self.input_len] = b;
                self.input_len += 1;
            } else {
                self.overrun = true;
            }
        }
        rx.data_left -= take;
        rx.received += take;
        rx.pad_left -= (data.len() - take).min(rx.pad_left);
        if rx.data_left > 0 {
            if short {
                // the host ended the transfer before TransferSize
                return self.refuse();
            }
            self.rx = Some(rx);
            return OutResult::Ok;
        }
        if rx.pad_left > 0 && !short {
            self.rx = Some(rx);
            return OutResult::Ok;
        }
        // transfer complete (alignment bytes may be omitted by a short packet)
        self.rx = None;
        self.rx_bytes_last = rx.received as u32;
        if rx.eom {
            self.message_ready = true;
        }
        OutResult::Ok
    }

    /// A Bulk-OUT protocol error: the message under assembly is dropped, so its text never leads the next one. A
    /// message complete before the refused transfer (a flushing one) stays.
    fn refuse(&mut self) -> OutResult {
        self.rx = None;
        if !self.message_ready {
            self.input_len = 0;
            self.overrun = false;
        }
        OutResult::Stall
    }

    /// The complete program message waiting for execution (None while assembling, or after an input overrun:
    /// see `take_overrun`).
    #[cfg(test)]
    fn message(&self) -> Option<&[u8]> {
        (self.message_ready && !self.overrun).then(|| &self.input[..self.input_len])
    }

    /// The message did not fit the input buffer (dropped): the glue queues -363. Clears the flag and the message.
    pub fn take_overrun(&mut self) -> bool {
        if self.message_ready && self.overrun {
            self.message_done();
            return true;
        }
        false
    }

    /// Starts the response of the current message. True = an unread response was dropped (the glue queues -410).
    fn begin_response(&mut self) -> bool {
        let unread = self.out_len > self.out_sent || self.tx.is_some();
        // a request that arrived before execution belongs to this message: kept
        self.drop_output();
        self.executing = true;
        unread
    }

    /// Appends response bytes; Err = the output buffer is full (host tests; the fw writes through `respond`'s Sink).
    #[cfg(test)]
    #[expect(
        clippy::result_unit_err,
        reason = "the only failure is 'not accepted / read failed'; the caller reacts the same for every cause, so an error type would add code and no information"
    )]
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), ()> {
        Sink { output: &mut self.output, len: &mut self.out_len, start: self.out_sent }.write(bytes)
    }

    /// The executing message suspended because its response does not fit the output buffer: the bytes written so far
    /// go out now in transfers without EOM (one per host request), the last transfer of the message carries EOM.
    /// `drained` tells when the glue resumes it (the buffer then takes OUT bytes again).
    pub fn flush(&mut self) {
        self.flushing = self.executing;
    }

    /// Every response byte written so far left (no transfer running, no ZLP owed).
    pub fn drained(&self) -> bool {
        self.out_sent == self.out_len && self.tx.is_none() && !self.zlp_due
    }

    /// Executes the waiting message (no copy of the message): `f` gets the message and the response
    /// sink and says how the run ended.
    pub fn respond(&mut self, f: impl FnOnce(&[u8], &mut Sink<'_>) -> MessageRun) -> MessageStart {
        if !self.message_ready || self.overrun || self.executing {
            return MessageStart::Nothing;
        }
        let unread = self.begin_response() | core::mem::take(&mut self.interrupted);
        self.resume(f);
        if unread { MessageStart::DroppedUnread } else { MessageStart::Started }
    }

    /// Continues the executing message (same contract as `respond`'s `f`). False = none executing (a device clear or
    /// USB reset dropped it: the glue drops the engine's suspension).
    pub fn resume(&mut self, f: impl FnOnce(&[u8], &mut Sink<'_>) -> MessageRun) -> bool {
        if !self.executing || !self.message_ready {
            return false;
        }
        self.flushing = false;
        if self.tx.is_none() && self.out_sent > 0 {
            // a flushed partial response: the unsent rest moves to the buffer start
            self.output.copy_within(self.out_sent..self.out_len, 0);
            self.out_len -= self.out_sent;
            self.out_sent = 0;
        }
        let start = self.out_sent + self.tx.map_or(0, |t| t.n); // a running transfer's bytes are sent already
        let run = f(
            &self.input[..self.input_len],
            &mut Sink { output: &mut self.output, len: &mut self.out_len, start },
        );
        match run {
            MessageRun::Complete => self.end_response(true),
            MessageRun::Overflowed => self.end_response(false),
            MessageRun::Suspended => {}
        }
        true
    }

    /// Ends execution of the message: `complete` false (output overflow) drops the partial response (the part a
    /// flush already sent stays sent).
    fn end_response(&mut self, complete: bool) {
        if !complete {
            self.out_len = self.out_sent;
        }
        self.executing = false;
        self.message_done();
    }

    fn message_done(&mut self) {
        self.flushing = false;
        self.message_ready = false;
        self.input_len = 0;
        self.overrun = false;
    }

    /// A request arrived with nothing to answer (empty EOM transfer sent): the glue queues -420. Clears the flag.
    pub fn take_unterminated(&mut self) -> bool {
        core::mem::take(&mut self.unterminated)
    }

    /// INITIATE_CLEAR ran: the glue resets the engine's message state (488.2 device clear). Clears the flag; `bulk_out`
    /// drops packets until then, so the glue calls it after its Bulk-OUT read loop and before `respond`.
    pub fn take_cleared(&mut self) -> bool {
        core::mem::take(&mut self.cleared)
    }

    /// The interrupt-IN answer of a stored READ_STATUS_BYTE: [0x80 | bTag, STB] with the engine's status byte
    /// without / with MAV (`stb` / `stb_mav`) as of this call; the glue calls it after the pass's message executed
    /// (A: sampled in `control_in`, a write + READ_STATUS_BYTE in one pass showed the state before
    /// the write). No stored request: nothing.
    pub fn answer_status_byte(&mut self, stb: u8, stb_mav: u8) {
        if let Some(tag) = self.status_tag.take() {
            let stb = if self.message_available() { stb_mav } else { stb };
            self.interrupt = Some([0x80 | tag, stb]);
        }
    }

    /// Unread response bytes exist (MAV).
    pub fn message_available(&self) -> bool {
        self.out_len > self.out_sent
    }

    /// Next Bulk-IN packet into `buf` (length returned, 0 = ZLP); None = nothing to send. Call `in_sent` after the
    /// endpoint accepted it (the endpoint refuses while its last packet waits in the FIFO); until then the same packet
    /// is returned again.
    pub fn in_packet(&mut self, buf: &mut [u8; PACKET]) -> Option<usize> {
        if self.zlp_due {
            return Some(0);
        }
        if self.tx.is_none() {
            self.arm_tx();
        }
        let tx = self.tx?;
        let len = (tx.total - tx.sent).min(PACKET);
        for (i, b) in buf[..len].iter_mut().enumerate() {
            *b = self.wire_byte(&tx, tx.sent + i);
        }
        Some(len)
    }

    /// The packet from the last `in_packet` is loaded into the endpoint (committed to the transfer; collected later).
    pub fn in_sent(&mut self) {
        if core::mem::take(&mut self.zlp_due) {
            return;
        }
        let Some(mut tx) = self.tx else { return };
        tx.sent += (tx.total - tx.sent).min(PACKET);
        if tx.sent < tx.total {
            self.tx = Some(tx);
            return;
        }
        self.tx = None;
        if tx.total % PACKET == 0 {
            // USBTMC 3.3: a transfer of an exact packet multiple is terminated by a ZLP (`in_packet` returns it next)
            self.zlp_due = true;
        }
        self.tx_bytes_last = tx.n as u32;
        self.out_sent += tx.n;
        if tx.eom {
            self.out_len = 0;
            self.out_sent = 0;
        }
    }

    fn arm_tx(&mut self) {
        let Some((tag, max)) = self.request else { return };
        if self.rx.is_some() || (self.message_ready || self.executing) && !self.flushing {
            // the answer is still being produced
            return;
        }
        let left = self.out_len - self.out_sent;
        if self.flushing && left == 0 {
            // the flushed part left: the request waits for the rest of the response
            return;
        }
        self.request = None;
        if left == 0 {
            self.unterminated = true;
        }
        let mut n = left.min(max);
        if n > 0 && wire_len(n).is_multiple_of(LINUX_URB) {
            // wire length = one Linux URB: the driver's first read ends on the full buffer and leaves our ZLP on the
            // bus (a stale 0-byte answer to its next request); one aligned word less moves the tail to the next transfer
            n = wire_len(n) - HEADER - 4;
        }
        self.tx =
            Some(Tx { tag, n, eom: n == left && !self.flushing, total: wire_len(n), sent: 0 });
    }

    fn wire_byte(&self, tx: &Tx, i: usize) -> u8 {
        match i {
            0 => DEV_DEP_MSG_IN,
            1 => tx.tag,
            2 => !tx.tag,
            4..=7 => (tx.n as u32).to_le_bytes()[i - 4],
            8 => u8::from(tx.eom),
            _ if (HEADER..HEADER + tx.n).contains(&i) => self.output[self.out_sent + i - HEADER],
            _ => 0,
        }
    }

    /// Bulk-IN data still owed to the host after an abort/clear: the ZLP to load, or a packet in the endpoint FIFO
    /// (`in_fifo_loaded`: the glue reads the endpoint's own state at the request; B: a flag cleared by
    /// the IN-complete callback was stale when the USB stack handled the SETUP first). An abort/clear does not
    /// withdraw a loaded packet: CHECK_*_STATUS reports it (PENDING, D0 = 1) and the host drains it (USBTMC
    /// 4.2.1.5/4.2.1.7), so no stale packet meets the next bTag.
    fn in_pending(&self, in_fifo_loaded: bool) -> bool {
        self.zlp_due || in_fifo_loaded
    }

    /// Drops the running Bulk-IN transfer and every unsent response byte.
    fn drop_output(&mut self) {
        self.abort_tx();
        self.out_len = 0;
        self.out_sent = 0;
    }

    /// Drops the running Bulk-IN transfer; a ZLP follows when packets already went out and the last one was full.
    fn abort_tx(&mut self) {
        if let Some(tx) = self.tx.take() {
            if tx.sent > 0 && tx.sent % PACKET == 0 {
                self.zlp_due = true;
            }
            self.tx_bytes_last = tx.sent.saturating_sub(HEADER).min(tx.n) as u32;
        }
    }

    /// Next interrupt-IN notification; call `interrupt_sent` after the endpoint accepted it.
    pub fn interrupt_packet(&self) -> Option<[u8; 2]> {
        self.interrupt
    }

    pub fn interrupt_sent(&mut self) {
        self.interrupt = None;
    }

    /// A class control-IN request (bRequest, wValue, recipient; `in_fifo_loaded` = a Bulk-IN packet waits in the
    /// endpoint FIFO now). Writes the response into `buf` and returns its length; None = not supported (stall).
    pub fn control_in(
        &mut self,
        request: u8,
        value: u16,
        target: Target,
        in_fifo_loaded: bool,
        buf: &mut [u8; 24],
    ) -> Option<usize> {
        let tag = value as u8;
        match (request, target) {
            (INITIATE_ABORT_BULK_OUT, Target::BulkOut) => {
                if abort_reply(buf, self.rx.map(|rx| rx.tag), tag) {
                    self.rx_bytes_last = self.rx.map_or(0, |rx| rx.received as u32);
                    self.rx = None;
                    self.input_len = 0;
                    self.overrun = false;
                }
                Some(2)
            }
            (CHECK_ABORT_BULK_OUT_STATUS, Target::BulkOut) => {
                buf[..8].fill(0);
                buf[0] = STATUS_SUCCESS;
                buf[4..8].copy_from_slice(&self.rx_bytes_last.to_le_bytes());
                Some(8)
            }
            (INITIATE_ABORT_BULK_IN, Target::BulkIn) => {
                if abort_reply(buf, self.tx.map(|t| t.tag).or(self.request.map(|r| r.0)), tag) {
                    self.tx_bytes_last = 0;
                    self.drop_output();
                    self.request = None;
                    if self.executing {
                        // the host gave the response up: a suspended or flushing message is dropped with it
                        // (`resume` answers false and the glue drops the engine's suspension); else `drained` turns
                        // true on the emptied output and the message resumes into the next request's reply
                        self.executing = false;
                        self.message_done();
                    }
                }
                Some(2)
            }
            (CHECK_ABORT_BULK_IN_STATUS, Target::BulkIn) => {
                buf[..8].fill(0);
                let pending = self.in_pending(in_fifo_loaded);
                buf[0] = if pending { STATUS_PENDING } else { STATUS_SUCCESS };
                buf[1] = u8::from(pending);
                buf[4..8].copy_from_slice(&self.tx_bytes_last.to_le_bytes());
                Some(8)
            }
            (INITIATE_CLEAR, Target::Interface) => {
                self.rx = None;
                self.executing = false; // a suspended message is dropped with its partial response
                self.message_done();
                self.drop_output();
                self.request = None;
                self.interrupt = None;
                self.status_tag = None;
                self.interrupted = false;
                self.cleared = true;
                buf[0] = STATUS_SUCCESS;
                Some(1)
            }
            (CHECK_CLEAR_STATUS, Target::Interface) => {
                let pending = self.in_pending(in_fifo_loaded);
                buf[0] = if pending { STATUS_PENDING } else { STATUS_SUCCESS };
                buf[1] = u8::from(pending);
                Some(2)
            }
            (GET_CAPABILITIES, Target::Interface) => {
                buf.fill(0);
                buf[0] = STATUS_SUCCESS;
                buf[2..4].copy_from_slice(&0x0100u16.to_le_bytes()); // bcdUSBTMC 1.00
                buf[4] = 0; // no INDICATOR_PULSE, not talk-only, not listen-only
                buf[5] = 0; // TermChar not supported
                buf[12..14].copy_from_slice(&0x0100u16.to_le_bytes()); // bcdUSB488 1.00
                buf[14] = 1 << 2; // USB488.2 interface (mandatory 488.2 commands); no REN_CONTROL, no TRIGGER
                buf[15] = 1 << 3; // SCPI; SR0, RL0, DT0
                Some(24)
            }
            (READ_STATUS_BYTE, Target::Interface) => {
                buf[1] = tag;
                buf[2] = 0; // the status byte goes on the interrupt-IN endpoint
                buf[0] = if !(2..=127).contains(&tag) {
                    STATUS_FAILED
                } else if self.interrupt.is_some() || self.status_tag.is_some() {
                    STATUS_INTERRUPT_IN_BUSY
                } else {
                    self.status_tag = Some(tag); // the packet: answer_status_byte
                    STATUS_SUCCESS
                };
                Some(3)
            }
            _ => None,
        }
    }
}

/// The response buffer while a message executes (`Tmc::respond`).
pub struct Sink<'a> {
    output: &'a mut [u8],
    len: &'a mut usize,
    /// Output bytes a flush already handed to the host (before this run; never withdrawn).
    start: usize,
}

impl Sink<'_> {
    /// Appends response bytes; Err = the output buffer is full (nothing appended).
    #[expect(
        clippy::result_unit_err,
        reason = "the only failure is 'not accepted / read failed'; the caller reacts the same for every cause, so an error type would add code and no information"
    )]
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), ()> {
        let end = self.len.checked_add(bytes.len()).filter(|&e| e <= self.output.len()).ok_or(())?;
        self.output[*self.len..end].copy_from_slice(bytes);
        *self.len = end;
        Ok(())
    }

    /// Drops what this message wrote so far (the glue then writes its failure reply, e.g. SCPI's empty line).
    pub fn clear(&mut self) {
        self.truncate(0);
    }

    /// What this message wrote so far.
    pub fn written(&mut self) -> &mut [u8] {
        &mut self.output[self.start..*self.len]
    }

    /// Back to the first `len` bytes of `written`.
    pub fn truncate(&mut self, len: usize) {
        *self.len = (*self.len).min(self.start + len);
    }

    /// Bytes `write` takes now.
    pub fn room(&self) -> usize {
        self.output.len() - *self.len
    }
}

/// INITIATE_ABORT_BULK_OUT/IN reply (status, tag) into `buf[0..2]`; true = the transfer with `tag` is in progress and
/// is aborted now (SUCCESS); another tag in progress answers NOT_IN_PROGRESS with that tag, none FAILED.
fn abort_reply(buf: &mut [u8; 24], current_tag: Option<u8>, tag: u8) -> bool {
    let (status, shown) = match current_tag {
        Some(t) if t != tag => (STATUS_TRANSFER_NOT_IN_PROGRESS, t),
        Some(_) => (STATUS_SUCCESS, tag),
        None => (STATUS_FAILED, tag),
    };
    buf[..2].copy_from_slice(&[status, shown]);
    status == STATUS_SUCCESS
}

/// Bulk-IN transfer length for `n` data bytes: header + data + alignment to 4.
fn wire_len(n: usize) -> usize {
    (HEADER + n + 3) & !3
}

#[cfg(test)]
mod tests;
