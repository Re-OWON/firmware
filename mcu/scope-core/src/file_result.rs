//! How a file action ended: one type for the crate that does it (`files`) and for the screen, the
//! console and the notes that show it.

listed_enum! {
    /// How a file action ended: a save, an export, a data log, a Gen > Type ARB<n> load. The one
    /// type between the crate that does it (files) and what shows it; the texts are here only:
    /// `Message::File` (note line), `word` (menu item box, DMM note line, console `SAVE` line).
    #[derive(Clone, Copy, PartialEq, Eq, Debug)]
    pub enum FileResult {
        Saved,
        /// No free cluster or directory slot.
        Full,
        /// The name is taken by something that is never replaced (a directory, a read-only file,
        /// for a log any file).
        Exists,
        /// A read or write failed after the file was opened, or the directory could not be read.
        WriteError,
        /// The scope has no flash drive.
        NoDrive,
        /// The drive is there but holds no volume the scope can mount.
        NotUsable,
        /// Another save runs, or a PC held the drive too long.
        Busy,
        /// Nothing to load.
        NoFile,
        /// The file is no wave.
        BadFile,
        NoData,
        /// Decode export: no done event list or no entry in it.
        NoList,
        /// Decode export: the file is saved with the entries the event list can page to; the record
        /// has more.
        ListCut,
        ChannelOff,
        /// A running record is too slow to wait for: press Stop, then save.
        StopFirst,
        /// The log ended because its file ran full (its rows are saved).
        LogFull,
        /// The log ended on a failed write: the file stays as it is.
        LogStopped,
        BadName,
    }
}

impl FileResult {
    /// The short word. Host scripts read it in the `SAVE` line.
    #[inline(never)]
    pub fn word(self) -> &'static str {
        match self {
            FileResult::Saved => crate::slow_str!("Saved"),
            FileResult::Full => crate::slow_str!("Full"),
            FileResult::Exists => crate::slow_str!("Exists"),
            FileResult::WriteError => crate::slow_str!("Error"),
            FileResult::NoDrive => crate::slow_str!("No drive"),
            FileResult::NotUsable => crate::slow_str!("Drive not usable"),
            FileResult::Busy => crate::slow_str!("Busy"),
            FileResult::NoFile => crate::slow_str!("No file"),
            FileResult::BadFile => crate::slow_str!("Bad file"),
            FileResult::NoData => crate::slow_str!("No data"),
            FileResult::NoList => crate::slow_str!("No list"),
            FileResult::ListCut => crate::slow_str!("List cut"),
            FileResult::ChannelOff => crate::slow_str!("CH off"),
            FileResult::StopFirst => crate::slow_str!("Stop first"),
            FileResult::LogFull => crate::slow_str!("Log full"),
            FileResult::LogStopped => crate::slow_str!("Log stopped"),
            FileResult::BadName => crate::slow_str!("Bad name"),
        }
    }
}
