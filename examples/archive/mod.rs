use std::{io, path::Path};

pub fn read(path: &Path, max_content: u64) -> io::Result<(String, Vec<u8>)> {
    retroflux_libretro::read_archive_member_checked(path, &[], |_, size| {
        if size > max_content {
            return Err(io::Error::other(
                "workload archive member exceeds content limit",
            ));
        }
        Ok(())
    })
}

#[test]
fn checks_declared_size_before_decoding() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("fixture.rom.zst");
    // Single-segment Zstandard frame with one raw two-byte block.
    let frame = b"\x28\xb5\x2f\xfd\x20\x02\x11\x00\x00ab";
    std::fs::write(&path, frame).unwrap();
    assert_eq!(read(&path, 2).unwrap().1, b"ab");

    // With only the header left, the size error must precede a decode error.
    std::fs::write(&path, &frame[..6]).unwrap();
    let error = read(&path, 1).unwrap_err();
    assert_eq!(
        error.to_string(),
        "workload archive member exceeds content limit"
    );
}
