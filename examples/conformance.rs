//! Write the original battery-backed counter cartridge for conformance checks.
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;

#[path = "../tests/support/counter.rs"]
mod fixture;

fn write_fixture(path: &Path) -> io::Result<()> {
    File::create_new(path)?.write_all(&fixture::counter_rom())
}

fn main() -> io::Result<()> {
    let mut args = std::env::args_os().skip(1);
    let (Some(path), None) = (args.next(), args.next()) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "usage: conformance PATH.nes",
        ));
    };
    write_fixture(Path::new(&path))
}

#[cfg(test)]
mod tests {
    use super::*;
    use native_retroflux_nes::Core;
    use retroflux_sdk::{Button, Content, Load, Step, StereoSample};
    use retroflux_test_host::TestHost;

    #[test]
    fn snapshots_reject_bad_magic_and_keep_newer_battery_data() {
        use retroflux_test_host::conformance::{Checks, Frame};

        let rom = fixture::counter_rom();
        let frames = [Frame::default(); 20];
        let load = Load::content(Content::Bytes(&rom));
        for boot in [load, load.options(&[("retroflux_nes_audio", "reference")])] {
            let checks = Checks::<Core>::new(boot, &frames).with_state();
            checks.rejects_corruption(5, |bytes| bytes[0] ^= 1).unwrap();
            checks.restore_with_newer_persistence(5, 15).unwrap();
        }
    }

    #[test]
    fn counter_updates_save_ram_and_delivers_video_and_audio() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("counter.nes");
        write_fixture(&path).unwrap();
        let rom = std::fs::read(path).unwrap();
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        let initial = host.save_ram().unwrap()[0];
        // The guest uses the pad byte as its pulse period; zero mutes it.
        for _ in 0..60 {
            host.input.push([((0, Button::Right.control()), 1)].into());
        }
        assert_eq!(host.run_frames(60).unwrap(), Step::Continue);
        assert_ne!(host.save_ram().unwrap()[0], initial);
        assert!(!host.video.last_frame().unwrap().data.is_empty());
        assert!(
            StereoSample::as_pairs(host.audio.samples())
                .iter()
                .any(|&pair| pair != [0, 0])
        );
    }

    #[test]
    fn refuses_to_overwrite_existing_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("existing.nes");
        std::fs::write(&path, b"keep").unwrap();
        assert_eq!(
            write_fixture(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(std::fs::read(path).unwrap(), b"keep");
    }
}
