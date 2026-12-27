//! Helpers to write tests.

use ::core::ops::Deref;
use ::std::path::{Path, PathBuf};

/// A temporary directory, cleaned up on drop.
#[derive(Debug)]
pub struct Tempdir {
    /// Path of directory.
    path: PathBuf,
}

impl Tempdir {
    /// Get a new temporary directory.
    ///
    /// # Panics
    /// If the directory can't be created.
    pub fn new() -> Self {
        let path =
            ::std::env::temp_dir().join(format!("tmpdir.{}", ::uuid::Uuid::new_v4().simple()));
        ::std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }
}

impl Default for Tempdir {
    fn default() -> Self {
        Self::new()
    }
}

impl Deref for Tempdir {
    type Target = Path;

    fn deref(&self) -> &Self::Target {
        &self.path
    }
}

impl Drop for Tempdir {
    fn drop(&mut self) {
        _ = ::std::fs::remove_dir_all(&self.path);
    }
}

/// Initialize a logger.
pub fn init_log() {
    _ = ::env_logger::builder()
        .filter_level(::log::LevelFilter::Trace)
        .is_test(true)
        .try_init();
}
