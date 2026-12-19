//! Helpers shared by the integration tests: per-test directories and the
//! libretro export build.

pub mod parity;

use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// Build the libretro export cdylib into its own target directory, since
/// `cargo test` neither builds it nor reveals the outer profile directory.
pub fn build_export() -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR")).join("cores");
    let status = Command::new(env!("CARGO"))
        .args([
            "build",
            "--locked",
            "-p",
            "retroflux-nes-libretro",
            "--lib",
            "--target-dir",
        ])
        .arg(&target)
        .status()
        .expect("build the libretro export");
    assert!(status.success(), "could not build the libretro export");
    target
        .join("debug")
        .join(format!("{DLL_PREFIX}retroflux_nes_libretro{DLL_SUFFIX}"))
}
