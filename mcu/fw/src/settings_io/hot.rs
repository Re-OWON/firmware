//! The parts that run in every pass or take: `mcu/fw/memory.x` places each module of this name in
//! the fast flash.
use super::*;

impl Saver {
    /// Write when the debounce and the minimum interval have passed and no host block write came
    /// meanwhile, or at once with `now_please` (power-off, reboot: the caller aborts any MSC
    /// transfer first); only while the MSC buffer is free.
    pub fn poll(&mut self, ms: u32, now_please: bool, drive: &mut Drive) {
        let host_wrote = drive.blocks_written() != self.host_blocks;
        self.host_blocks = drive.blocks_written();
        let (Some(at), Some(store), true) = (self.dirty_at, self.store.as_mut(), drive.present())
        else {
            return;
        };
        // a flash error hold waits for touch / now_please; a slot change (Save / Factory) goes
        // out without the debounce.
        if !now_please && self.hold {
            return;
        }
        if !now_please && matches!(self.pending, SlotOp::Keep) {
            if host_wrote {
                // the host may be replacing files (data before the directory entry): wait for
                // quiet.
                self.dirty_at = Some(ms);
                return;
            }
            if ms.wrapping_sub(at) < DEBOUNCE_MS
                || self.written_at.is_some_and(|w| ms.wrapping_sub(w) < MIN_INTERVAL_MS)
            {
                return;
            }
        }
        let (saved, op) = (&self.saved, &self.pending);
        let Ok(r) = drive.lend(|d, buf| store.save(d, buf, &default_menu(), saved, op)) else {
            return; // MSC transfer in progress: next pass
        };
        let end = match (op, r.is_ok()) {
            (SlotOp::Put(slot, _), true) => Some(SlotEnd::Saved(*slot)),
            (SlotOp::Put(..) | SlotOp::Clear(_), false) => Some(SlotEnd::NotSaved),
            (SlotOp::ClearAll, false) => Some(SlotEnd::NotErased),
            _ => None,
        };
        if end.is_some() {
            self.slot_end = end;
        }
        // also after an error: the user is told, a later write would change S1..S8 without a key
        self.pending = SlotOp::Keep;
        match r {
            Ok(wrote) => {
                self.dirty_at = None;
                self.writes += u32::from(wrote);
                if wrote {
                    self.written_at = Some(ms);
                }
            }
            Err(settings::Error::Fat(fat::Error::Disk(_))) => {
                // Flash error (incl. read-back): keep the change of the running settings, retry at
                // power-off/reboot or the next change.
                self.hold = true;
                if now_please {
                    // once: a held power key keeps the unit on and asks every pass, and
                    // each try erases sectors
                    self.dirty_at = None;
                }
                self.errors += 1;
            }
            Err(_) => {
                // A host change (file deleted/replaced over USB) or an invalid record: stop until
                // the next change.
                self.dirty_at = None;
                self.errors += 1;
            }
        }
    }
}
