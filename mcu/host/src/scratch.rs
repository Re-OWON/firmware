//! A folder for the files of one test, below the temp folder.
use std::path::{Path, PathBuf};

/// Removed when the test ends, also when it fails.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    /// The process id keeps parallel runs apart, `name` the tests of one run.
    pub(crate) fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("uirender_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
