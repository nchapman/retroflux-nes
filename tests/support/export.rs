use std::env::consts::{DLL_PREFIX, DLL_SUFFIX};
use std::path::{Path, PathBuf};
use std::process::Command;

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
