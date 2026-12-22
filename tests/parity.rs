//! The native SDK adapter and the libretro export are one machine. Over a
//! cartridge that reacts to input on screen and in sound, and counts frames
//! into system RAM and battery RAM, both sides are compared frame by frame:
//! video, audio, the system RAM view, reset, snapshots restored across sides,
//! and battery RAM the host owns.

mod support;

use retroflux_core::{SaveRam, SaveState};
use retroflux_libretro::MemoryRegion;
use std::collections::HashSet;
use support::parity::{Parity, pads};

impl Parity {
    fn counter(&mut self) -> u8 {
        self.native.session().battery()[0].get()
    }
}

#[test]
fn export_matches_native_through_input_reset_snapshots_and_battery() {
    let mut p = Parity::start(&[]);
    let mixer = p
        .session
        .options()
        .iter()
        .find(|o| o.key == "retroflux_nes_audio")
        .unwrap();
    assert_eq!(mixer.value, "bandlimited");
    assert_eq!(p.exported.av.changes().len(), 1);
    assert_eq!(
        p.session.save_ram_size(&mut p.exported.host()).unwrap(),
        8192
    );
    assert_eq!(p.native.session().battery().len(), 8192);
    assert_eq!(
        p.session
            .read_memory(&mut p.exported.host(), MemoryRegion::VideoRam)
            .unwrap(),
        Vec::<u8>::new(),
        "no video RAM view is published"
    );

    // Input reaches the picture, the sound and both memories alike.
    p.frames(0, 60);
    let mut seen = HashSet::new();
    for f in 60..80 {
        p.frame(pads(f));
        seen.insert(p.native.video.last_frame().unwrap().data.to_vec());
    }
    assert!(seen.len() > 5, "the picture follows the input");
    assert!(
        p.native
            .audio
            .samples()
            .iter()
            .any(|s| s.left != 0 || s.right != 0),
        "the pulse is audible"
    );
    let pad = pads(79)[0];
    assert_eq!(p.native.session().system_ram()[1], pad);
    assert_eq!(p.native.session().battery()[1].get(), pad);
    // The program counts from its fourth vblank: 80 frames make 76.
    let counter = p.counter();
    assert_eq!(counter, 76, "one count per frame after the warm-up");

    // Reset restarts the program with the battery intact: four frames of
    // warm-up again, then 26 counts.
    p.native.reset().unwrap();
    p.session.reset(&mut p.exported.host()).unwrap();
    assert_eq!(p.exported.av.changes().len(), 2);
    p.frames(100, 30);
    let after_reset = p.counter();
    assert_eq!(
        after_reset,
        counter.wrapping_add(26),
        "battery survives reset"
    );

    // Snapshots are the same bytes on both sides and rewind them alike.
    let checkpoint = p.native.capture_state().unwrap();
    assert_eq!(
        p.session.capture_state(&mut p.exported.host()).unwrap(),
        checkpoint
    );
    p.frames(130, 10);
    p.session
        .restore_state(&mut p.exported.host(), &checkpoint)
        .unwrap();
    p.native.restore_state(&checkpoint).unwrap();
    assert_eq!(p.counter(), after_reset.wrapping_add(10), "state rewinds");
    p.frames(140, 15);
    assert_eq!(p.counter(), after_reset.wrapping_add(25));

    // The host owns the battery: a restored save is what the next frame sees,
    // and a snapshot restore does not roll it back.
    let mut battery = vec![0u8; 8192];
    battery[0] = 254;
    battery[1] = 0x5a;
    p.native.restore_save_ram(&battery).unwrap();
    p.session
        .restore_save_ram(&mut p.exported.host(), &battery)
        .unwrap();
    p.native.restore_state(&checkpoint).unwrap();
    p.session
        .restore_state(&mut p.exported.host(), &checkpoint)
        .unwrap();
    assert_eq!(p.counter(), 254, "not the snapshot's battery");
    p.frames(160, 1);
    assert_eq!(p.counter(), 255);
    p.frames(161, 1);
    assert_eq!(p.counter(), 0, "the count wraps");

    // A late decode error leaves the native session in lockstep with the
    // untouched export, including the next frame's inputs and battery writes.
    let live = p.native.capture_state().unwrap();
    let mut malformed = checkpoint.clone();
    *malformed.last_mut().unwrap() = 2; // invalid frame_done flag
    assert!(p.native.restore_state(&malformed).is_err());
    let mut trailing = live.clone();
    trailing.push(0);
    assert!(p.native.restore_state(&trailing).is_err());
    assert!(p.native.capture_state().unwrap() == live);
    p.frame(pads(162));
    assert_eq!(p.counter(), 1);

    // The generic libretro loader stops on rejection even for atomic cores.
    // tools/export-host/tests/restore.rs checks continuation via the raw ABI.
    let mut foreign = checkpoint;
    foreign[0] = 0;
    assert!(
        p.session
            .restore_state(&mut p.exported.host(), &foreign)
            .is_err()
    );
}
