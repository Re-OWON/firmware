//! The rows of the rescue's serial port: a PC sends a RAM loader image (crate `ramloader`) and
//! starts it. Grammar and `ok` answers are those of the app console (`console/README.md`,
//! `RAMLOAD` to `RAMLOADGO`). The bytes go straight to their place, the RAM at `LINK_ADDR`; no
//! time-out and no battery check: the loader checks the battery itself.

use crate::Chip;
use crate::crc::Crc;
use core::ops::Range;
use settings::loader_image::{self, MAX_LEN, Refusal};
use settings::loader_take::{LoadError, Take};

/// Bytes of a bulk packet of the port. Every answer is shorter: it is one short packet.
pub const PACKET_BYTES: usize = 64;
/// Most image bytes in one `RAMLOADW` row.
const ROW_BYTES: usize = 128;
/// The longest row: the word, 8 digits of offset, the bytes. A longer line is refused.
const LINE_BYTES: usize = "RAMLOADW ".len() + 8 + " ".len() + 2 * ROW_BYTES;

/// The serial port, one packet at a time.
pub trait Port {
    /// The next packet of the PC into `packet`; its length, 0 = none is there.
    fn read(&mut self, packet: &mut [u8; PACKET_BYTES]) -> usize;
    /// False: the PC has not collected the packet before, `packet` is not taken.
    fn write(&mut self, packet: &[u8]) -> bool;
}

/// One good row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row<'a> {
    Begin {
        len: u32,
    },
    /// The hex digits of 1 to `ROW_BYTES` bytes at byte offset `off`.
    Write {
        off: u32,
        digits: &'a [[u8; 2]],
    },
    Cancel,
    Start,
}

/// What a line leads to.
enum Outcome {
    Answer(&'static str),
    /// The image is good: branch to this address.
    Start(u32),
}

/// An unsigned number of 1 to `digits` digits, no prefix and no sign; None for anything else.
fn number(text: &[u8], radix: u32, digits: usize) -> Option<u32> {
    if !(1..=digits).contains(&text.len()) {
        return None;
    }
    text.iter().try_fold(0u32, |value, &digit| {
        value.checked_mul(radix)?.checked_add(char::from(digit).to_digit(radix)?)
    })
}

fn write_row(arguments: &[u8]) -> Option<Row<'_>> {
    let space = arguments.iter().position(|&byte| byte == b' ')?;
    let off = number(&arguments[..space], 16, 8)?;
    let (digits, odd) = arguments[space + 1..].as_chunks::<2>();
    let good = odd.is_empty()
        && (1..=ROW_BYTES).contains(&digits.len())
        && digits.as_flattened().iter().all(u8::is_ascii_hexdigit);
    good.then_some(Row::Write { off, digits })
}

/// The row in `line` (without its end), or the answer that refuses it.
pub fn parse(line: &[u8]) -> Result<Row<'_>, &'static str> {
    let mut parts = line.splitn(2, |&byte| byte == b' ');
    match (parts.next().unwrap_or_default(), parts.next()) {
        (b"RAMLOAD", Some(len)) => {
            number(len, 10, 10).map(|len| Row::Begin { len }).ok_or("ERR RAMLOAD <bytes>\r\n")
        }
        (b"RAMLOADW", Some(arguments)) => {
            write_row(arguments).ok_or("ERR RAMLOADW <hex offset> <2..256 hex digits>\r\n")
        }
        (b"RAMLOADX", None) => Ok(Row::Cancel),
        (b"RAMLOADGO", None) => Ok(Row::Start),
        _ => Err("ERR unknown command\r\n"),
    }
}

/// The port's state: the line being received, the image being taken, the answer not sent yet.
pub struct Load<'a> {
    /// The RAM at `LINK_ADDR`.
    image: &'a mut [u8; MAX_LEN],
    take: Take,
    line: [u8; LINE_BYTES],
    /// Bytes of the line so far; those past the buffer are counted, not kept.
    len: usize,
    packet: [u8; PACKET_BYTES],
    /// The bytes of `packet` not looked at yet.
    unread: Range<usize>,
    answer: Option<&'static str>,
}

impl<'a> Load<'a> {
    pub fn new(image: &'a mut [u8; MAX_LEN]) -> Self {
        Load {
            image,
            take: Take::new(),
            line: [0; LINE_BYTES],
            len: 0,
            packet: [0; PACKET_BYTES],
            unread: 0..0,
            answer: None,
        }
    }

    /// The PC is gone (cable out, bus reset, suspend): the next one starts afresh.
    pub fn unplugged(&mut self) {
        self.take.cancel();
        self.len = 0;
        self.unread = 0..0;
        self.answer = None;
    }

    /// One pass: at most one line. While an answer waits no line is read, and the PC's next
    /// packets wait in the endpoint. Some = the image may be started at this address.
    /// `drive_at_rest`: no drive command runs and no write of the PC waits for its judgement.
    pub fn poll(
        &mut self,
        port: &mut impl Port,
        chip: &mut impl Chip,
        drive_at_rest: bool,
    ) -> Option<u32> {
        if let Some(answer) = self.answer {
            if !port.write(answer.as_bytes()) {
                return None;
            }
            self.answer = None;
        }
        if self.unread.is_empty() {
            self.unread = 0..port.read(&mut self.packet);
        }
        while let Some(at) = self.unread.next() {
            match self.feed(self.packet[at], chip, drive_at_rest) {
                Some(Outcome::Start(entry)) => return Some(entry),
                Some(Outcome::Answer(answer)) => {
                    self.answer = Some(answer);
                    break;
                }
                None => {}
            }
        }
        None
    }

    /// One byte of the PC. A line ends at CR or LF; an empty one is ignored.
    fn feed(&mut self, byte: u8, chip: &mut impl Chip, drive_at_rest: bool) -> Option<Outcome> {
        if byte != b'\r' && byte != b'\n' {
            if let Some(place) = self.line.get_mut(self.len) {
                *place = byte;
            }
            self.len = self.len.saturating_add(1);
            return None;
        }
        let len = core::mem::take(&mut self.len);
        if len == 0 {
            return None;
        }
        let Some(line) = self.line.get(..len) else {
            return Some(Outcome::Answer("ERR line too long\r\n"));
        };
        let answer = match parse(line) {
            Err(refusal) => refusal,
            Ok(Row::Begin { len }) => match self.take.begin(len) {
                Ok(()) => "RAMLOAD ok\r\n",
                Err(_) => "ERR RAMLOAD length\r\n",
            },
            Ok(Row::Write { off, digits }) => match self.take.write(off, digits.len() as u32) {
                Ok(()) => {
                    // the take holds `off` + bytes inside the declared length, at most MAX_LEN
                    for (byte, digits) in self.image[off as usize..].iter_mut().zip(digits) {
                        *byte = number(digits, 16, 2).unwrap_or(0) as u8; // `parse` saw the digits
                    }
                    "RAMLOADW ok\r\n"
                }
                Err(LoadError::NotStarted) => "ERR RAMLOADW not started\r\n",
                Err(LoadError::Gap { .. }) => "ERR RAMLOADW offset\r\n",
                Err(LoadError::Overrun | LoadError::Length) => "ERR RAMLOADW past end\r\n",
            },
            Ok(Row::Cancel) => {
                self.take.cancel();
                "RAMLOADX ok\r\n"
            }
            Ok(Row::Start) => match self.start(chip, drive_at_rest) {
                Ok(entry) => return Some(Outcome::Start(entry)),
                Err(refusal) => refusal,
            },
        };
        Some(Outcome::Answer(answer))
    }

    /// The entry address of a whole and good image. A refusal keeps the take: the PC may send
    /// `RAMLOADGO` again once the drive is at rest.
    fn start(&mut self, chip: &mut impl Chip, drive_at_rest: bool) -> Result<u32, &'static str> {
        let Some(len) = self.take.image_len().filter(|_| self.take.complete()) else {
            return Err("ERR RAMLOADGO incomplete\r\n");
        };
        if !drive_at_rest {
            return Err("ERR RAMLOADGO drive busy\r\n");
        }
        let header = loader_image::check(&mut self.image[..len as usize], |bytes| {
            let mut crc = Crc::start(chip);
            crc.feed(chip, bytes);
            crc.finish(chip)
        })
        .map_err(|refusal| match refusal {
            Refusal::NoHeader => "ERR RAMLOADGO no header\r\n",
            Refusal::LinkAddress => "ERR RAMLOADGO link address\r\n",
            Refusal::Length => "ERR RAMLOADGO length\r\n",
            Refusal::Entry => "ERR RAMLOADGO entry\r\n",
            Refusal::Crc => "ERR RAMLOADGO crc\r\n",
        })?;
        Ok(header.link_addr + header.entry_offset)
    }
}
