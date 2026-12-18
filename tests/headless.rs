use native_retroflux_nes::{Core, REVERSE};
use retroflux_sdk::Content;
use retroflux_test_host::TestHost;

#[test]
fn input_and_reset_drive_the_bar_at_sixty_hertz() {
    let mut host = TestHost::<Core>::load(Content::None).unwrap();
    host.input.push([((0, REVERSE), 1)].into());
    host.run_frames(2).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!((frame.width, frame.height), (16, 8));
    assert_eq!(&frame.data[30..32], &0x07e0_u16.to_ne_bytes());
    host.reset().unwrap();
    host.run_frames(1).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!(&frame.data[..2], &0x07e0_u16.to_ne_bytes());
    host.run_frames(57).unwrap();
    assert_eq!(host.video.presentations(), 60);
    assert_eq!(host.audio.samples().len(), 48_000);
}

#[test]
fn synthetic_core_rejects_files() {
    assert!(TestHost::<Core>::load(Content::Bytes(&[0])).is_err());
}
