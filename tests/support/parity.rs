use super::{TestDir, build_export};
use std::fs;

use native_retroflux_nes::Core;
use retroflux_audio::AudioRecorder;
use retroflux_core::{Host, SaveRam, Step};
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
pub fn pads(frame: usize) -> [u8; 2] {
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
pub struct Capture {
    video: FrameRecorder,
    audio: AudioRecorder,
    input: ScriptedInput,
    pub av: AvHistory,
}

impl Capture {
    pub fn host(&mut self) -> Host<'_> {
        Host {
            video: &mut self.video,
            audio: &mut self.audio,
            input: &mut self.input,
            av: &mut self.av,
        }
    }
}

/// Both sides, run in lockstep.
pub struct Parity {
    pub native: TestHost<Core>,
    pub exported: Capture,
    pub session: LibretroSession,
    _temp: TestDir,
}

impl Parity {
    pub fn start(choices: &[(&str, &str)]) -> Self {
        let library = build_export();
        let temp = TestDir::new("parity");
        let rom = counter_rom();
        let content = temp.0.join("counter.nes");
        fs::write(&content, &rom).unwrap();
        let directories = Directories {
            system: temp.0.join("system"),
            save: temp.0.join("save"),
        };
        let native = TestHost::<Core>::load_with_options(Content::Bytes(&rom), choices).unwrap();
        let mut exported = Capture::default();
        let core = retroflux_nes_export_host::open(&library).unwrap();
        let preferences = choices
            .iter()
            .map(|&(key, value)| (key.to_owned(), value.to_owned()))
            .collect();
        let session = core
            .start_with_options(
                &mut exported.host(),
                Some(&content),
                directories,
                preferences,
            )
            .unwrap();
        Self {
            native,
            exported,
            session,
            _temp: temp,
        }
    }

    pub fn frame(&mut self, pads: [u8; 2]) {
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

    pub fn frames(&mut self, first: usize, count: usize) {
        for f in first..first + count {
            self.frame(pads(f));
        }
    }
}
