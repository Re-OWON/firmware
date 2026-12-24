//! One engine, several transports (fw: USBTMC and the CDC console's `SCPI <msg>` lines): the owner of a suspended
//! message and the output overflow rule live here once. Host tests: tests.rs (session_*).

use crate::{Device, Error, Full, Output, Run, Scpi};

/// The transport a message came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Usbtmc,
    Cdc,
}

/// A transport's response sink of one engine run (`execute` / `resume`).
pub trait Reply: Output {
    /// The run overflowed (`Full`): drop the output by the transport's rule and end the reply with the failed query's
    /// empty line (seen on the device: an empty response made the waiting read end with nothing and queued -420).
    fn overflowed(&mut self);
}

/// The engine plus the transport that owns its suspended message. Invariant: `owner` is Some exactly while the
/// engine holds a suspended message; while it is Some no message of any transport starts.
pub struct ScpiSession<D: Device> {
    pub(crate) engine: Scpi<D>,
    owner: Option<Transport>,
}

impl<D: Device> ScpiSession<D> {
    pub fn new(engine: Scpi<D>) -> Self {
        ScpiSession { engine, owner: None }
    }

    /// The transport whose message is suspended (it alone resumes it).
    pub fn owner(&self) -> Option<Transport> {
        self.owner
    }

    /// A message is suspended: no message starts (USBTMC holds its request, the console refuses its line).
    pub fn busy(&self) -> bool {
        self.owner.is_some()
    }

    pub fn push_error(&mut self, e: Error) {
        self.engine.push_error(e);
    }

    pub fn status_byte(&self, mav: bool) -> u8 {
        self.engine.status_byte(mav)
    }

    /// Executes a message of `from`. None = refused, nothing ran: a message (either transport's) is suspended.
    /// `Run::Suspended` makes `from` the owner; an overflow ends the message (`end`).
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn execute(
        &mut self,
        from: Transport,
        device: &mut D::Run<'_>,
        message: &[u8],
        out: &mut dyn Reply,
    ) -> Option<Run> {
        if self.busy() {
            return None;
        }
        let r = self.engine.execute(device, message, out);
        Some(self.end(from, r, out))
    }

    /// Continues the owner's suspended message (`message` and `out` are the owner's). Without an owner: Complete,
    /// nothing runs.
    #[cfg_attr(target_os = "none", optimize(size))] // slow zone = cold, size
    pub fn resume(&mut self, device: &mut D::Run<'_>, message: &[u8], out: &mut dyn Reply) -> Run {
        let Some(owner) = self.owner else { return Run::Complete };
        let r = self.engine.resume(device, message, out);
        self.end(owner, r, out)
    }

    /// Device clear of `from` (USBTMC INITIATE_CLEAR, or the transport dropped the owner's message: USB reset).
    /// Drops the suspension only if `from` owns it: another transport's suspended message is not this one's to drop.
    pub fn device_clear(&mut self, from: Transport) {
        if self.owner.map_or(true, |o| o == from) {
            self.engine.device_clear();
            self.owner = None;
        }
    }

    /// The one overflow / owner mapping of a run: Suspended keeps `from` as owner; Complete and an overflow end the
    /// message (overflow: the transport drops its output + empty line, -400 queued) and leave no suspension.
    fn end(&mut self, from: Transport, r: Result<Run, Full>, out: &mut dyn Reply) -> Run {
        match r {
            Ok(Run::Suspended) => {
                self.owner = Some(from);
                Run::Suspended
            }
            Ok(Run::Complete) | Err(Full) => {
                if r.is_err() {
                    out.overflowed();
                    self.engine.push_error(Error::QUERY);
                }
                self.engine.device_clear(); // no owner = no suspension (a no-op unless the engine kept one)
                self.owner = None;
                Run::Complete
            }
        }
    }
}
