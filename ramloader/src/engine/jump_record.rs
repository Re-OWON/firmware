//! The jump record behind a whole slot B. The loader alone writes it, from a constant and onto
//! erased bytes only, so no host can send the FPGA to a wrong address.

use super::stream::program_tries;
use super::{Device, Engine, Refuse, refuse};
use crate::fpga_image::{JUMP_RECORD, JUMP_RECORD_AT};
use crate::layout::Space;
use crate::protocol::{JumpRecord, Reason};

impl<D: Device> Engine<'_, D> {
    /// Slot B holds a checked image: program the record if its bytes are erased.
    pub(super) fn put_jump_record(&mut self) -> Result<JumpRecord, Refuse> {
        let found = self.jump_record_bytes()?;
        if found == JUMP_RECORD {
            return Ok(JumpRecord::Present);
        }
        if found != [0xFF; JUMP_RECORD.len()] {
            return Ok(JumpRecord::Foreign);
        }
        program_tries(&mut self.device, Space::Spi1, JUMP_RECORD_AT, &JUMP_RECORD)?;
        if self.jump_record_bytes()? == JUMP_RECORD {
            Ok(JumpRecord::Written)
        } else {
            Err(refuse(Reason::FlashFault, JUMP_RECORD_AT))
        }
    }

    fn jump_record_bytes(&mut self) -> Result<[u8; JUMP_RECORD.len()], Refuse> {
        let mut bytes = [0; JUMP_RECORD.len()];
        self.device.read(Space::Spi1, JUMP_RECORD_AT, &mut bytes)?;
        Ok(bytes)
    }
}
