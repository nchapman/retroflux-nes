//! Native SDK adapter for the NES machine.
//!
//! [`Core`] runs one `Machine` and publishes what the host owns:
//! the 2 KiB system RAM as a memory view, the cartridge's battery window as
//! save RAM (copied in before and out after every frame), and a versioned
//! snapshot of everything but the ROM images and the frame output. A snapshot
//! is validated against the loaded content before anything changes, so a
//! refused restore leaves the machine as it was.
#![forbid(unsafe_code)]

mod four_score;
mod machine;
mod options;
#[cfg(feature = "profile")]
pub mod profile;
#[cfg(feature = "registers")]
pub mod registers;
mod snapshot;
#[cfg(feature = "watch")]
mod watch;

pub mod apu;
pub mod board;
pub mod cpu;
pub mod ppu;
pub mod rom;
pub mod tables;

pub use machine::{HEIGHT, WIDTH};
pub use snapshot::SnapshotError;

use machine::Machine;
use options::{Display, Settings};
use retroflux_sdk::{
    AvInfo, Content, CoreError, CoreInfo, CoreOption, Emulator, FrameContext, InputDescriptor,
    OptionMetadata, Region, Step,
};

/// The NES core: one deterministic machine behind the SDK.
pub struct Core {
    machine: Machine,
    /// Snapshot size for the loaded content.
    state_bytes: usize,
    settings: Settings,
    // The host may reject a live AV change. Keep presenting the accepted mode.
    display: Display,
    options_pending: bool,
}

impl Core {
    fn run(
        &mut self,
        frame: &mut FrameContext<'_>,
        run: impl FnOnce(&mut Machine),
    ) -> Result<Step, CoreError> {
        if self.options_pending {
            self.apply_options(frame);
        }
        let pads = [0, 1].map(|port| self.settings.pad(frame.joypad(port)));
        // The host owns the battery: its bytes go in before the frame and come
        // back out after it, so a save restored between frames takes effect at
        // once and a snapshot restore never rolls them back.
        for (cell, byte) in frame.save_ram().iter().zip(self.machine.save_ram_mut()) {
            *byte = cell.get();
        }
        self.machine.set_input(pads);
        run(&mut self.machine);
        for (cell, byte) in frame.save_ram().iter().zip(self.machine.save_ram()) {
            cell.set(*byte);
        }
        frame.present_xrgb8888(
            self.machine.ppu_frame(),
            WIDTH as u32,
            self.display.height() as u32,
            WIDTH,
        )?;
        frame.write_audio(self.machine.samples())?;
        Ok(Step::Continue)
    }

    // Frontends may send every option in one batch. Rebuild presentation
    // tables just once, before emitting any pixels in the new mode.
    fn apply_options(&mut self, frame: &mut FrameContext<'_>) {
        if self.settings.display != self.display {
            if frame.configure(self.settings.display.av_info()) {
                self.display = self.settings.display;
            } else {
                self.settings.display = self.display;
                frame.message(
                    "Video mode rejected. Reload the cartridge to apply it.",
                    180,
                );
            }
        }
        if std::mem::take(&mut self.settings.palette_warning) {
            frame.message(
                "Cannot read custom NES palette. Using the reference palette.",
                180,
            );
        }
        self.machine.configure_video(&self.settings);
        self.options_pending = false;
    }
}

impl Emulator for Core {
    const INFO: CoreInfo = CoreInfo {
        name: "Retroflux NES",
        version: env!("CARGO_PKG_VERSION"),
        extensions: &["nes"],
        supports_no_content: false,
    };

    // Machine::restore decodes into an owned clone. Even non-serialized
    // adapter state (including options_pending) changes only on success.
    const ATOMIC_RESTORE: bool = true;
    const INPUT_DESCRIPTORS: &'static [InputDescriptor] = options::INPUTS;
    const OPTIONS: &'static [CoreOption] = options::OPTIONS;
    const STARTUP_ONLY_OPTIONS: &'static [&'static str] = &[options::AUDIO];
    const OPTION_METADATA: &'static [OptionMetadata] = options::METADATA;

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Self::load_configured(content, &[])
    }

    fn load_configured(content: Content<'_>, options: &[(&str, &str)]) -> Result<Self, CoreError> {
        let bytes = match content {
            Content::Bytes(b) => b,
            Content::None => return Err("the NES core requires a cartridge".into()),
        };
        let rom = rom::parse(bytes)?;
        let mut machine = Machine::new(&rom).map_err(|error| -> CoreError {
            if rom.nes2 && matches!(error, rom::RomError::UnsupportedMapper(_)) {
                format!("NES 2.0 submapper {}: {error}", rom.submapper).into()
            } else {
                error.into()
            }
        })?;
        let mut settings = Settings::default();
        for &(key, value) in options {
            settings.set(key, value)?;
        }
        if !settings.reference_audio {
            machine.enable_bandlimited();
        }
        let state_bytes = machine.snapshot_size();
        Ok(Self {
            machine,
            state_bytes,
            display: settings.display,
            options_pending: true,
            settings,
        })
    }

    fn av_info(&self) -> AvInfo {
        self.display.av_info()
    }

    fn set_option(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        if key == options::AUDIO {
            return Err("audio mixer changes require a reload".into());
        }
        self.settings.set(key, value)?;
        self.options_pending = true;
        Ok(())
    }

    fn region(&self) -> Region {
        Region::Ntsc
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.run(frame, Machine::run_frame)
    }

    fn system_ram(&self) -> &[u8] {
        self.machine.system_ram()
    }

    fn save_ram_bytes(&self) -> usize {
        self.machine.save_ram().len()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        // A trainer can seed the battery window. A host save, if present,
        // replaces these power-on bytes before the first step.
        bytes.copy_from_slice(self.machine.save_ram());
    }

    fn state_bytes(&self) -> usize {
        self.state_bytes
    }

    fn reset(&mut self) {
        self.machine.reset();
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        if bytes.len() != self.state_bytes {
            return Err(SnapshotError::Length.into());
        }
        self.machine.encode(bytes)?;
        Ok(())
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        if bytes.len() != self.state_bytes {
            return Err(SnapshotError::Length.into());
        }
        // Machine::restore validates the header before cloning and commits
        // only a fully decoded record. Host settings and battery stay put.
        self.machine.restore(bytes)?;
        self.options_pending = true;
        Ok(())
    }
}
