//! SCPI / IEEE 488.2 command engine of the HDS307S app; `no_std`, no allocation, no device access
//! of its own. A transport (USBTMC, debug console) hands in one program message and gets the
//! response bytes through `Output`. Main types: `Scpi` (`execute`, `resume`), `ScpiSession` (the
//! engine shared by the transports, with the overflow rule), `Device` (the instrument the command
//! tree runs on; its IEEE 488.2 common commands are the trait `Common`), `Node` tables (the
//! command tree, defined by the app in `app/src/scpi_tree/`), `Params` / `Param`, `Error` /
//! `ErrorQueue`. The command set follows the SCPI reference of the original firmware. Host tests
//! (cwd `mcu/`): `cargo test -p scpi --target x86_64-unknown-linux-gnu`.
#![no_std]
#![forbid(unsafe_code)]

#[cfg(any(test, feature = "test-support"))]
extern crate std;

use core::fmt::{self, Write};

mod error;
mod params;
mod session;
pub use error::{Error, ErrorQueue, Queued, Stop};
pub use params::{Dec, Param, Params, Scale, cmp_pow10, definite_block_len};
pub use session::{Reply, ScpiSession, Transport};

/// ESR bits (IEEE 488.2 11.5.1).
pub const ESR_OPC: u8 = 1 << 0;
pub const ESR_QYE: u8 = 1 << 2;
pub const ESR_DDE: u8 = 1 << 3;
pub const ESR_EXE: u8 = 1 << 4;
pub const ESR_CME: u8 = 1 << 5;
/// Power on: the register starts with it, so the first `*ESR?` of a program shows a restart.
pub const ESR_PON: u8 = 1 << 7;
/// Status byte bits (IEEE 488.2 11.2.2; EAV = SCPI 1999 9.1).
pub const STB_EAV: u8 = 1 << 2;
pub const STB_MAV: u8 = 1 << 4;
pub const STB_ESB: u8 = 1 << 5;
pub const STB_RQS: u8 = 1 << 6;

/// The transport's response sink: bytes, not text (binary replies). `Full` = no room; the message
/// is dropped.
pub trait Output {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Full>;
    /// Bytes `write_bytes` still takes (a handler whose reply exceeds the transport buffer suspends
    /// before it is full and continues once the partial reply left: `Response::room`). Default:
    /// unbounded.
    fn room(&self) -> usize {
        usize::MAX
    }
    /// The bytes written since the sink's start (older unsent output may be in front).
    fn written(&mut self) -> &mut [u8];
    /// Back to the first `len` bytes of `written`.
    fn truncate(&mut self, len: usize);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Full;

/// What a handler gets besides the device: its parameters and the error queue (`:SYSTem:ERRor?`).
pub struct Call<'a> {
    pub params: Params<'a>,
    pub errors: ErrorPop<'a>,
}

/// The pop-only view of the error queue a handler gets: errors enter through `Scpi::push_error`,
/// which also sets the ESR bit of their class.
pub struct ErrorPop<'a>(&'a mut ErrorQueue);

impl ErrorPop<'_> {
    /// Oldest error, or 'No error'.
    pub fn pop(&mut self) -> Queued {
        self.0.pop()
    }
}

/// Handler of a command (set) form. Take every parameter (or call `params.done()`) before changing
/// the device: leftover items are -108 after the handler ran.
pub type SetFn<D> = for<'v> fn(&mut <D as Device>::Run<'v>, &mut Call) -> Result<(), Error>;
/// Handler of a query form: writes the response data (no separators, no terminator) with `write!`
/// or `bytes()`. A failed write may be returned with `?` (fmt::Error -> -400); the engine sees the
/// overflow itself.
pub type QueryFn<D> =
    for<'v> fn(&mut <D as Device>::Run<'v>, &mut Call, &mut Response) -> Result<(), Error>;

/// Ready query handler for `:SYSTem:ERRor[:NEXT]?`: oldest error, or `0,"No error"`.
pub fn system_error_next<D: Device>(
    _: &mut D::Run<'_>,
    call: &mut Call,
    out: &mut Response,
) -> Result<(), Error> {
    call.params.done()?;
    let Queued { error, word } = call.errors.pop();
    let code = error.code();
    let sign = if code < 0 { "-" } else { "" };
    write!(out, "{sign}{},\"{}", u32::from(code.unsigned_abs()), error.message())?;
    if let Some(word) = word {
        write!(out, " {:04x}", u32::from(word))?;
    }
    write!(out, "\"")?;
    Ok(())
}

/// One keyword of the command tree. `keyword` uses SCPI notation: the capital letters (and digits)
/// form the short form.
pub struct Node<D: Device> {
    pub keyword: &'static str,
    pub item: D::Item,
}

/// What a node does: the forms it has and their handlers. A device whose nodes differ only in a
/// value (a channel, a setting) keeps that value here and gives those nodes one handler.
pub trait Item<D: Device>: Sync {
    /// The keywords below this node; a node may have them beside forms of its own.
    fn children(&self) -> &'static [Node<D>] {
        &[]
    }
    /// The node has this form; a header in a form its node does not have is undefined (-113).
    fn has(&self, query: bool) -> bool;
    /// Runs the command form, as a `SetFn`; called only if the node has it.
    fn set(&self, run: &mut D::Run<'_>, call: &mut Call) -> Result<(), Error>;
    /// Runs the query form, as a `QueryFn` that may also suspend its message; called only if the
    /// node has it.
    fn query(&self, run: &mut D::Run<'_>, call: &mut Call, out: &mut Response) -> Result<(), Stop>;
}

/// The handlers of one node.
pub struct Handlers<D: Device> {
    pub set: Option<SetFn<D>>,
    pub query: Option<QueryFn<D>>,
}

impl<D: Device> Item<D> for Handlers<D> {
    fn has(&self, query: bool) -> bool {
        if query { self.query.is_some() } else { self.set.is_some() }
    }

    fn set(&self, run: &mut D::Run<'_>, call: &mut Call) -> Result<(), Error> {
        self.set.ok_or(Error::UNDEFINED_HEADER)?(run, call)
    }

    fn query(&self, run: &mut D::Run<'_>, call: &mut Call, out: &mut Response) -> Result<(), Stop> {
        Ok(self.query.ok_or(Error::UNDEFINED_HEADER)?(run, call, out)?)
    }
}

/// A command tree's device. `Run<'v>` = what the handlers (and the common commands) get for one
/// engine run (execute / resume): built by the caller around the run, it may borrow the caller's
/// state for that run only (a safe read view). A device without borrows: `type Run<'v> = Self`.
pub trait Device: Sized + 'static {
    type Run<'v>: Common;
    /// What its nodes do (`Handlers<Self>` when every node has its own handlers).
    type Item: Item<Self>;
}

/// The instrument side of the IEEE 488.2 common commands (on a run's device, `Device::Run`).
pub trait Common {
    /// `*IDN?` response: manufacturer,model,serial,version.
    fn identify(&mut self, out: &mut dyn Write) -> fmt::Result;
    /// `*RST`: default settings.
    fn reset(&mut self);
    /// `*TST?`: 0 = passed.
    fn self_test(&mut self) -> u32 {
        0
    }
    /// `*TRG`: one trigger (a device without a triggerable function: -113, as any undefined
    /// header).
    fn trigger(&mut self) -> Result<(), Error> {
        Err(Error::UNDEFINED_HEADER)
    }
}

/// The command engine over a command tree.
///
/// Program message = units separated by ';'. A unit is a common command (`*IDN?`) or a header path
/// of keywords separated by ':' (leading ':' = from the root; without it the path continues at the
/// parent of the previous unit's leaf, SCPI 1999 6.2.4 compound rule, set by the parsed header
/// whatever the handler returns; common commands leave that path unchanged), optional '?', then
/// parameters after whitespace, separated by ','. A '\n' outside a string or block ends a program
/// message (488.2 7.5): the path returns to the root. Keyword match: the short form (leading
/// capitals + digits of the table keyword) or the long form, case-insensitive.
///
/// Responses: text responses of one message are joined by ';' and the message ends with '\n'. A
/// handler that calls `Response::raw()` before writing (binary replies such as a length prefix +
/// samples) gets no ';' before it and no '\n' after it when it is the last response. On `Err` from
/// `execute` (transport full) the transport discards the partial output.
///
/// Parameters: numbers, character data (mnemonics), strings ("..." / '...', doubled quote = one
/// quote) and definite arbitrary blocks `#<n><len><bytes>`; an indefinite (`#0`), truncated or bare
/// `#` block is error -161. Errors go to a 16-entry queue (overflow: the newest entry becomes -350)
/// and set the ESR bit of their class. Status byte (488.2 11.2): EAV bit 2 (error queue not empty),
/// MAV bit 4 (from the transport), ESB bit 5, RQS bit 6.
pub struct Scpi<D: Device> {
    tree: &'static [Node<D>],
    /// The suspended message: the transport it came from (it keeps the message and the partial
    /// response) and the unit that suspended (`Stop::Suspended`).
    suspended: Option<(Transport, ResumeAt<D>)>,
    pub(crate) errors: ErrorQueue,
    esr: u8,
    ese: u8,
    sre: u8,
}

/// The response message of one `execute`. Implements `fmt::Write` for text; `bytes()` for binary
/// data.
pub struct Response<'a> {
    out: &'a mut dyn Output,
    /// The previous response is text (a ';' goes before the next text response, '\n' after the
    /// last).
    last_text: bool,
    /// An earlier response of this message (text or binary) is queued: the MAV of `*STB?`.
    answered: bool,
    /// The current response has not written yet and owes the ';' before its first byte.
    separator_due: bool,
    raw: bool,
    failed: bool,
    /// The current response wrote bytes (a handler suspending after a partial reply continues it:
    /// no second ';').
    wrote: bool,
}

/// The state of a `Response` before a part that may not fit (`Response::mark`).
pub struct Mark {
    len: usize,
    separator_due: bool,
    wrote: bool,
}

impl Response<'_> {
    /// The place `rollback` returns to.
    pub fn mark(&mut self) -> Mark {
        Mark { len: self.out.written().len(), separator_due: self.separator_due, wrote: self.wrote }
    }

    /// Drops everything written since `mark`, a write that finds no room included.
    pub fn rollback(&mut self, mark: Mark) {
        self.out.truncate(mark.len);
        (self.separator_due, self.wrote, self.failed) = (mark.separator_due, mark.wrote, false);
    }

    /// A raw response: what `body` writes, its length as 4 bytes (little-endian) ahead of it.
    /// A body that fails with room left leaves no byte: the query ends like a failed text query.
    pub fn counted(
        &mut self,
        body: impl FnOnce(&mut Self) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let before = self.mark();
        self.raw();
        let at = before.len;
        self.bytes(&[0; 4])?;
        if let Err(error) = body(self) {
            if !self.failed {
                self.rollback(before);
                self.raw = false;
            }
            return Err(error);
        }
        if let Some((length, data)) =
            self.out.written().get_mut(at..).and_then(<[u8]>::split_first_chunk_mut)
        {
            *length = (data.len() as u32).to_le_bytes();
        }
        Ok(())
    }

    /// Bytes the next write takes (the owed ';' counted); usize::MAX on an unbounded transport.
    pub fn room(&self) -> usize {
        self.out.room().saturating_sub(usize::from(self.separator_due))
    }

    /// Marks the current response as raw (binary, no ';' before it, no '\n' after it).
    /// Call before the first write.
    pub fn raw(&mut self) {
        self.separator_due = false;
        self.raw = true;
    }

    /// Writes response bytes.
    pub fn bytes(&mut self, b: &[u8]) -> Result<(), Error> {
        self.put(b).map_err(|_| Error::QUERY)
    }

    fn put(&mut self, b: &[u8]) -> Result<(), Full> {
        if self.failed {
            return Err(Full);
        }
        if core::mem::take(&mut self.separator_due) {
            self.send(b";")?;
        }
        self.send(b)?;
        self.wrote = true;
        Ok(())
    }

    fn send(&mut self, b: &[u8]) -> Result<(), Full> {
        let r = self.out.write_bytes(b);
        self.failed |= r.is_err();
        r
    }

    fn begin(&mut self) {
        self.separator_due = self.last_text;
        self.raw = false;
        self.wrote = false;
    }

    fn end(&mut self) {
        // A text response that wrote nothing, a failed query's too, keeps its empty place: a
        // program that splits the reply at ';' gives each answer to its own query.
        self.separator_due = false;
        self.last_text = !self.raw;
        self.answered |= self.wrote || !self.raw;
    }
}

impl Write for Response<'_> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.put(s.as_bytes()).map_err(|_| fmt::Error)
    }
}

/// SCPI keyword match: `input` equals the long form or the short form of `pattern`, ignoring case.
pub fn keyword_matches(pattern: &str, input: &str) -> bool {
    let short_len =
        pattern.bytes().take_while(|b| b.is_ascii_uppercase() || b.is_ascii_digit()).count();
    // A keyword like "CH1" is all short form; trailing digits after lower case ("MEASurement2") are
    // not used by the tree.
    input.eq_ignore_ascii_case(pattern)
        || pattern.get(..short_len).is_some_and(|short| input.eq_ignore_ascii_case(short))
}

impl<D: Device> Scpi<D> {
    pub const fn new(tree: &'static [Node<D>]) -> Self {
        Scpi { tree, suspended: None, errors: ErrorQueue::new(), esr: ESR_PON, ese: 0, sre: 0 }
    }

    pub fn push_error(&mut self, error: Error) {
        self.push_queued(Queued { error, word: None });
    }

    pub fn push_queued(&mut self, e: Queued) {
        self.esr |= e.error.esr_bit();
        self.errors.push(e);
    }

    /// Event status register (not cleared; `*ESR?` clears).
    #[cfg(test)]
    pub fn esr(&self) -> u8 {
        self.esr
    }

    /// Status byte for `*STB?` and USB488 READ_STATUS_BYTE; `mav` = the transport holds an unread
    /// response.
    pub fn status_byte(&self, mav: bool) -> u8 {
        let mut stb = 0;
        if !self.errors.is_empty() {
            stb |= STB_EAV;
        }
        if mav {
            stb |= STB_MAV;
        }
        if self.esr & self.ese != 0 {
            stb |= STB_ESB;
        }
        if stb & self.sre & !STB_RQS != 0 {
            stb |= STB_RQS;
        }
        stb
    }

    /// Device clear (USBTMC INITIATE_CLEAR, 488.2 5.8): input/output state of the transport is
    /// dropped by the transport; a suspended message is dropped here (the fw ends the read-out it
    /// waits for).
    pub fn device_clear(&mut self) {
        self.suspended = None;
    }

    /// The transport whose message is suspended (`Run::Suspended`), until `resume` completes it or
    /// `device_clear` drops it.
    pub fn owner(&self) -> Option<Transport> {
        self.suspended.as_ref().map(|(from, _)| *from)
    }

    /// Executes one program message of `from`. Err only when `out` is full (the transport drops the
    /// partial output; a suspension is dropped with it). `Run::Suspended`: a handler waits for fw
    /// data, call `resume` with the same message and output once it is there.
    pub fn execute(
        &mut self,
        from: Transport,
        device: &mut D::Run<'_>,
        message: &[u8],
        out: &mut dyn Output,
    ) -> Result<Run, Full> {
        self.suspended = None;
        let start = ResumeAt { offset: 0, base: self.tree, last_text: false, answered: false };
        self.run(from, device, message, out, start)
    }

    /// Continues a suspended message at the unit that suspended (that unit runs again). Without a
    /// suspension: `Run::Complete`, nothing written.
    pub fn resume(
        &mut self,
        device: &mut D::Run<'_>,
        message: &[u8],
        out: &mut dyn Output,
    ) -> Result<Run, Full> {
        match self.suspended.take() {
            Some((from, at)) if at.offset <= message.len() => {
                self.run(from, device, message, out, at)
            }
            _ => Ok(Run::Complete),
        }
    }

    fn run(
        &mut self,
        from: Transport,
        device: &mut D::Run<'_>,
        message: &[u8],
        out: &mut dyn Output,
        at: ResumeAt<D>,
    ) -> Result<Run, Full> {
        let mut responses = Response {
            out,
            last_text: at.last_text,
            answered: at.answered,
            separator_due: false,
            raw: false,
            failed: false,
            wrote: false,
        };
        // Children list where a relative header starts (compound rule).
        let mut base: &'static [Node<D>] = at.base;
        let mut rest = &message[at.offset..];
        let mut skip_to_terminator = false;
        loop {
            let (unit, next, terminator) = split_unit(rest);
            let unit = unit.trim_ascii_start();
            if !unit.is_empty() && !skip_to_terminator {
                // a suspending handler that wrote nothing re-runs as if it came first; one that
                // wrote part of its reply (the transport sends it meanwhile) continues it without a
                // second ';'
                let mut here = ResumeAt {
                    offset: message.len() - rest.len(),
                    base,
                    last_text: responses.last_text,
                    answered: responses.answered,
                };
                match self.unit(device, unit, &mut base, &mut responses) {
                    Ok(()) => {}
                    Err(UnitError::Stop(Stop::Suspended)) => {
                        here.last_text &= !responses.wrote;
                        self.suspended = Some((from, here));
                        return Ok(Run::Suspended);
                    }
                    Err(UnitError::Stop(Stop::Error(e))) => {
                        self.push_error(e);
                        // IEEE 488.2 6.1.6.1.3: after a command error the rest of the message is
                        // not executed.
                        if e.is_command_error() {
                            skip_to_terminator = true;
                        }
                    }
                    Err(UnitError::Out) => return Err(Full),
                }
                if responses.failed {
                    return Err(Full);
                }
            }
            if terminator {
                self.end_message(&mut responses)?;
                base = self.tree;
                skip_to_terminator = false;
            }
            match next {
                Some(n) => rest = n,
                None => break,
            }
        }
        self.end_message(&mut responses)?;
        Ok(Run::Complete)
    }

    /// Ends one program message: '\n' after the last response when that is text.
    fn end_message(&self, responses: &mut Response) -> Result<(), Full> {
        if responses.last_text {
            responses.send(b"\n")?;
        }
        responses.last_text = false;
        responses.answered = false;
        Ok(())
    }

    /// One message unit. `base` is updated as soon as the header resolves (before the handler
    /// runs).
    fn unit(
        &mut self,
        device: &mut D::Run<'_>,
        unit: &[u8],
        base: &mut &'static [Node<D>],
        responses: &mut Response,
    ) -> Result<(), UnitError> {
        let header_len = unit.iter().position(|b| b.is_ascii_whitespace()).unwrap_or(unit.len());
        let header = core::str::from_utf8(&unit[..header_len]).map_err(|_| Error::SYNTAX)?;
        let params = Params::parse(&unit[header_len..])?;
        let (header, query) = match header.strip_suffix('?') {
            Some(h) => (h, true),
            None => (header, false),
        };
        if let Some(common) = header.strip_prefix('*') {
            return self.common(device, common, query, &params, responses);
        }
        let (mut list, path) = match header.strip_prefix(':') {
            Some(p) => (self.tree, p),
            None => (*base, header),
        };
        if path.is_empty() {
            return Err(Error::COMMAND_HEADER.into());
        }
        let mut node: Option<&'static Node<D>> = None;
        let mut parent_list = list;
        for keyword in path.split(':') {
            if keyword.is_empty()
                || !keyword.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            {
                return Err(Error::COMMAND_HEADER.into());
            }
            let found = list
                .iter()
                .find(|n| keyword_matches(n.keyword, keyword))
                .ok_or(Error::UNDEFINED_HEADER)?;
            parent_list = list;
            list = found.item.children();
            node = Some(found);
        }
        let node = node.ok_or(Error::UNDEFINED_HEADER)?;
        if !node.item.has(query) {
            return Err(Error::UNDEFINED_HEADER.into());
        }
        // SCPI 1999 6.2.4: the next relative header starts here, whatever the handler returns.
        *base = parent_list;
        let mut call = Call { params, errors: ErrorPop(&mut self.errors) };
        if query {
            responses.begin();
            let r = node.item.query(device, &mut call, responses);
            responses.end();
            if responses.failed {
                return Err(UnitError::Out);
            }
            r?;
        } else {
            node.item.set(device, &mut call)?;
        }
        call.params.done()?;
        Ok(())
    }

    fn common(
        &mut self,
        device: &mut D::Run<'_>,
        name: &str,
        query: bool,
        params: &Params,
        responses: &mut Response,
    ) -> Result<(), UnitError> {
        let (.., command) = COMMON_COMMANDS
            .iter()
            .find(|(known, is_query, _)| *is_query == query && known.eq_ignore_ascii_case(name))
            .ok_or(Error::UNDEFINED_HEADER)?;
        let mut params = *params;
        let mut mask = 0;
        if matches!(command, CommonCommand::SetEse | CommonCommand::SetSre) {
            mask = params.integer()?;
        }
        // before anything executes
        params.done()?;
        let mask = u8::try_from(mask).map_err(|_| Error::DATA_OUT_OF_RANGE)?;
        let value = match command {
            CommonCommand::SetEse => {
                self.ese = mask;
                return Ok(());
            }
            CommonCommand::SetSre => {
                // bit 6 (RQS) of the SRE is ignored (488.2 11.3.2.3)
                self.sre = mask & !STB_RQS;
                return Ok(());
            }
            CommonCommand::Reset => {
                device.reset();
                return Ok(());
            }
            CommonCommand::Trigger => return Ok(device.trigger()?),
            CommonCommand::ClearStatus => {
                self.errors.clear();
                self.esr = 0;
                return Ok(());
            }
            CommonCommand::SetComplete => {
                self.esr |= ESR_OPC;
                return Ok(());
            }
            // commands execute sequentially: nothing pending to wait for
            CommonCommand::Wait => return Ok(()),
            CommonCommand::Identify => {
                responses.begin();
                let r = device.identify(responses);
                responses.end();
                return r.map_err(|_| UnitError::Out);
            }
            CommonCommand::EventStatus => u32::from(core::mem::take(&mut self.esr)),
            CommonCommand::Ese => u32::from(self.ese),
            CommonCommand::Sre => u32::from(self.sre),
            // an answer of this message in front of this one waits in the output queue
            CommonCommand::StatusByte => u32::from(self.status_byte(responses.answered)),
            CommonCommand::Complete => 1,
            CommonCommand::SelfTest => device.self_test(),
        };
        responses.begin();
        let r = write!(responses, "{value}");
        responses.end();
        r.map_err(|_| UnitError::Out)
    }
}

/// The common commands (IEEE 488.2) of every device.
#[derive(Clone, Copy)]
enum CommonCommand {
    SetEse,
    SetSre,
    Reset,
    Trigger,
    ClearStatus,
    SetComplete,
    Wait,
    Identify,
    EventStatus,
    Ese,
    Sre,
    StatusByte,
    Complete,
    SelfTest,
}

/// Name behind the `*`, true for the query form.
const COMMON_COMMANDS: [(&str, bool, CommonCommand); 14] = [
    ("ESE", false, CommonCommand::SetEse),
    ("SRE", false, CommonCommand::SetSre),
    ("RST", false, CommonCommand::Reset),
    ("TRG", false, CommonCommand::Trigger),
    ("CLS", false, CommonCommand::ClearStatus),
    ("OPC", false, CommonCommand::SetComplete),
    ("WAI", false, CommonCommand::Wait),
    ("IDN", true, CommonCommand::Identify),
    ("ESR", true, CommonCommand::EventStatus),
    ("ESE", true, CommonCommand::Ese),
    ("SRE", true, CommonCommand::Sre),
    ("STB", true, CommonCommand::StatusByte),
    ("OPC", true, CommonCommand::Complete),
    ("TST", true, CommonCommand::SelfTest),
];

/// What `execute` / `resume` did with the message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Run {
    Complete,
    /// A query returned `Stop::Suspended`: the message continues with `resume`.
    Suspended,
}

/// Engine state at the start of a unit (the resume point of a suspended message).
struct ResumeAt<D: Device> {
    offset: usize,
    base: &'static [Node<D>],
    last_text: bool,
    answered: bool,
}

enum UnitError {
    Stop(Stop),
    Out,
}

impl<E: Into<Stop>> From<E> for UnitError {
    fn from(e: E) -> Self {
        UnitError::Stop(e.into())
    }
}

/// Splits at the first ';' or '\n' outside quotes and outside a definite block. A '#' that starts
/// no complete block and no `#H`/`#Q`/`#B` number ends the scan: the rest of the message is one
/// unit (it gets -161 and nothing of it runs). Returns (unit, rest after the separator, whether
/// that separator is '\n').
#[expect(
    clippy::match_same_arms,
    reason = "the arms stay apart: each names its own case of the table, so a later change of one case does not silently change the other"
)]
fn split_unit(message: &[u8]) -> (&[u8], Option<&[u8]>, bool) {
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < message.len() {
        let b = message[i];
        match quote {
            Some(q) if b == q => quote = None,
            Some(_) => {}
            None if b == b'"' || b == b'\'' => quote = Some(b),
            None if b == b'#' => {
                if let Some(len) = params::definite_block_len(&message[i..]) {
                    i += len;
                    continue;
                }
                // `#0` (indefinite block: ends with the transfer), a cut or malformed block, a bare
                // '#': -161 and the rest of the transfer is that block's payload, not commands.
                // `#H` `#Q` `#B` are numbers.
                if !matches!(message.get(i + 1), Some(b'H' | b'h' | b'Q' | b'q' | b'B' | b'b')) {
                    return (message, None, false);
                }
            }
            None if b == b';' || b == b'\n' => {
                return (&message[..i], Some(&message[i + 1..]), b == b'\n');
            }
            None => {}
        }
        i += 1;
    }
    (message, None, false)
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;
#[cfg(test)]
mod tests;
