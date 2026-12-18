//! Native SDK adapter for the synthetic machine.
#![forbid(unsafe_code)]

mod machine;

use machine::{HEIGHT, Machine, WIDTH};
use retroflux_sdk::{
    AvInfo, Content, Control, CoreError, CoreInfo, Device, Emulator, FrameContext, Geometry,
    Pixels, Step, StereoSample,
};

const FPS: usize = 60;
const SAMPLE_RATE: usize = 48_000;

/// Joypad B reverses the bar.
pub const REVERSE: Control = Control {
    device: Device::Joypad,
    index: 0,
    id: 0,
};

/// No-content fixture; replace the machine before claiming system support.
pub struct Core(Machine);

impl Emulator for Core {
    const INFO: CoreInfo = CoreInfo {
        name: env!("CARGO_PKG_NAME"),
        version: env!("CARGO_PKG_VERSION"),
        extensions: &[],
        supports_no_content: true,
    };

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        match content {
            Content::None => Ok(Self(Machine::default())),
            Content::Bytes(_) => Err("the synthetic fixture takes no content".into()),
        }
    }

    fn av_info(&self) -> AvInfo {
        AvInfo {
            geometry: Geometry {
                width: WIDTH as u32,
                height: HEIGHT as u32,
                aspect_ratio: None,
            },
            frames_per_second: FPS as f64,
            sample_rate_hz: SAMPLE_RATE as f64,
        }
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        let pixels = self.0.step(frame.input(0, REVERSE) != 0);
        frame.present(Pixels::Rgb565(&pixels));
        let samples: [_; SAMPLE_RATE / FPS] = std::array::from_fn(|i| {
            let left = if i % 100 < 50 { 2048 } else { -2048 };
            StereoSample { left, right: -left }
        });
        frame.write_audio(&samples)?;
        Ok(Step::Continue)
    }

    fn reset(&mut self) {
        self.0 = Machine::default();
    }
}
