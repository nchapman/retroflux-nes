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

/// Verify the SDK's v1 Normal wrapper and return the machine bytes' range.
pub fn normal_machine(exported: &[u8], battery: usize) -> std::ops::Range<usize> {
    let (header, payload) = exported.split_at(22);
    assert_eq!(&header[..9], b"RFXSTATE\x01");
    let size = u32::from_be_bytes(header[9..13].try_into().unwrap()) as usize;
    assert_eq!(header[13..17], (battery as u32).to_be_bytes());
    assert_eq!(header[17..], [0; 5]); // no RTC, Normal context
    let (_, padding) = payload.split_at(size);
    assert_eq!(padding.len(), battery);
    assert!(padding.iter().all(|&byte| byte == 0));
    header.len()..header.len() + size
}
