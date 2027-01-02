//! One trusted libretro load per test process. Exercise an N163 battery
//! save across both adapters with the same original counter program.
#[path = "support/checkpoint.rs"]
mod checkpoint;
#[path = "support/counter.rs"]
mod counter;
#[path = "support/export.rs"]
mod export;

use native_retroflux_nes::Core;
use retroflux_compare::parity::{Parity, buttons};
use retroflux_libretro::{Directories, LibretroSession};
use retroflux_sdk::{Content, NativeSession};

#[test]
fn namco_battery_and_machine_state_are_shared_across_adapters() {
    let mut image = counter::counter_rom();
    image[6] = 0x32;
    image[7] = 0x18;
    image[8] = 0x20;
    image[10] = 0x70;
    image[11] = 7;
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("namco.nes");
    std::fs::write(&path, &image).unwrap();
    let directories = Directories {
        system: root.path().join("system"),
        save: root.path().join("save"),
    };
    let core = retroflux_nes_export_host::open(export::build_export()).unwrap();
    let native = NativeSession::<Core>::load(Content::Bytes(&image)).unwrap();
    let mut pair =
        Parity::start(native, |host| core.start(host, Some(&path), directories)).unwrap();
    for _ in 0..8 {
        pair.step(buttons(&[])).unwrap();
    }
    assert_eq!(pair.battery().unwrap().len(), 8192);
    assert_eq!(pair.battery().unwrap()[0], 4);
    let checkpoint = checkpoint::capture(&mut pair);
    pair.restore_battery(&vec![42; 8192]).unwrap();
    pair.restore(&checkpoint).unwrap();
    pair.step(buttons(&[])).unwrap();
    assert_eq!(pair.battery().unwrap()[0], 43);
    pair.reset(LibretroSession::reset).unwrap();
    assert_eq!(pair.battery().unwrap()[0], 43);
    checkpoint::capture(&mut pair);
    pair.close(LibretroSession::close).unwrap();
}
