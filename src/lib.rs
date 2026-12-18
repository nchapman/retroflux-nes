//! Native SDK adapter for the NES machine.
#![forbid(unsafe_code)]

mod machine;

pub mod apu;
pub mod board;
pub mod cpu;
pub mod ppu;
pub mod rom;
pub mod tables;

pub use machine::{HEIGHT, WIDTH};

use machine::{FPS, Machine, SAMPLE_RATE};
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, Device, Emulator, FrameContext, Geometry,
    InputDescriptor, Region, Step,
};

/// Aspect ratio measured on the pinned core: 8:7 pixel aspect on 256x224,
/// computed in double precision then narrowed like the reference.
const ASPECT: f32 = ((WIDTH as f64 * (8.0 / 7.0)) / HEIGHT as f64) as f32;

/// The NES core: one deterministic machine behind the SDK.
pub struct Core {
    machine: Machine,
}

impl Emulator for Core {
    const INFO: CoreInfo = CoreInfo {
        name: "Retroflux NES",
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["nes"],
        supports_no_content: false,
    };

    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = &[
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 0,
            },
            description: "A",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 1,
            },
            description: "B",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 2,
            },
            description: "Select",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 3,
            },
            description: "Start",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 4,
            },
            description: "Up",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 5,
            },
            description: "Down",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 6,
            },
            description: "Left",
        },
        InputDescriptor {
            port: 0,
            control: Control {
                device: Device::Joypad,
                index: 0,
                id: 7,
            },
            description: "Right",
        },
    ];

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        let bytes = match content {
            Content::Bytes(b) => b,
            Content::None => return Err("the NES core requires a cartridge".into()),
        };
        let rom = rom::parse(bytes)?;
        let machine = Machine::new(&rom)?;
        Ok(Self { machine })
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: WIDTH as u32,
                height: HEIGHT as u32,
                aspect_ratio: Some(ASPECT),
            },
            frames_per_second: FPS,
            sample_rate_hz: SAMPLE_RATE as f64,
        }
    }

    fn region(&self) -> Region {
        Region::Ntsc
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let pads = [frame.joypad(0), frame.joypad(1)];
        self.machine.set_input(pads);
        self.machine.run_frame();
        frame.present_xrgb8888(self.machine.ppu_frame(), WIDTH as u32, HEIGHT as u32, WIDTH)?;
        frame.write_audio(&self.machine.samples)?;
        Ok(Step::Continue)
    }

    fn reset(&mut self) {
        self.machine.reset();
    }
}
