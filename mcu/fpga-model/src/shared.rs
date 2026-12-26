//! A register file shared by reference: `&Shared<B>` is a bus, so a test keeps reading and changing
//! the model (its log, `written`, the behaviour's fields through `borrow()` / `borrow_mut()`) while
//! the code under test holds the bus, e.g. inside a wait closure that advances the model's time
//! between two bus accesses.
use crate::{Behaviour, RegFile};
use regs::Bus;
use std::cell::RefCell;
use std::ops::Deref;

pub struct Shared<B: Behaviour>(pub RefCell<RegFile<B>>);

impl<B: Behaviour> Shared<B> {
    pub fn with(rows: B) -> Self {
        Shared(RefCell::new(RegFile::with(rows)))
    }
}

impl<B: Behaviour> Deref for Shared<B> {
    type Target = RefCell<RegFile<B>>;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Each access borrows the register file for itself only (a test's borrow held across a bus call
/// panics: a test bug).
impl<B: Behaviour> Bus for &Shared<B> {
    fn write_raw(&mut self, reg: u8, value: u16) {
        self.0.borrow_mut().write_raw(reg, value);
    }
    fn read_raw(&mut self, reg: u8) -> u16 {
        self.0.borrow_mut().read_raw(reg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_bus_logs_into_the_file() {
        let s = Shared::with(crate::Answers::new(&[(regs::addr::SHOT_READY, 1)]));
        (&s).set(regs::BACKLIGHT, 9);
        assert_eq!((&s).read_row(regs::SHOT_READY), 1);
        assert_eq!(s.borrow().writes(), [(regs::addr::BACKLIGHT, 9)]);
    }
}
