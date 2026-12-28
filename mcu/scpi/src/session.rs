//! One engine, several transports (fw: USBTMC and the CDC console's `SCPI <msg>` lines): the
//! refusal while a message is suspended and the output overflow rule live here once. Host tests:
//! tests/session.rs (session_*).

use crate::{Device, Error, Full, Output, Queued, Run, Scpi};

/// The transport a message came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    Usbtmc,
    Cdc,
}

/// A transport's response sink of one engine run (`execute` / `resume`).
pub trait Reply: Output {
    /// The run overflowed (`Full`): drop the output by the transport's rule and end the reply with
    /// the failed query's empty line (seen on the device: an empty response made the waiting read
    /// end with nothing and queued -420).
    fn overflowed(&mut self);
}

/// The engine shared by the transports: while the message of one is suspended (`owner`), no message
/// of any transport starts.
pub struct ScpiSession<D: Device> {
    pub(crate) engine: Scpi<D>,
}

impl<D: Device> ScpiSession<D> {
    pub fn new(engine: Scpi<D>) -> Self {
        ScpiSession { engine }
    }

    /// The transport whose message is suspended (it alone resumes it).
    pub fn owner(&self) -> Option<Transport> {
        self.engine.owner()
    }

    /// A message is suspended: no message starts (USBTMC holds its request, the console refuses its
    /// line).
    pub fn busy(&self) -> bool {
        self.owner().is_some()
    }

    pub fn push_error(&mut self, e: Error) {
        self.engine.push_error(e);
    }

    /// An error whose text ends with a value.
    pub fn push_queued(&mut self, e: Queued) {
        self.engine.push_queued(e);
    }

    pub fn status_byte(&self, mav: bool) -> u8 {
        self.engine.status_byte(mav)
    }

    /// Executes a message of `from`. None = refused, nothing ran: a message (either transport's) is
    /// suspended. `Run::Suspended` makes `from` the owner; an overflow ends the message (`end`).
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
        let r = self.engine.execute(from, device, message, out);
        Some(self.end(r, out))
    }

    /// Continues the owner's suspended message (`message` and `out` are the owner's). Without an
    /// owner: Complete, nothing runs.
    pub fn resume(&mut self, device: &mut D::Run<'_>, message: &[u8], out: &mut dyn Reply) -> Run {
        let r = self.engine.resume(device, message, out);
        self.end(r, out)
    }

    /// Device clear of `from` (USBTMC INITIATE_CLEAR, or the transport dropped the owner's message:
    /// USB reset). Drops the suspension only if `from` owns it: another transport's suspended
    /// message is not this one's to drop.
    pub fn device_clear(&mut self, from: Transport) {
        if self.owner() == Some(from) {
            self.engine.device_clear();
        }
    }

    /// The one overflow rule of a run: the message ends, the transport drops its output + empty
    /// line, -400 is queued. The engine keeps no suspension of a run that overflowed.
    fn end(&mut self, r: Result<Run, Full>, out: &mut dyn Reply) -> Run {
        r.unwrap_or_else(|Full| {
            out.overflowed();
            self.engine.push_error(Error::QUERY);
            Run::Complete
        })
    }
}
