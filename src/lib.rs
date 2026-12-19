//! Native SDK adapter for the NES machine.
//!
//! [`Core`] runs one `Machine` and publishes what the host owns:
//! the 2 KiB system RAM as a memory view, the cartridge's battery window as
//! save RAM (copied in before and out after every frame), and a versioned
//! snapshot of everything but the ROM images and the frame output. A snapshot
//! is validated against the loaded content before anything changes, so a
//! refused restore leaves the machine as it was.
#![forbid(unsafe_code)]

mod machine;
mod snapshot;

pub mod apu;
pub mod board;
pub mod cpu;
pub mod ppu;
pub mod rom;
pub mod tables;

pub use machine::{HEIGHT, WIDTH};
pub use snapshot::SnapshotError;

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
    /// The parsed cartridge: a snapshot restores into a fresh machine of the same content.
    rom: rom::Rom,
    /// Snapshot size for the loaded content.
    state_bytes: usize,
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
        let state_bytes = machine.snapshot().len();
        Ok(Self {
            machine,
            rom,
            state_bytes,
        })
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
        // The host owns the battery: its bytes go in before the frame and come
        // back out after it, so a save restored between frames takes effect at
        // once and a snapshot restore never rolls them back.
        for (cell, byte) in frame.save_ram().iter().zip(self.machine.save_ram_mut()) {
            *byte = cell.get();
        }
        self.machine.set_input(pads);
        self.machine.run_frame();
        for (cell, byte) in frame.save_ram().iter().zip(self.machine.save_ram()) {
            cell.set(*byte);
        }
        frame.present_xrgb8888(self.machine.ppu_frame(), WIDTH as u32, HEIGHT as u32, WIDTH)?;
        frame.write_audio(&self.machine.samples)?;
        Ok(Step::Continue)
    }

    fn system_ram(&self) -> &[u8] {
        self.machine.system_ram()
    }

    fn save_ram_bytes(&self) -> usize {
        self.machine.save_ram().len()
    }

    fn state_bytes(&self) -> usize {
        self.state_bytes
    }

    fn reset(&mut self) {
        self.machine.reset();
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        for (dst, src) in bytes.iter_mut().zip(self.machine.snapshot()) {
            *dst = src;
        }
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        let mut fresh = Machine::new(&self.rom)?;
        fresh.restore(bytes)?;
        self.machine = fresh;
        Ok(())
    }
}
