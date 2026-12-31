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

mod sink;

pub use sink::{Full, Sink};

pub const PACKET: usize = 64;
const HEADER: usize = 12;
// Header, data and alignment are a multiple of 4 as a packet is, so the alignment bytes are always
// in the packet of the last data byte.
const _: () = assert!(HEADER.is_multiple_of(4) && PACKET.is_multiple_of(4));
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

/// Length of the GET_CAPABILITIES reply (USBTMC 4.2.1.8), the longest one of `Tmc::control_in`.
pub const CONTROL_REPLY_MAX: usize = 24;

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
    /// Protocol error (bad header, bTag check, unknown MsgID, transfer ended early): halt Bulk-OUT
    /// (USBTMC 3.2.2.3).
    Stall,
}

/// How one run of a message ended (the closure of `Tmc::respond` and `Tmc::resume`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRun {
    /// The message ended, its response goes out. A response that did not fit ends here too: the
    /// glue has replaced it (`Sink::clear`, then its failure reply).
    Complete,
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
    /// The message ran and an unread response is dropped before it (the glue queues -410).
    DroppedUnread,
}

/// An assembling DEV_DEP_MSG_OUT transfer.
#[derive(Clone, Copy)]
struct Rx {
    tag: u8,
    data_left: usize,
    eom: bool,
    received: usize,
}

/// An armed or running Bulk-IN transfer.
#[derive(Clone, Copy)]
struct Tx {
    tag: u8,
    /// Data bytes in this transfer, taken from `output[out_sent..]`.
    n: usize,
    eom: bool,
    total: usize,
    sent: usize,
}

impl Tx {
    /// The packet at `sent` is the last one with bytes.
    fn at_last_packet(&self) -> bool {
        self.total - self.sent <= PACKET
    }
}

/// The program message, from its first Bulk-OUT packet to the end of its execution.
#[derive(Clone, Copy)]
enum Phase {
    /// Between two Bulk-OUT transfers: `input` holds what transfers without EOM brought so far.
    Idle,
    /// A DEV_DEP_MSG_OUT transfer runs.
    Receiving(Rx),
    /// Complete: waits for `respond`, or for `take_overrun` if it is longer than the input buffer.
    Ready,
    /// Runs in `respond` or `resume`, or is suspended between them.
    Executing,
    /// Suspended on a full output buffer (`flush`): its partial response leaves in transfers
    /// without EOM; the next `resume` continues it.
    Flushing,
    /// INITIATE_CLEAR ran and the glue has not taken it (`take_cleared`).
    Cleared,
}

/// What Bulk-IN owes the host.
#[derive(Clone, Copy)]
enum BulkIn {
    Nothing,
    Transfer(Tx),
    /// The last transfer ends (or is aborted) on a full packet: a ZLP terminates it.
    Terminator,
}

/// The packet in the Bulk-IN endpoint.
#[derive(Clone, Copy)]
enum Loaded {
    /// None, or one of an aborted transfer, which the host drains.
    Nothing,
    /// A packet with bytes: its transfer as it was before the packet.
    Packet(Tx),
    Terminator,
}

/// Bulk-OUT: DEV_DEP_MSG_OUT transfers are assembled into the input buffer; a transfer with EOM
/// completes a program message, which the main loop executes into the output buffer (`respond`, and
/// `resume` while it is suspended; `flush` sends a partial response meanwhile).
/// REQUEST_DEV_DEP_MSG_IN arms one Bulk-IN transfer (DEV_DEP_MSG_IN header + data + alignment). A
/// reply is one transfer with EOM (up to the request's TransferSize): data lengths 49..52 mod 64
/// (header + data + alignment = a packet multiple) are not split. A transfer whose total length is
/// a multiple of 64 bytes is terminated by a zero-length packet (USBTMC 3.3; `in_packet` returns it
/// after the last full packet, `in_sent` arms it). Every transfer is shorter than one Linux URB
/// (`new`). A request with nothing to answer (the message had no query) gets an empty EOM transfer
/// and the glue queues -420, instead of a host timeout; behind a flushed part that is the whole
/// response the empty EOM transfer is its end, without -420.
///
/// A host sends the next Bulk-OUT header after it has collected the transfer it asked for, or after
/// it has given that read up. What it has not collected is then stale under the old bTag: the glue
/// takes the packet loaded in the endpoint back (`packet_withdrawn`), and the header decides:
/// - REQUEST_DEV_DEP_MSG_IN replaces the older request. The data of a transfer that is not
///   collected leaves again from its first byte, under the new bTag and up to the new TransferSize:
///   nothing is lost, no error. Transfers collected before it (parts of a flushed response) do not
///   come again; one of which only the ZLP is left counts as collected. USBTMC 1.0 table 12 calls
///   such a request an error that halts Bulk-IN, if the device detects it; it is answered instead,
///   for the Linux driver neither aborts a read that timed out nor ends the halt.
/// - DEV_DEP_MSG_OUT drops the stored request, the transfer and the owed ZLP. A response that is
///   unread then is lost (glue queues -410, 488.2 6.3.2.3).
///
/// Interrupt-IN (USB488 3.4): READ_STATUS_BYTE answers on it with [0x80 | bTag, STB]; no SRQ (SR0),
/// no REN (RL0), no TRIGGER (DT0). The request (answered inside the USB stack's poll) stores its
/// bTag only; the glue's service builds the packet after the pass's Bulk-OUT message executed
/// (`answer_status_byte`), so MAV / EAV belong to that message. Capabilities: TermChar not
/// supported, 488.2 interface, SCPI device.
pub struct Tmc<const IN: usize, const OUT: usize> {
    input: [u8; IN],
    output: [u8; OUT],
    state: State,
}

/// Everything of `Tmc` but the bytes of its two buffers; the lengths here say how many count.
struct State {
    phase: Phase,
    /// Length of the message; the bytes beyond `IN` are counted, not stored.
    input_len: usize,
    rx_bytes_last: u32,

    out_len: usize,
    /// Output bytes already handed to finished transfers.
    out_sent: usize,
    /// The last transfer of this response had no EOM, or it was empty and the host has not
    /// collected it: one more follows, even an empty one.
    eom_owed: bool,

    /// Pending REQUEST_DEV_DEP_MSG_IN (bTag, TransferSize).
    request: Option<(u8, usize)>,
    bulk_in: BulkIn,
    loaded: Loaded,
    /// bTag of the most recent Bulk-IN transfer, 0 before the first one (USBTMC 1.0 table 25).
    tx_tag_last: u8,
    tx_bytes_last: u32,

    interrupt: Option<[u8; 2]>,
    /// bTag of a READ_STATUS_BYTE whose packet `answer_status_byte` builds.
    status_tag: Option<u8>,

    /// Error for the glue: a request had nothing to answer (`take_unterminated`).
    unterminated: bool,
    /// Error for the glue: a new message dropped an unread response (the next `respond` reports
    /// it).
    interrupted: bool,
}

impl State {
    const fn new() -> Self {
        State {
            phase: Phase::Idle,
            input_len: 0,
            rx_bytes_last: 0,
            out_len: 0,
            out_sent: 0,
            eom_owed: false,
            request: None,
            bulk_in: BulkIn::Nothing,
            loaded: Loaded::Nothing,
            tx_tag_last: 0,
            tx_bytes_last: 0,
            interrupt: None,
            status_tag: None,
            unterminated: false,
            interrupted: false,
        }
    }
}

impl<const IN: usize, const OUT: usize> Default for Tmc<IN, OUT> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const IN: usize, const OUT: usize> Tmc<IN, OUT> {
    /// A buffer that fills a Linux URB does not compile: the driver reads a transfer of exactly one
    /// URB without the zero-length packet behind it, and that answers its next request with 0
    /// bytes.
    pub const fn new() -> Self {
        const { assert!(wire_len(OUT) < LINUX_URB) };
        Tmc { input: [0; IN], output: [0; OUT], state: State::new() }
    }

    /// USB reset / deconfigure: drops every transfer and message. The buffers keep their bytes,
    /// which no length reaches any more.
    pub fn reset(&mut self) {
        self.state = State::new();
    }

    /// False while a received message waits for execution: the glue leaves Bulk-OUT unread (NAK)
    /// until then. A flushing message (suspended on a full output buffer) takes Bulk-OUT again
    /// while no request waits: its partial response leaves only on the host's
    /// REQUEST_DEV_DEP_MSG_IN, which a NAKed Bulk-OUT never delivers: the host reads time out. A
    /// new message there interrupts it (`bulk_out`).
    pub fn can_receive(&self) -> bool {
        match self.state.phase {
            Phase::Idle | Phase::Receiving(_) | Phase::Cleared => true,
            Phase::Ready | Phase::Executing => false,
            Phase::Flushing => self.state.request.is_none(),
        }
    }

    /// One Bulk-OUT packet (`pkt.len() < PACKET` = short packet, end of transfer). The glue has
    /// taken a Bulk-IN packet that still waited back before it (`packet_withdrawn`).
    ///
    /// While a device clear is untaken (`take_cleared`) the packet is dropped: it comes from before
    /// the clear, and the glue reads Bulk-OUT empty before it takes the flag.
    /// HYPOTHESIS: a host sends nothing before CHECK_CLEAR_STATUS reads SUCCESS (USBTMC 4.2.1.6);
    /// a bus capture of a device clear with a command right after it would prove it.
    pub fn bulk_out(&mut self, pkt: &[u8]) -> OutResult {
        let short = pkt.len() < PACKET;
        let (mut rx, data) = match self.state.phase {
            Phase::Cleared => return OutResult::Ok,
            Phase::Receiving(rx) => (rx, pkt),
            // a ZLP after a transfer that ended on a full packet (USB short-packet rule on the host
            // side)
            _ if pkt.is_empty() => return OutResult::Ok,
            _ => {
                if pkt.len() < HEADER || pkt[1] != !pkt[2] || pkt[1] == 0 {
                    return self.refuse();
                }
                let tag = pkt[1];
                let size = u32::from_le_bytes([pkt[4], pkt[5], pkt[6], pkt[7]]) as usize;
                match pkt[0] {
                    DEV_DEP_MSG_OUT => {
                        self.drop_stale();
                        let rx = Rx { tag, data_left: size, eom: pkt[8] & 1 != 0, received: 0 };
                        (rx, &pkt[HEADER..])
                    }
                    REQUEST_DEV_DEP_MSG_IN => {
                        // `out_sent` moves at the end of a transfer: all data of one that is cut
                        // here is unsent
                        self.state.bulk_in = BulkIn::Nothing;
                        self.state.request = Some((tag, size));
                        return OutResult::Ok;
                    }
                    _ => return self.refuse(),
                }
            }
        };
        let take = data.len().min(rx.data_left);
        if let Some(free) = self.input.get_mut(self.state.input_len..) {
            let stored = take.min(free.len());
            free[..stored].copy_from_slice(&data[..stored]);
        }
        self.state.input_len = self.state.input_len.saturating_add(take);
        rx.data_left -= take;
        rx.received += take;
        if rx.data_left > 0 && short {
            // the host ended the transfer before TransferSize
            return self.refuse();
        }
        self.state.phase = if rx.data_left > 0 {
            Phase::Receiving(rx)
        } else {
            // transfer complete: its alignment bytes, if sent, are in this packet (`HEADER`)
            self.state.rx_bytes_last = rx.received as u32;
            if rx.eom { Phase::Ready } else { Phase::Idle }
        };
        OutResult::Ok
    }

    /// A DEV_DEP_MSG_OUT begins: everything Bulk-IN still owes is from before it.
    fn drop_stale(&mut self) {
        let mut unread =
            self.message_available() || matches!(self.state.bulk_in, BulkIn::Transfer(_));
        if !matches!(self.state.phase, Phase::Idle) {
            // only while flushing (`can_receive`): the suspended query goes with its response
            self.drop_message();
            unread = true;
        }
        self.drop_output();
        self.state.bulk_in = BulkIn::Nothing; // no ZLP: nobody reads the old transfer to its end
        self.state.request = None;
        self.state.interrupted |= unread;
    }

    /// The host has collected the loaded packet: the glue calls it when the endpoint is empty.
    /// Until then the bytes of the packet's transfer stay in the buffer.
    pub fn packet_collected(&mut self) {
        self.state.loaded = Loaded::Nothing;
    }

    /// The glue took the loaded packet back, the host has not collected it: it is unsent again.
    /// Called before the Bulk-OUT packet that shows that the host has given its read up.
    pub fn packet_withdrawn(&mut self) {
        match core::mem::replace(&mut self.state.loaded, Loaded::Nothing) {
            Loaded::Nothing => {}
            Loaded::Packet(tx) => {
                if tx.at_last_packet() {
                    self.state.out_sent -= tx.n;
                    self.state.eom_owed = tx.n == 0;
                }
                self.state.bulk_in = BulkIn::Transfer(tx);
            }
            Loaded::Terminator => self.state.bulk_in = BulkIn::Terminator,
        }
    }

    /// A Bulk-OUT protocol error: the message under assembly is dropped, so its text never leads
    /// the next one. A message complete before the refused transfer (a flushing one) stays.
    fn refuse(&mut self) -> OutResult {
        if matches!(self.state.phase, Phase::Idle | Phase::Receiving(_)) {
            self.drop_message();
        }
        OutResult::Stall
    }

    /// The complete program message waiting for execution (None while assembling, or after an input
    /// overrun: see `take_overrun`).
    #[cfg(test)]
    fn message(&self) -> Option<&[u8]> {
        matches!(self.state.phase, Phase::Ready)
            .then(|| self.input.get(..self.state.input_len))
            .flatten()
    }

    /// The message did not fit the input buffer (dropped): the glue queues -363. Clears the flag
    /// and the message.
    pub fn take_overrun(&mut self) -> bool {
        let overrun = matches!(self.state.phase, Phase::Ready) && self.state.input_len > IN;
        if overrun {
            self.drop_message();
        }
        overrun
    }

    /// Starts the response of the current message. True = its arrival dropped an unread response
    /// (the glue queues -410). The output is empty since then (`drop_stale`), and a stored request
    /// came behind the message: it belongs to it.
    fn begin_response(&mut self) -> bool {
        self.state.phase = Phase::Executing;
        core::mem::take(&mut self.state.interrupted)
    }

    /// Appends response bytes (host tests; the fw writes through `respond`'s Sink).
    #[cfg(test)]
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), Full> {
        Sink { output: &mut self.output, len: &mut self.state.out_len, start: self.state.out_sent }
            .write(bytes)
    }

    /// The executing message suspended because its response does not fit the output buffer: the
    /// bytes written so far go out now in transfers without EOM (one per host request), the last
    /// transfer of the message carries EOM. `drained` tells when the glue resumes it (the buffer
    /// then takes OUT bytes again).
    pub fn flush(&mut self) {
        if matches!(self.state.phase, Phase::Executing) {
            self.state.phase = Phase::Flushing;
        }
    }

    /// The host has collected every response byte written so far (no transfer running, no ZLP
    /// owed).
    pub fn drained(&self) -> bool {
        self.state.out_sent == self.state.out_len
            && matches!(self.state.bulk_in, BulkIn::Nothing)
            && !matches!(self.state.loaded, Loaded::Packet(_))
    }

    /// Executes the waiting message (no copy of the message): `f` gets the message and the response
    /// sink and says how the run ended.
    pub fn respond(&mut self, f: impl FnOnce(&[u8], &mut Sink<'_>) -> MessageRun) -> MessageStart {
        if !matches!(self.state.phase, Phase::Ready) || self.state.input_len > IN {
            return MessageStart::Nothing;
        }
        let unread = self.begin_response();
        self.resume(f);
        if unread { MessageStart::DroppedUnread } else { MessageStart::Started }
    }

    /// Continues the executing message (same contract as `respond`'s `f`). False = none executing
    /// (a device clear or USB reset dropped it: the glue drops the engine's suspension).
    pub fn resume(&mut self, f: impl FnOnce(&[u8], &mut Sink<'_>) -> MessageRun) -> bool {
        if !matches!(self.state.phase, Phase::Executing | Phase::Flushing) {
            return false;
        }
        self.state.phase = Phase::Executing;
        let start = if let BulkIn::Transfer(tx) = self.state.bulk_in {
            self.state.out_sent + tx.n // the running transfer's bytes count as sent
        } else if matches!(self.state.loaded, Loaded::Packet(_)) {
            self.state.out_sent // the transfer may have to leave again: its bytes stay in place
        } else {
            if self.state.out_sent > 0 {
                // a flushed partial response: the unsent rest moves to the buffer start
                self.output.copy_within(self.state.out_sent..self.state.out_len, 0);
                self.state.out_len -= self.state.out_sent;
                self.state.out_sent = 0;
            }
            0
        };
        let run = f(
            // `respond` starts no message longer than the buffer
            &self.input[..self.state.input_len],
            &mut Sink { output: &mut self.output, len: &mut self.state.out_len, start },
        );
        if run == MessageRun::Complete {
            self.drop_message();
        }
        true
    }

    /// Ends the message in whatever phase it is and empties the input buffer.
    fn drop_message(&mut self) {
        self.state.phase = Phase::Idle;
        self.state.input_len = 0;
    }

    /// A request arrived with nothing to answer (empty EOM transfer sent): the glue queues -420.
    /// Clears the flag.
    pub fn take_unterminated(&mut self) -> bool {
        core::mem::take(&mut self.state.unterminated)
    }

    /// INITIATE_CLEAR ran: the glue resets the engine's message state (488.2 device clear). Clears
    /// the flag; `bulk_out` drops packets until then, so the glue calls it after its Bulk-OUT read
    /// loop and before `respond`.
    pub fn take_cleared(&mut self) -> bool {
        let cleared = matches!(self.state.phase, Phase::Cleared);
        if cleared {
            self.state.phase = Phase::Idle;
        }
        cleared
    }

    /// The interrupt-IN answer of a stored READ_STATUS_BYTE: [0x80 | bTag, STB]. `status_byte`
    /// gives the engine's status byte for MAV and runs only for a stored request. The glue calls
    /// this after the pass's message executed: a write and a READ_STATUS_BYTE of one pass show the
    /// state after the write.
    pub fn answer_status_byte(&mut self, status_byte: impl FnOnce(bool) -> u8) {
        if let Some(tag) = self.state.status_tag.take() {
            self.state.interrupt = Some([0x80 | tag, status_byte(self.message_available())]);
        }
    }

    /// Unread response bytes exist (MAV).
    pub fn message_available(&self) -> bool {
        self.state.out_len > self.state.out_sent
    }

    /// Starts the transfer that answers a waiting request, if its answer is there. True =
    /// `in_packet` has a packet for the endpoint; the glue builds it only once the endpoint takes
    /// it.
    pub fn in_due(&mut self) -> bool {
        if self.state.request.is_some() && matches!(self.state.bulk_in, BulkIn::Nothing) {
            self.arm_tx();
        }
        !matches!(self.state.bulk_in, BulkIn::Nothing)
    }

    /// Next Bulk-IN packet into `buf` (length returned, 0 = ZLP); None = nothing to send. Call
    /// `in_sent` after the endpoint accepted it (the endpoint refuses while its last packet waits
    /// in the FIFO); until then the same packet is returned again.
    pub fn in_packet(&mut self, buf: &mut [u8; PACKET]) -> Option<usize> {
        if !self.in_due() {
            return None;
        }
        let BulkIn::Transfer(tx) = self.state.bulk_in else { return Some(0) };
        let len = (tx.total - tx.sent).min(PACKET);
        // every packet before the last is full: only the first one holds the header
        let (data_at, from) = if tx.sent == 0 {
            buf[..4].copy_from_slice(&[DEV_DEP_MSG_IN, tx.tag, !tx.tag, 0]);
            buf[4..8].copy_from_slice(&(tx.n as u32).to_le_bytes());
            buf[8..HEADER].copy_from_slice(&[u8::from(tx.eom), 0, 0, 0]);
            (HEADER, 0)
        } else {
            (0, tx.sent - HEADER)
        };
        let n = (len - data_at).min(tx.n - from);
        let (data, alignment) = buf[data_at..len].split_at_mut(n);
        data.copy_from_slice(&self.output[self.state.out_sent + from..][..n]);
        alignment.fill(0);
        Some(len)
    }

    /// The packet from the last `in_packet` is loaded into the endpoint (committed to the transfer;
    /// `packet_collected` or `packet_withdrawn` follows).
    pub fn in_sent(&mut self) {
        let BulkIn::Transfer(mut tx) = self.state.bulk_in else {
            self.state.bulk_in = BulkIn::Nothing;
            self.state.loaded = Loaded::Terminator;
            return;
        };
        self.state.loaded = Loaded::Packet(tx);
        tx.sent += (tx.total - tx.sent).min(PACKET);
        if tx.sent < tx.total {
            self.state.bulk_in = BulkIn::Transfer(tx);
            return;
        }
        // USBTMC 3.3: a transfer of an exact packet multiple is terminated by a ZLP
        self.state.bulk_in =
            if tx.total % PACKET == 0 { BulkIn::Terminator } else { BulkIn::Nothing };
        self.state.tx_bytes_last = tx.n as u32;
        self.state.out_sent += tx.n;
        self.state.eom_owed = !tx.eom;
    }

    fn arm_tx(&mut self) {
        let Some((tag, max)) = self.state.request else { return };
        if matches!(self.state.phase, Phase::Receiving(_) | Phase::Ready | Phase::Executing) {
            // the answer is still being produced
            return;
        }
        let flushing = matches!(self.state.phase, Phase::Flushing);
        let left = self.state.out_len - self.state.out_sent;
        if flushing && left == 0 {
            // the flushed part left: the request waits for the rest of the response
            return;
        }
        self.state.request = None;
        self.state.tx_tag_last = tag;
        if left == 0 && !self.state.eom_owed {
            self.state.unterminated = true;
        }
        let n = left.min(max);
        self.state.bulk_in = BulkIn::Transfer(Tx {
            tag,
            n,
            eom: n == left && !flushing,
            total: wire_len(n),
            sent: 0,
        });
    }

    /// Bulk-IN data still owed to the host after an abort/clear: the ZLP to load, or a packet in
    /// the endpoint FIFO (`in_fifo_loaded`: the glue reads the endpoint's own state at the request:
    /// a flag cleared by the IN-complete callback can still be set when the USB stack handles the
    /// next SETUP first). An abort/clear does not withdraw a loaded packet: CHECK_*_STATUS reports
    /// it (PENDING, D0 = 1) and the host drains it (USBTMC 4.2.1.5/4.2.1.7), so no stale packet
    /// meets the next bTag.
    fn in_pending(&self, in_fifo_loaded: bool) -> bool {
        matches!(self.state.bulk_in, BulkIn::Terminator) || in_fifo_loaded
    }

    /// Drops the running Bulk-IN transfer and every unsent response byte; a ZLP follows when
    /// packets have gone out and the last one is full.
    fn drop_output(&mut self) {
        if let BulkIn::Transfer(tx) = self.state.bulk_in {
            self.state.tx_bytes_last = tx.sent.saturating_sub(HEADER).min(tx.n) as u32;
            self.state.bulk_in = if tx.sent > 0 && tx.sent % PACKET == 0 {
                BulkIn::Terminator
            } else {
                BulkIn::Nothing
            };
        }
        self.state.out_len = 0;
        self.state.out_sent = 0;
        self.state.eom_owed = false;
        self.state.loaded = Loaded::Nothing;
    }

    /// INITIATE_ABORT_BULK_IN of the transfer `tag`: its reply into `buf`, and the unsent rest of
    /// the response is dropped. A transfer is in progress until the host has taken its short packet
    /// (USBTMC 1.0 table 26): SUCCESS makes the host read up to that packet, after FAILED it would
    /// read it as the answer of its next request.
    fn abort_bulk_in(&mut self, tag: u8, in_fifo_loaded: bool, buf: &mut [u8; CONTROL_REPLY_MAX]) {
        let running = match self.state.bulk_in {
            BulkIn::Transfer(tx) => Some(tx.tag),
            _ => self.state.request.map(|r| r.0),
        };
        let last_tag = self.state.tx_tag_last;
        let in_progress = running.or(self.in_pending(in_fifo_loaded).then_some(last_tag));
        let aborted = abort_reply(buf, in_progress, tag);
        if in_progress.is_none() {
            buf[1] = last_tag;
        }
        // a transfer that ends with EOM is the whole response: a message received since then is not
        // part of it and stays
        if !aborted || (running.is_none() && !self.state.eom_owed) {
            return;
        }
        if running.is_some() {
            self.state.tx_bytes_last = 0;
        }
        self.drop_output();
        self.state.request = None;
        if matches!(self.state.phase, Phase::Executing | Phase::Flushing) {
            // the host gave the response up: a suspended or flushing message is dropped with it
            // (`resume` answers false and the glue drops the engine's suspension); else `drained`
            // turns true on the emptied output and the message resumes into the next reply
            self.drop_message();
        }
    }

    /// Next interrupt-IN notification; call `interrupt_sent` after the endpoint accepted it.
    pub fn interrupt_packet(&self) -> Option<[u8; 2]> {
        self.state.interrupt
    }

    pub fn interrupt_sent(&mut self) {
        self.state.interrupt = None;
    }

    /// A class control-IN request (bRequest, wValue, recipient; `in_fifo_loaded` = a Bulk-IN packet
    /// waits in the endpoint FIFO now). Writes the response into `buf` and returns its length; None
    /// = not supported (stall).
    pub fn control_in(
        &mut self,
        request: u8,
        value: u16,
        target: Target,
        in_fifo_loaded: bool,
        buf: &mut [u8; CONTROL_REPLY_MAX],
    ) -> Option<usize> {
        let tag = value as u8;
        match (request, target) {
            (INITIATE_ABORT_BULK_OUT, Target::BulkOut) => {
                let running = match self.state.phase {
                    Phase::Receiving(rx) => Some(rx),
                    _ => None,
                };
                if abort_reply(buf, running.map(|rx| rx.tag), tag) {
                    self.state.rx_bytes_last = running.map_or(0, |rx| rx.received as u32);
                    self.drop_message();
                }
                Some(2)
            }
            (CHECK_ABORT_BULK_OUT_STATUS, Target::BulkOut) => {
                buf[..8].fill(0);
                buf[0] = STATUS_SUCCESS;
                buf[4..8].copy_from_slice(&self.state.rx_bytes_last.to_le_bytes());
                Some(8)
            }
            (INITIATE_ABORT_BULK_IN, Target::BulkIn) => {
                self.abort_bulk_in(tag, in_fifo_loaded, buf);
                Some(2)
            }
            (CHECK_ABORT_BULK_IN_STATUS, Target::BulkIn) => {
                buf[..8].fill(0);
                let pending = self.in_pending(in_fifo_loaded);
                buf[0] = if pending { STATUS_PENDING } else { STATUS_SUCCESS };
                buf[1] = u8::from(pending);
                buf[4..8].copy_from_slice(&self.state.tx_bytes_last.to_le_bytes());
                Some(8)
            }
            (INITIATE_CLEAR, Target::Interface) => {
                self.drop_message(); // a suspended one goes with its partial response
                self.state.phase = Phase::Cleared;
                self.drop_output();
                self.state.request = None;
                self.state.interrupt = None;
                self.state.status_tag = None;
                self.state.interrupted = false;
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
                // USB488.2 interface (mandatory 488.2 commands); no REN_CONTROL, no TRIGGER
                buf[14] = 1 << 2;
                buf[15] = 1 << 3; // SCPI; SR0, RL0, DT0
                Some(CONTROL_REPLY_MAX)
            }
            (READ_STATUS_BYTE, Target::Interface) => {
                buf[1] = tag;
                buf[2] = 0; // the status byte goes on the interrupt-IN endpoint
                buf[0] = if !(2..=127).contains(&tag) {
                    STATUS_FAILED
                } else if self.state.interrupt.is_some() || self.state.status_tag.is_some() {
                    STATUS_INTERRUPT_IN_BUSY
                } else {
                    self.state.status_tag = Some(tag); // the packet: answer_status_byte
                    STATUS_SUCCESS
                };
                Some(3)
            }
            _ => None,
        }
    }
}

/// INITIATE_ABORT_BULK_OUT/IN reply (status, tag) into `buf[0..2]`; true = the transfer with `tag`
/// is in progress and is aborted now (SUCCESS); another tag in progress answers NOT_IN_PROGRESS
/// with that tag, none FAILED.
fn abort_reply(buf: &mut [u8; CONTROL_REPLY_MAX], current_tag: Option<u8>, tag: u8) -> bool {
    let (status, shown) = match current_tag {
        Some(t) if t != tag => (STATUS_TRANSFER_NOT_IN_PROGRESS, t),
        Some(_) => (STATUS_SUCCESS, tag),
        None => (STATUS_FAILED, tag),
    };
    buf[..2].copy_from_slice(&[status, shown]);
    status == STATUS_SUCCESS
}

/// Bulk-IN transfer length for `n` data bytes: header + data + alignment to 4.
const fn wire_len(n: usize) -> usize {
    (HEADER + n + 3) & !3
}

#[cfg(test)]
mod tests;
