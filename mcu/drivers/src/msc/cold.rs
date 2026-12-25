//! The parts that run on an event (a key, a message, a file action, a set-up), never in every pass:
//! `mcu/fw/memory.x` places each module of this name in the slow flash.
use super::*;

impl<'b> Disk<'b> {
    /// WRITE(10/16): one block per call from the host to flash (sector rewrite only when it
    /// differs). Cold (memory.x): a block takes a flash erase, and the guard hook's bytes stay out
    /// of the hot zone.
    #[cfg_attr(feature = "table-guard", inline(never))]
    pub(super) fn write_phase<B: UsbBus>(
        &mut self,
        mut cmd: ScsiCmd<'_, '_, B>,
        flash: &SpiFlash,
        port: &PortA,
        kick: &mut dyn FnMut(),
        lba: u32,
        len: u32,
    ) -> CmdResult {
        if !in_range(lba, len) {
            return self.fail(cmd, SENSE_LBA_OUT_OF_RANGE);
        }
        #[cfg(feature = "table-guard")]
        if self.done == 0 && !self.begin_write() {
            return self.fail(cmd, SENSE_MEDIUM_CHANGED);
        }
        let total = len * BLOCK_SIZE;
        if self.done < total {
            self.cached = None;
            let offset = (self.done % BLOCK_SIZE) as usize;
            let count = match cmd.read_data(&mut self.block[offset..]) {
                Ok(count) => count,
                // safety net: the transport left the data phase with bytes undrained -> visible
                // error. Every error ends the command with a status: without one the host waits.
                Err(_) => return self.fail(cmd, SENSE_WRITE_ERROR),
            };
            // the host announced less data than its blocks need: the cut block is not written
            if count == 0 && cmd.host_data_complete() {
                return self.fail(cmd, SENSE_INVALID_FIELD);
            }
            self.done += count as u32;
            if count > 0 && self.done.is_multiple_of(BLOCK_SIZE) {
                let address = (lba + self.done / BLOCK_SIZE - 1) * BLOCK_SIZE;
                #[cfg(feature = "table-guard")]
                if let Err(sense) = self.write_block(flash, port, kick, address) {
                    return self.fail(cmd, sense);
                }
                // the bootloader (no guard): the one inline body it always had, so its image does
                // not change
                #[cfg(not(feature = "table-guard"))]
                match flash.equals(port, address, &self.block[..]) {
                    Ok(true) => self.blocks_skipped += 1,
                    Ok(false) => {
                        // write_sector reads the sector back (FlashError::Verify on a mismatch).
                        if flash.write_sector(port, address, self.block, kick).is_err() {
                            return self.fail(cmd, SENSE_WRITE_ERROR);
                        }
                        self.blocks_written += 1;
                    }
                    Err(_) => return self.fail(cmd, SENSE_WRITE_ERROR),
                }
            }
        }
        if self.done >= total {
            let done = self.done;
            return self.pass(cmd, done);
        }
        // no status yet -> WouldBlock makes poll_command skip its trailing transport poll, so OUT
        // packets are read only by device.poll(), which this callback always follows in the same
        // pass (the transport leaves the data phase when the last packet is READ, not drained).
        Err(TransportError::Usb(UsbError::WouldBlock))
    }
}
