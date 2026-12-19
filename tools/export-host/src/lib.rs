//! Trusted loading of this workspace's libretro export.
//!
//! Opening a dynamic library runs its constructors, so the loader is `unsafe`
//! and the emulator workspace forbids `unsafe` and lint exceptions in `src`,
//! `tests` and `libretro/src`. This crate makes the trust decision once: the
//! parity test passes a core built from this workspace.

use std::path::Path;

use retroflux_libretro::{CoreError, LibretroCore};

/// Load a libretro core built from this workspace by absolute path.
///
/// # Errors
///
/// Returns the loader's error when the library cannot be read or initialized.
pub fn open(path: impl AsRef<Path>) -> Result<LibretroCore, CoreError> {
    let path = path.as_ref();
    // SAFETY: The library is a libretro export built from this workspace, never
    // an untrusted download, and the loader's contract is met by that build.
    unsafe { LibretroCore::open(path) }
}
