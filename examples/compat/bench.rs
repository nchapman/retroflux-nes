//! The pinned benchmark loads a fresh, unconfigured emulator for each pass.
//! Bind the workload settings here without changing the public core's defaults.
use native_retroflux_nes::Core;
use retroflux_sdk::{AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Step};

pub struct Reference(Core);

impl Emulator for Reference {
    const INFO: CoreInfo = Core::INFO;

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Core::load_configured(content, crate::compat::OPTIONS).map(Self)
    }

    fn av_info(&self) -> AvInfo {
        self.0.av_info()
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.0.run_frame(frame)
    }

    fn save_ram_bytes(&self) -> usize {
        self.0.save_ram_bytes()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        self.0.init_save_ram(bytes);
    }

    fn state_bytes(&self) -> usize {
        self.0.state_bytes()
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.0.serialize(bytes)
    }

    fn unserialize(&mut self, bytes: &[u8]) -> Result<(), CoreError> {
        self.0.unserialize(bytes)
    }

    fn reset(&mut self) {
        self.0.reset();
    }
}
