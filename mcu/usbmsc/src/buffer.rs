use core::borrow::BorrowMut;
use core::cmp::min;

pub struct Buffer<T: BorrowMut<[u8]>> {
    inner: T,
    rpos: usize, // next byte to read from
    wpos: usize, // next byte to write into
}

impl<T: BorrowMut<[u8]>> Buffer<T> {
    pub fn new(inner: T) -> Buffer<T> {
        Buffer { inner, rpos: 0, wpos: 0 }
    }

    pub fn available_read(&self) -> usize {
        self.wpos - self.rpos
    }

    fn available_write(&self) -> usize {
        self.inner.borrow().len() - self.wpos
    }

    /// Returns number of bytes actually written
    pub fn write(&mut self, data: &[u8]) -> usize {
        if self.available_write() < data.len() {
            self.shift();
        }
        let count = min(self.available_write(), data.len());
        let inner = self.inner.borrow_mut();
        inner[self.wpos..(self.wpos + count)].copy_from_slice(&data[..count]);
        self.wpos += count;
        debug_assert!(self.wpos <= inner.len());
        count
    }

    pub fn write_all<E>(
        &mut self,
        max_count: usize,
        overflow_err: E,
        f: impl FnOnce(&mut [u8]) -> Result<usize, E>,
    ) -> Result<usize, E> {
        if self.available_write() < max_count {
            self.shift();
            if self.available_write() < max_count {
                return Err(overflow_err);
            }
        }

        let inner = self.inner.borrow_mut();

        f(&mut inner[self.wpos..(self.wpos + max_count)]).map(|count| {
            let advance_by = min(count, inner.len() - self.wpos);
            self.wpos += advance_by;
            debug_assert!(self.wpos <= inner.len());
            advance_by
        })
    }

    pub fn read<E>(&mut self, f: impl FnOnce(&mut [u8]) -> Result<usize, E>) -> Result<usize, E> {
        let boundary = self.rpos + self.available_read();
        let inner = self.inner.borrow_mut();
        f(&mut inner[self.rpos..boundary]).map(|count| {
            let advance_by = min(count, self.available_read());
            self.rpos += advance_by;
            debug_assert!(self.rpos <= self.wpos);
            advance_by
        })
    }

    pub fn fill_up_to(&mut self, value: u8, up_to: usize) {
        if self.available_write() < up_to {
            self.shift();
        }
        let count = min(self.available_write(), up_to);
        let inner = self.inner.borrow_mut();
        inner[self.wpos..(self.wpos + count)].fill(value);
        self.wpos += count;
        debug_assert!(self.wpos <= inner.len());
    }

    pub fn clear(&mut self) {
        self.rpos = 0;
        self.wpos = 0;
    }

    /// The unread bytes move to the front, in steps of at most the gap before them: each step is a
    /// copy between separate ranges. `copy_within` would link `memmove`, 1.4 KB in the bootloader,
    /// which has no other use for it.
    fn shift(&mut self) {
        let (gap, unread) = (self.rpos, self.available_read());
        self.clear();
        while gap != 0 && self.wpos < unread {
            let count = min(gap, unread - self.wpos);
            let (front, back) = self.inner.borrow_mut()[self.wpos..].split_at_mut(gap);
            front[..count].copy_from_slice(&back[..count]);
            self.wpos += count;
        }
        self.wpos = unread;
    }
}

#[cfg(test)]
mod tests {
    use crate::buffer::Buffer;

    const DATA: [u8; 10] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

    #[test]
    fn write_when_space_available() {
        let mut buf = Buffer::new([0u8; 8]);
        assert_eq!(5, buf.write(&DATA[..5]));
        assert_eq!(5, buf.available_read());
        assert_eq!(3, buf.available_write());
    }

    #[test]
    fn write_shift() {
        let mut buf = Buffer::new([0u8; 10]);
        // write
        assert_eq!(8, buf.write(&DATA[..8]));
        assert_eq!(8, buf.available_read());
        assert_eq!(2, buf.available_write());

        // read some data
        assert_eq!(
            Ok::<usize, ()>(7),
            buf.read(|buf| {
                assert_eq!(8, buf.len());
                Ok(7)
            })
        );
        assert_eq!(1, buf.available_read());
        assert_eq!(2, buf.available_write());

        // write again
        assert_eq!(5, buf.write(&DATA[..5]));
        assert_eq!(6, buf.available_read());
        assert_eq!(4, buf.available_write());
        let unread = buf.read(|unread| {
            assert_eq!(unread, [7, 0, 1, 2, 3, 4], "the unread byte moved in front");
            Ok::<usize, ()>(unread.len())
        });
        assert_eq!(unread, Ok(6));
    }

    #[test]
    fn a_shift_by_less_than_the_unread_bytes_keeps_them() {
        for read in 0..=DATA.len() {
            let mut buf = Buffer::new([0u8; 10]);
            assert_eq!(10, buf.write(&DATA));
            assert_eq!(Ok::<usize, ()>(read), buf.read(|_| Ok(read)));
            assert_eq!(read, buf.write(&[0xEE; 10]), "the bytes read are free again");
            let unread = buf.read(|unread| {
                assert_eq!(unread[..10 - read], DATA[read..]);
                assert!(unread[10 - read..].iter().all(|byte| *byte == 0xEE));
                Ok::<usize, ()>(unread.len())
            });
            assert_eq!(unread, Ok(10));
        }
    }

    #[test]
    fn write_all_shift() {
        let mut buf = Buffer::new([0u8; 10]);
        let wpos = 6;
        let rpos = 5;
        buf.wpos = wpos;
        buf.rpos = rpos;
        buf.inner[rpos] = 9; // the one unread byte

        let res = buf.write_all(6, (), |dst| {
            dst.copy_from_slice(&[1, 2, 3, 4, 5, 6]);
            Ok(6)
        });
        assert_eq!(Ok(6), res);
        assert_eq!(0, buf.rpos);
        assert_eq!(7, buf.wpos);
        let unread = buf.read(|unread| {
            assert_eq!(
                unread,
                [9, 1, 2, 3, 4, 5, 6],
                "the unread byte moved in front, the new bytes behind it"
            );
            Ok::<usize, ()>(unread.len())
        });
        assert_eq!(unread, Ok(7));
    }

    #[test]
    fn write_full_read_full() {
        let mut buf = Buffer::new([0u8; 10]);
        // write full
        assert_eq!(10, buf.write(&DATA[..10]));
        assert_eq!(10, buf.available_read());
        assert_eq!(0, buf.available_write());

        // read full
        assert_eq!(
            Ok::<usize, ()>(10),
            buf.read(|buf| {
                assert_eq!(10, buf.len());
                Ok(10)
            })
        );
        assert_eq!(0, buf.available_read());
        assert_eq!(0, buf.available_write());

        // write full again
        assert_eq!(10, buf.write(&DATA[..10]));
        assert_eq!(10, buf.available_read());
        assert_eq!(0, buf.available_write());
    }

    #[test]
    fn fill_up_to_when_space_available() {
        let mut buf = Buffer::new([0u8; 10]);

        buf.fill_up_to(0xFF, 7);

        assert_eq!(0, buf.rpos);
        assert_eq!(7, buf.wpos);

        assert_eq!(
            Ok::<usize, ()>(7),
            buf.read(|buf| {
                assert_eq!(7, buf.len());
                assert!(buf.iter().all(|b| *b == 0xFF));
                Ok(7)
            })
        );
    }

    #[test]
    fn fill_up_to_shift() {
        let mut buf = Buffer::new([0u8; 10]);
        // write
        assert_eq!(8, buf.write(&DATA[..8]));
        assert_eq!(8, buf.available_read());
        assert_eq!(2, buf.available_write());

        // read some data
        assert_eq!(
            Ok::<usize, ()>(7),
            buf.read(|buf| {
                assert_eq!(8, buf.len());
                Ok(7)
            })
        );
        assert_eq!(1, buf.available_read());
        assert_eq!(2, buf.available_write());

        // write again
        buf.fill_up_to(0xFF, 10);
        assert_eq!(10, buf.available_read());
        assert_eq!(0, buf.available_write());
        let unread = buf.read(|unread| {
            assert_eq!(
                unread,
                [7, 255, 255, 255, 255, 255, 255, 255, 255, 255],
                "the unread byte moved in front"
            );
            Ok::<usize, ()>(unread.len())
        });
        assert_eq!(unread, Ok(10));
    }
}
