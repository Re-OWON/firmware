//! What the FPGA loaded from slot A (`fpgamap::start_image`), kept in RAM that survives a reset:
//! the 8 bytes between fw/memory.x `PRESERVED` and the restart count. Neither the bootloader nor
//! the RAM loader writes them; after a power-on they read as None.

#[cfg(not(test))]
const ADDRESS: *mut [u32; 2] = (settings::crash_count::ADDRESS - 8) as *mut [u32; 2];

/// The owner of the two words.
pub(crate) struct LoadedImage {
    #[cfg(test)]
    words: [u32; 2],
}

#[cfg(not(test))]
impl LoadedImage {
    /// Called once, by `main`.
    pub(crate) const fn new() -> Self {
        LoadedImage {}
    }

    pub(crate) fn get(&self) -> Option<u32> {
        // SAFETY: aligned RAM outside every linker section (memory.x), used only here.
        fpgamap::start_image::loaded(unsafe { ADDRESS.read_volatile() })
    }

    pub(crate) fn keep(&mut self, loaded: Option<u32>) {
        // SAFETY: as in `get`.
        unsafe { ADDRESS.write_volatile(fpgamap::start_image::words(loaded)) };
    }
}

/// Host test build: the words live in the struct.
#[cfg(test)]
impl LoadedImage {
    pub(crate) const fn new() -> Self {
        LoadedImage { words: [0; 2] }
    }

    pub(crate) fn get(&self) -> Option<u32> {
        fpgamap::start_image::loaded(self.words)
    }

    pub(crate) fn keep(&mut self, loaded: Option<u32>) {
        self.words = fpgamap::start_image::words(loaded);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_words_end_at_the_restart_count_and_start_after_the_preserved_section() {
        let memory = include_str!("../memory.x");
        assert!(memory.contains("PRESERVED : ORIGIN = 0x2000FF00, LENGTH = 0xE0"));
        assert_eq!(settings::crash_count::ADDRESS - 8, 0x2000_FF00 + 0xE0);
    }
}
