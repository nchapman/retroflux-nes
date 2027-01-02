//! Separate process: the trusted libretro loader permits one load per process.
#[path = "support/checkpoint.rs"]
mod checkpoint;
#[path = "support/counter.rs"]
mod counter;
#[path = "support/export.rs"]
mod export;

use native_retroflux_nes::Core;
use retroflux_compare::{
    Channel,
    parity::{Parity, buttons},
};
use retroflux_libretro::{Directories, LibretroSession, MemoryRegion};
use retroflux_sdk::{Button, Content, NativeSession};

#[test]
fn live_battery_survives_cross_restore_reset_and_continued_execution() {
    let temp = tempfile::tempdir().unwrap();
    let content = temp.path().join("counter.nes");
    let rom = counter::counter_rom();
    std::fs::write(&content, &rom).unwrap();
    let directories = Directories {
        system: temp.path().join("system"),
        save: temp.path().join("save"),
    };
    let core = retroflux_nes_export_host::open(export::build_export()).unwrap();
    let native = NativeSession::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut pair =
        Parity::start(native, |host| core.start(host, Some(&content), directories)).unwrap();
    assert_eq!(pair.battery().unwrap().len(), 8192);
    let input = buttons(&[(0, Button::A), (1, Button::Right)]);
    for _ in 0..8 {
        pair.step(input).unwrap();
    }
    let checkpoint = checkpoint::capture(&mut pair);
    let save: Vec<u8> = (0..8192).map(|i| (i * 71 + 249) as u8).collect();
    pair.restore_battery(&save).unwrap();
    pair.restore(&checkpoint).unwrap();
    assert_eq!(pair.battery().unwrap(), save);
    assert_eq!(checkpoint::capture(&mut pair), checkpoint);
    let mut expected = save;
    for step in 1..=12 {
        pair.step(input).unwrap();
        expected[0] = expected[0].wrapping_add(1);
        expected[1] = 1;
        assert_eq!(pair.battery().unwrap(), expected);
        let ram = pair
            .memory(Channel::System, |session, host| {
                session.read_memory(host, MemoryRegion::SystemRam)
            })
            .unwrap();
        // Internal RAM starts at $ff; the first four increments leave $03.
        assert_eq!(&ram[..2], &[3 + step, 1]);
        checkpoint::capture(&mut pair);
    }
    pair.reset(LibretroSession::reset).unwrap();
    assert_eq!(pair.battery().unwrap(), expected);
    for _ in 0..5 {
        pair.step(input).unwrap();
    }
    expected[0] = expected[0].wrapping_add(1);
    assert_eq!(pair.battery().unwrap(), expected);
    checkpoint::capture(&mut pair);
    pair.close(LibretroSession::close).unwrap();
}
