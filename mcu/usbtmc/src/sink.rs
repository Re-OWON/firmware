//! `Sink`: the response writer a message gets while it executes.

/// The output buffer takes no more: nothing of the write is appended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Full;

/// The response buffer while a message executes (`Tmc::respond`).
pub struct Sink<'a> {
    pub(crate) output: &'a mut [u8],
    pub(crate) len: &'a mut usize,
    /// Output bytes a flush already handed to the host (before this run; never withdrawn).
    pub(crate) start: usize,
}

impl Sink<'_> {
    /// Appends response bytes.
    pub fn write(&mut self, bytes: &[u8]) -> Result<(), Full> {
        let end =
            self.len.checked_add(bytes.len()).filter(|&e| e <= self.output.len()).ok_or(Full)?;
        self.output[*self.len..end].copy_from_slice(bytes);
        *self.len = end;
        Ok(())
    }

    /// Drops what this message wrote so far (the glue then writes its failure reply, e.g. SCPI's
    /// empty line).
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
