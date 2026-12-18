use native_retroflux_nes::Core;
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

/// Build a minimal NROM image whose reset code writes a palette entry, enables
/// background + sprites, and spins. NMI/IRQ vector to an RTI.
fn tiny_rom() -> Vec<u8> {
    let mut prg = vec![0xeau8; 16 * 1024]; // NOP fill
    let code: &[u8] = &[
        0xa9, 0x3f, // LDA #$3F
        0x8d, 0x06, 0x20, // STA $2006
        0xa9, 0x00, // LDA #$00
        0x8d, 0x06, 0x20, // STA $2006
        0xa9, 0x0f, // LDA #$0F
        0x8d, 0x07, 0x20, // STA $2007
        0xa9, 0x1e, // LDA #$1E
        0x8d, 0x01, 0x20, // STA $2001
        0x4c, 0x14, 0x80, // JMP $8014
        0x40, // RTI at $8017
    ];
    prg[..code.len()].copy_from_slice(code);
    prg[0x3ffa] = 0x17; // NMI -> $8017
    prg[0x3ffb] = 0x80;
    prg[0x3ffc] = 0x00; // reset -> $8000
    prg[0x3ffd] = 0x80;
    prg[0x3ffe] = 0x17; // IRQ -> $8017
    prg[0x3fff] = 0x80;
    let mut v = vec![0u8; 16];
    v[..4].copy_from_slice(b"NES\x1a");
    v[4] = 1; // 16 KiB PRG
    v[5] = 1; // 8 KiB CHR
    v[6] = 0x01; // vertical mirroring
    v.extend_from_slice(&prg);
    v.extend_from_slice(&vec![0; 8 * 1024]);
    v
}

#[test]
fn rejects_no_content() {
    assert!(TestHost::<Core>::load(Content::None).is_err());
}

#[test]
fn rejects_garbage() {
    assert!(TestHost::<Core>::load(Content::Bytes(&[0; 32])).is_err());
}

#[test]
fn runs_frames_with_ntsc_geometry_and_audio() {
    let rom = tiny_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(10).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!((frame.width, frame.height), (256, 224));
    assert_eq!(host.video.presentations(), 10);
    // ~798.67 samples per frame; 10 frames must be near 7987, not a fixed 8000.
    let n = host.audio.samples().len();
    assert!((7980..=7995).contains(&n), "audio samples {n}");
}

#[test]
fn reset_returns_to_power_on_output() {
    let rom = tiny_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(5).unwrap();
    let before = host.video.last_frame().unwrap().data.to_vec();
    host.reset().unwrap();
    host.run_frames(5).unwrap();
    let after = host.video.last_frame().unwrap().data.to_vec();
    assert_eq!(before, after);
}
