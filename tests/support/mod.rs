//! Helpers shared by the integration tests: per-test directories and the
//! libretro export build.

pub mod parity;

mod export;
pub use export::{build_export, normal_machine};
use std::path::{Path, PathBuf};

/// Per-test files, including saves, are removed even on unwind.
pub struct TestDir(pub PathBuf);

impl TestDir {
    pub fn new(prefix: &str) -> Self {
        let root = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let pid = std::process::id();
        for n in 0..100 {
            let path = root.join(format!("{prefix}-{pid}-{n}"));
            match std::fs::create_dir(&path) {
                Ok(()) => return Self(path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => panic!("create test directory: {e}"),
            }
        }
        panic!("could not create a unique test directory");
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
