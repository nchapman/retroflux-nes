//! The native SDK adapter and the libretro export are one machine. Over a
//! cartridge that reacts to input on screen and in sound, and counts frames
//! into system RAM and battery RAM, both sides are compared frame by frame:
//! video, audio, the system RAM view, reset, snapshots restored across sides,
//! and battery RAM the host owns.

mod support;

use std::collections::HashSet;
use std::fs;

use native_retroflux_nes::Core;
use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, SaveRam, SaveState, Step};
use retroflux_input::ScriptedInput;
use retroflux_libretro::{Directories, LibretroSession, MemoryRegion};
use retroflux_runtime::{AvHistory, run_steps};
use retroflux_sdk::{Button, Content};
use retroflux_test_host::TestHost;
use retroflux_video::FrameRecorder;

/// NROM cartridge with a battery: once the PPU warms up, every vblank reads
/// port 0 into `$01`, sets the backdrop colour from its low nibble, moves
/// sprite 0 to that x position, retriggers pulse 1 at a period from it, and
/// counts frames into `$00` and battery `$6000` (the pad goes to `$6001`).
fn counter_rom() -> Vec<u8> {
    let code: &[u8] = &[
        0x78, 0xd8, 0xa2, 0xff, 0x9a, // SEI CLD LDX #$FF TXS
        0xa2, 0x40, 0x8e, 0x17, 0x40, // LDX #$40 STX $4017
        0xa9, 0x00, 0x8d, 0x00, 0x20, 0x8d, 0x01, 0x20, // LDA #0 STA $2000 STA $2001
        0xa2, 0x00, 0x9d, 0x00, 0x02, 0xe8, 0xd0, 0xfa, // clear sprite page 2
        0xad, 0x02, 0x20, 0xad, 0x02, 0x20, 0x10, 0xfb, // wait for vblank 1
        0xad, 0x02, 0x20, 0xad, 0x02, 0x20, 0x10, 0xfb, // wait for vblank 2
        0xa9, 0x00, 0x8d, 0x06, 0x20, 0x8d, 0x06, 0x20, // PPU address 0
        0xa2, 0x08, 0xa9, 0xff, 0x8d, 0x07, 0x20, 0xca, 0xd0, 0xfa, // tile 0 plane 0
        0xa2, 0x08, 0xa9, 0x00, 0x8d, 0x07, 0x20, 0xca, 0xd0, 0xfa, // tile 0 plane 1
        0xa9, 0x3f, 0x8d, 0x06, 0x20, 0xa9, 0x11, 0x8d, 0x06, 0x20, 0xa9, 0x21, 0x8d, 0x07,
        0x20, // palette entry 1 = $21
        0xa9, 0x20, 0x8d, 0x06, 0x20, 0xa9, 0x00, 0x8d, 0x06, 0x20, 0xa9, 0x00, 0x8d, 0x07,
        0x20, // nametable 0,0 = tile 0
        0xa9, 0x1f, 0x8d, 0x00, 0x40, 0xa9, 0x80, 0x8d, 0x01, 0x40, // pulse 1 loud, no sweep
        0xa9, 0x01, 0x8d, 0x15, 0x40, // enable pulse 1
        0xa9, 0x1e, 0x8d, 0x01, 0x20, // background and sprites on
        // vbl: LDA $2002 ... BPL vbl
        0xad, 0x02, 0x20, 0x10, 0xfb, 0xa9, 0x01, 0x8d, 0x16, 0x40, 0xa9, 0x00, 0x8d, 0x16,
        0x40, // strobe
        0xa2, 0x08, 0xa0, 0x00, // X = 8 bits, Y = pad byte
        // rd: LDA $4016 LSR TYA ROR TAY DEX BNE rd
        0xad, 0x16, 0x40, 0x4a, 0x98, 0x6a, 0xa8, 0xca, 0xd0, 0xf6, 0x84, 0x01, 0x8c, 0x03,
        0x02, // STY $01 STY $0203
        0xa9, 0x0a, 0x8d, 0x00, 0x02, 0xa9, 0x00, 0x8d, 0x01, 0x02, 0x8d, 0x02,
        0x02, // sprite 0: y 10, tile 0, palette 0
        0x98, 0x29, 0x0f, 0x09, 0x10, 0x85, 0x04, // A = $10 | pad & $0F
        0xa9, 0x3f, 0x8d, 0x06, 0x20, 0xa9, 0x00, 0x8d, 0x06, 0x20, 0xa5, 0x04, 0x8d, 0x07,
        0x20, // backdrop = A
        0x98, 0x8d, 0x02, 0x40, 0xa9, 0x08, 0x8d, 0x03, 0x40, // pulse period = pad
        0xe6, 0x00, 0xee, 0x00, 0x60, 0x8c, 0x01, 0x60, // INC $00 INC $6000 STY $6001
        0xa9, 0x02, 0x8d, 0x14, 0x40, // OAM DMA page 2
        0x4c, 0x78, 0x80, // JMP vbl
        0x40, 0x40, // NMI, IRQ: RTI
    ];
    let mut prg = vec![0xea; 16 * 1024];
    prg[..code.len()].copy_from_slice(code);
    prg[0x3ffa..0x3ffc].copy_from_slice(&[0xd7, 0x80]);
    prg[0x3ffc..0x3ffe].copy_from_slice(&[0x00, 0x80]);
    prg[0x3ffe..0x4000].copy_from_slice(&[0xd8, 0x80]);
    let mut v = vec![0u8; 16];
    v[..4].copy_from_slice(b"NES\x1a");
    v[4] = 1; // 16 KiB PRG, mirrored
    v[5] = 0; // 8 KiB CHR RAM
    v[6] = 0x02; // battery
    v.extend_from_slice(&prg);
    v
}

/// Pad bytes that change every frame, as the NES reads them (A in bit 0).
fn pads(frame: usize) -> [u8; 2] {
    let mix = (frame as u32)
        .wrapping_mul(0x9e37_79b1)
        .wrapping_add(0x1234_5678);
    [(mix >> 13) as u8, ((mix >> 21) as u8) ^ (mix as u8)]
}

fn push(input: &mut ScriptedInput, pads: [u8; 2]) {
    /// SDK buttons in NES read order, with the pad bit each one is.
    const ORDER: [(Button, u8); 8] = [
        (Button::A, 0x01),
        (Button::B, 0x02),
        (Button::Select, 0x04),
        (Button::Start, 0x08),
        (Button::Up, 0x10),
        (Button::Down, 0x20),
        (Button::Left, 0x40),
        (Button::Right, 0x80),
    ];
    let snapshot = pads
        .iter()
        .enumerate()
        .flat_map(|(port, &pad)| {
            ORDER
                .iter()
                .map(move |&(b, bit)| ((port as u32, b.control()), i16::from(pad & bit != 0)))
        })
        .collect();
    input.push(snapshot);
}

#[derive(Default)]
struct Capture {
    video: FrameRecorder,
    audio: AudioRecorder,
    input: ScriptedInput,
    av: AvHistory,
}

impl Capture {
    fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.av,
        }
    }
}

/// Both sides, run in lockstep.
struct Parity {
    native: TestHost<Core>,
    exported: Capture,
    session: LibretroSession,
}

impl Parity {
    fn frame(&mut self, pads: [u8; 2]) {
        push(&mut self.native.input, pads);
        push(&mut self.exported.input, pads);
        let start = self.native.audio.samples().len();
        assert_eq!(self.native.run_frames(1).unwrap(), Step::Continue);
        assert_eq!(
            run_steps(&mut self.session, &mut self.exported.host(), 1).unwrap(),
            Step::Continue
        );
        let exported = &self.exported;
        assert_eq!(exported.av.changes(), self.native.av.changes());
        assert_eq!(
            exported.video.presentations(),
            self.native.video.presentations()
        );
        assert_eq!(exported.video.last_frame(), self.native.video.last_frame());
        assert_eq!(
            exported.audio.samples()[start..],
            self.native.audio.samples()[start..]
        );
        self.check_memory();
    }

    fn check_memory(&mut self) {
        let system = self
            .session
            .read_memory(&mut self.exported.host(), MemoryRegion::SystemRam);
        assert_eq!(system.unwrap(), self.native.session().system_ram());
        let mut battery = vec![0; self.native.session().battery().len()];
        self.session
            .read_save_ram(&mut self.exported.host(), &mut battery)
            .unwrap();
        let native: Vec<u8> = self
            .native
            .session()
            .battery()
            .iter()
            .map(|c| c.get())
            .collect();
        assert_eq!(battery, native);
    }

    fn frames(&mut self, first: usize, count: usize) {
        for f in first..first + count {
            self.frame(pads(f));
        }
    }

    fn counter(&mut self) -> u8 {
        self.native.session().battery()[0].get()
    }
}

#[test]
fn export_matches_native_through_input_reset_snapshots_and_battery() {
    let library = support::build_export();
    let temp = support::TestDir::new("parity");
    let rom = counter_rom();
    let content = temp.0.join("counter.nes");
    fs::write(&content, &rom).unwrap();
    let directories = Directories {
        system: temp.0.join("system"),
        save: temp.0.join("save"),
    };

    let native = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut exported = Capture::default();
    let core = retroflux_nes_export_host::open(&library).unwrap();
    let session = core
        .start(&mut exported.host(), Some(&content), directories)
        .unwrap();
    let mut p = Parity {
        native,
        exported,
        session,
    };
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
    // Both sides refuse a corrupt snapshot. A refused restore ends the session,
    // so there is nothing left to close afterwards; the machine-level test
    // covers what a refusal leaves behind.
    let mut trailing = checkpoint.clone();
    trailing.push(0);
    assert!(p.native.restore_state(&trailing).is_err());
    let mut foreign = checkpoint;
    foreign[0] = 0;
    assert!(
        p.session
            .restore_state(&mut p.exported.host(), &foreign)
            .is_err()
    );
}
