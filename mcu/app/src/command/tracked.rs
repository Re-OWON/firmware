//! `Tracked`: a value that marks its write accesses.
use core::ops::{Deref, DerefMut};

/// A value whose every mutable access marks a change, so no setter can forget to report one.
/// The mark says "maybe changed": a write access that leaves the value as it is sets it too.
pub(crate) struct Tracked<T> {
    value: T,
    changed: bool,
}

impl<T> Tracked<T> {
    /// A new value is a change.
    pub(crate) const fn new(value: T) -> Tracked<T> {
        Tracked { value, changed: true }
    }

    /// A write access came since the last call.
    pub(crate) const fn take_changed(&mut self) -> bool {
        core::mem::replace(&mut self.changed, false)
    }
}

impl<T> Deref for Tracked<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

impl<T> DerefMut for Tracked<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.changed = true;
        &mut self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_write_access_is_a_change_and_a_read_is_none() {
        let mut t = Tracked::new((1u8, 2u8));
        assert!(t.take_changed(), "a new value");
        assert_eq!((t.0, t.take_changed()), (1, false));
        t.1 = 3;
        assert_eq!((t.take_changed(), t.take_changed()), (true, false));
        *t = (4, 5);
        assert!(t.take_changed());
    }
}
