//! ScpiSession: suspend owner and the one overflow rule. Uses the test tree of tests.rs.

use super::*;

/// Reply of the session tests: both fw overflow rules (fw/src/tmc.rs ResponseOut: the whole
/// response buffer is cleared = mark 0; fw cdc_tx::TxQueue::scpi_reply: back to the mark taken when
/// the run started), then the empty line.
struct Rsink {
    out: Sink,
    mark: usize,
}

impl Rsink {
    fn new(cap: usize) -> Self {
        Rsink { out: Sink(Vec::new(), cap), mark: 0 }
    }
    /// The CDC rule: this run may drop only what it writes after `mark`.
    fn at_mark(mut self) -> Self {
        self.mark = self.out.0.len();
        self
    }
}

impl Output for Rsink {
    fn write_bytes(&mut self, bytes: &[u8]) -> Result<(), Full> {
        self.out.write_bytes(bytes)
    }

    fn written(&mut self) -> &mut [u8] {
        self.out.written()
    }

    fn truncate(&mut self, len: usize) {
        self.out.truncate(len);
    }
}

impl Reply for Rsink {
    fn overflowed(&mut self) {
        self.out.0.truncate(self.mark);
        self.out.0.push(b'\n');
    }
}

struct Ts {
    s: ScpiSession<Dev>,
    d: Dev,
}

impl Ts {
    fn new() -> Self {
        Ts { s: ScpiSession::new(Scpi::new(&TREE)), d: Dev::default() }
    }
    fn errors(&mut self) -> Vec<i16> {
        let mut v = Vec::new();
        while !self.s.engine.errors.is_empty() {
            v.push(self.s.engine.errors.pop().error.code());
        }
        v
    }
}

/// A suspended message makes its transport the owner; the owner's resume that completes clears it.
#[test]
fn session_suspend_sets_and_clears_owner() {
    for from in [Transport::Usbtmc, Transport::Cdc] {
        let mut t = Ts::new();
        let msg = b":CH1:SCAL 2;:DATA:SLOW?";
        let mut out = Rsink::new(usize::MAX);
        assert_eq!(t.s.execute(from, &mut t.d, msg, &mut out), Some(Run::Suspended));
        assert_eq!((t.s.owner(), t.s.busy()), (Some(from), true));
        // not ready: still suspended, still the same owner
        assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Run::Suspended);
        assert_eq!(t.s.owner(), Some(from));
        t.d.ready = true;
        assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Run::Complete);
        assert_eq!((t.s.owner(), t.s.busy()), (None, false));
        assert_eq!(out.out.0, [2, 0, 0, 0, 7, 9]);
        // without an owner a resume runs nothing
        assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Run::Complete);
        assert_eq!(t.d.waits, 2);
    }
}

/// While a message is suspended no message starts, of either transport (fw: USBTMC holds its
/// request, the console answers "ERR SCPI busy"); nothing runs, nothing is written, the owner
/// stays.
#[test]
fn session_busy_refuses_every_transport() {
    let mut t = Ts::new();
    let mut out = Rsink::new(usize::MAX);
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"DATA:SLOW?", &mut out),
        Some(Run::Suspended)
    );
    for from in [Transport::Cdc, Transport::Usbtmc] {
        let mut other = Rsink::new(usize::MAX);
        assert_eq!(t.s.execute(from, &mut t.d, b"CH1:SCAL 7;SCAL?", &mut other), None);
        assert_eq!((other.out.0.len(), t.d.scale), (0, 0.0));
        assert_eq!(t.s.owner(), Some(Transport::Usbtmc));
    }
    t.d.ready = true;
    assert_eq!(t.s.resume(&mut t.d, b"DATA:SLOW?", &mut out), Run::Complete);
    let mut other = Rsink::new(usize::MAX);
    assert_eq!(
        t.s.execute(Transport::Cdc, &mut t.d, b"CH1:SCAL 7;SCAL?", &mut other),
        Some(Run::Complete)
    );
    assert_eq!(other.out.0, b"7\n");
}

/// Device clear drops the suspension only for its owner (fw: a USBTMC INITIATE_CLEAR leaves a CDC
/// message suspended); without a suspension it is harmless.
#[test]
fn session_device_clear_drops_only_own_suspension() {
    let mut t = Ts::new();
    let mut out = Rsink::new(usize::MAX);
    t.s.device_clear(Transport::Usbtmc);
    assert_eq!(t.s.owner(), None);
    assert_eq!(
        t.s.execute(Transport::Cdc, &mut t.d, b":DATA:SLOW?;:CH1:SCAL 5", &mut out),
        Some(Run::Suspended)
    );
    t.s.device_clear(Transport::Usbtmc);
    assert_eq!(t.s.owner(), Some(Transport::Cdc));
    t.s.device_clear(Transport::Cdc);
    assert_eq!((t.s.owner(), t.s.busy()), (None, false));
    // the dropped message does not continue: nothing written, the later unit never ran
    t.d.ready = true;
    assert_eq!(t.s.resume(&mut t.d, b":DATA:SLOW?;:CH1:SCAL 5", &mut out), Run::Complete);
    assert_eq!((out.out.0.len(), t.d.scale, t.d.waits), (0, 0.0, 1));
    // a USBTMC message: a CDC clear leaves it, its own clear drops it
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"DATA:SLOW?", &mut out),
        Some(Run::Complete)
    );
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"DATA:SLOW?", &mut out),
        Some(Run::Suspended)
    );
    t.s.device_clear(Transport::Cdc);
    assert_eq!(t.s.owner(), Some(Transport::Usbtmc));
    t.s.device_clear(Transport::Usbtmc);
    assert_eq!(t.s.owner(), None);
    assert_eq!(t.errors(), Vec::<i16>::new());
}

/// Overflow of an execute: the transport drops its output (its rule) and writes the empty line,
/// -400 is queued, the message ended (the outputs of the transport's `ended` + caller and the
/// console's inline copy).
#[test]
fn session_overflow_on_execute() {
    // USBTMC rule: the whole buffer
    let mut t = Ts::new();
    let mut out = Rsink::new(4);
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"CH1:SCAL 12.5;SCAL?;SCAL?", &mut out),
        Some(Run::Complete)
    );
    assert_eq!((out.out.0.as_slice(), t.s.owner()), (&b"\n"[..], None));
    assert_eq!(t.errors(), [-400]);
    // CDC rule: bytes queued before the run stay
    let mut out = Rsink::new(8);
    out.out.0.extend_from_slice(b"OLD");
    let mut out = out.at_mark();
    assert_eq!(
        t.s.execute(Transport::Cdc, &mut t.d, b"CH1:SCAL?;SCAL?", &mut out),
        Some(Run::Complete)
    );
    assert_eq!(out.out.0, b"OLD\n");
    assert_eq!(t.errors(), [-400]);
}

/// Overflow while resuming: the message ends, the owner is cleared, -400 queued; what the message
/// wrote before the resume's mark stays (CDC: sent during the wait).
#[test]
fn session_overflow_on_resume_clears_owner() {
    let mut t = Ts::new();
    let msg = b":CH1:SCAL?;:DATA:SLOW?;WAVE?";
    let mut out = Rsink::new(8);
    assert_eq!(t.s.execute(Transport::Cdc, &mut t.d, msg, &mut out), Some(Run::Suspended));
    assert_eq!(out.out.0, b"0");
    let mut out = out.at_mark();
    t.d.ready = true;
    assert_eq!(t.s.resume(&mut t.d, msg, &mut out), Run::Complete);
    assert_eq!((out.out.0.as_slice(), t.s.owner(), t.s.busy()), (&b"0\n"[..], None, false));
    assert_eq!(t.errors(), [-400]);
    // the next message runs
    let mut out = Rsink::new(usize::MAX);
    assert_eq!(
        t.s.execute(Transport::Usbtmc, &mut t.d, b"CH1:SCAL?", &mut out),
        Some(Run::Complete)
    );
}
