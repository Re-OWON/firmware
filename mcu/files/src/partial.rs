//! The file of a save that ended before its last cluster, and its removal.
use fat::{Disk, Entry, Error, Sector, Volume};

/// The root file of a save that ended early (record changed, lend deadline, save deadline): after
/// `Volume::replace_len` the entry `entry` is full size over unwritten (stale) clusters.
/// The save keeps it pending and calls `remove` in the first granted lend (retried every pass while
/// the drive is refused), so no partial file and no lost chain stay behind,
/// unless the power is cut before (`remove_unfinished` says what is left then).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Partial {
    pub(crate) volume: Volume,
    pub(crate) entry: Entry,
}

impl Partial {
    /// Remove the file while it is still this save's (`Volume::same_file`), and free `old`: the
    /// first cluster of a replaced file's chain that has no entry any more, < 2 = none (only then:
    /// `old` is allocated only as long as the drive is the one of the save). The host may have
    /// changed the drive since (USB mass storage): a file it put under the name is kept, an already
    /// deleted one is fine, and another volume (a reformat) is not written at all; a cluster the
    /// host's new files took is never freed. The unreferenced old chain goes first, then the file
    /// (power loss: lost clusters at worst, fsck). A failed free of `old` does not keep the file:
    /// both are tried, the first error is returned.
    pub(crate) fn remove<D: Disk>(
        &self,
        disk: &mut D,
        buf: &mut Sector,
        old: u16,
    ) -> Result<(), Error<D::Error>> {
        let v = &self.volume;
        if v.same_file(disk, "", &self.entry)?.is_none() {
            return Ok(());
        }
        let freed = v.free_chain(disk, buf, old);
        let removed = v.remove(disk, buf, "", &self.entry);
        freed.and(removed)
    }
}
