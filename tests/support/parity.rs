#[path = "counter.rs"]
mod counter;

use super::{TestDir, build_export};
use std::fs;

use native_retroflux_nes::Core;
use retroflux_libretro::{Directories, LibretroSession, MemoryRegion};
use retroflux_sdk::host::{Host, SaveRam};
use retroflux_sdk::{Button, Content, Load, Step};
use retroflux_test_host::{
    AudioRecorder, AvHistory, FrameRecorder, ScriptedInput, TestHost, run_steps,
};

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
        let rom = counter::counter_rom();
        let content = temp.0.join("counter.nes");
        fs::write(&content, &rom).unwrap();
        let directories = Directories {
            system: temp.0.join("system"),
            save: temp.0.join("save"),
        };
        let native =
            TestHost::<Core>::load(Load::content(Content::Bytes(&rom)).options(choices)).unwrap();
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

    pub fn cpu_byte(&self, address: usize) -> u8 {
        let session = self.native.session();
        session
            .memory_map()
            .unwrap()
            .view(session)
            .unwrap()
            .read("", address)
            .unwrap()
    }

    fn check_memory(&mut self) {
        let system = self
            .session
            .read_memory(&mut self.exported.host(), MemoryRegion::SystemRam);
        let video = self
            .session
            .read_memory(&mut self.exported.host(), MemoryRegion::VideoRam);
        let native = self.native.session();
        let map = native.memory_map().unwrap();
        let view = map.view(native).unwrap();
        assert_eq!(system.unwrap(), view.system_ram().bytes().as_ref());
        assert_eq!(video.unwrap(), view.video_ram().bytes().as_ref());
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
