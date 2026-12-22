//! Host preferences, independent of cartridge state and snapshot format.

use crate::machine::{FPS, SAMPLE_RATE};
use crate::ppu::{HEIGHT, LINES, WIDTH};
use retroflux_sdk::{
    AvInfo, Button, CoreError, CoreOption, Geometry, InputDescriptor, Joypad, OptionMetadata,
};
use std::io::Read;

pub(crate) const AUDIO: &str = "retroflux_nes_audio";
const PALETTE: &str = "retroflux_nes_palette";
const OVERSCAN: &str = "retroflux_nes_overscan";
const ASPECT: &str = "retroflux_nes_aspect";
const SPRITES: &str = "retroflux_nes_sprite_limit";
const DIRECTIONS: &str = "retroflux_nes_opposing_directions";

pub(crate) const OPTIONS: &[CoreOption] = &[
    CoreOption {
        key: PALETTE,
        description: "Color palette",
        default: "reference",
        values: &["reference", "vivid", "soft", "grayscale", "custom"],
    },
    CoreOption {
        key: OVERSCAN,
        description: "Vertical overscan",
        default: "cropped",
        values: &["cropped", "full"],
    },
    CoreOption {
        key: ASPECT,
        description: "Aspect ratio",
        default: "reference",
        values: &["reference", "4:3", "square"],
    },
    CoreOption {
        key: SPRITES,
        description: "Sprite limit per scanline",
        default: "hardware",
        values: &["hardware", "unlimited"],
    },
    CoreOption {
        key: DIRECTIONS,
        description: "Opposing directions",
        default: "allowed",
        values: &["allowed", "neutral"],
    },
    CoreOption {
        key: AUDIO,
        description: "Audio mixer (restart)",
        default: "bandlimited",
        values: &["bandlimited", "reference"],
    },
];

pub(crate) const METADATA: &[OptionMetadata] = &[
    OptionMetadata {
        key: PALETTE,
        category: "",
        info: "Custom reads a 192-byte RGB palette from the path in RETROFLUX_NES_PALETTE.",
        labels: &["Reference", "Vivid", "Soft", "Grayscale", "Custom"],
    },
    OptionMetadata {
        key: OVERSCAN,
        category: "",
        info: "Crop eight lines at each edge or display the entire raster.",
        labels: &["Cropped (256×224)", "Full (256×240)"],
    },
    OptionMetadata {
        key: ASPECT,
        category: "",
        info: "Reference uses 8:7 pixels. Square pixels preserve the raw image proportions.",
        labels: &["Reference", "4:3", "Square pixels"],
    },
    OptionMetadata {
        key: SPRITES,
        category: "",
        info: "Drawing more than eight sprites can reduce flicker but may reveal hidden graphics.",
        labels: &["Hardware (8)", "Unlimited (64)"],
    },
    OptionMetadata {
        key: DIRECTIONS,
        category: "",
        info: "Neutral cancels Up + Down and Left + Right independently on both controllers.",
        labels: &["Allowed", "Neutral"],
    },
    OptionMetadata {
        key: AUDIO,
        category: "",
        info: "Band-limited reduces aliasing before 48 kHz output. Load states in the same mixer mode.",
        labels: &["Band-limited (4×)", "Reference"],
    },
];

const fn input(port: u32, button: Button, description: &'static str) -> InputDescriptor {
    InputDescriptor {
        port,
        control: button.control(),
        description,
    }
}

pub(crate) const INPUTS: &[InputDescriptor] = &[
    input(0, Button::A, "A"),
    input(0, Button::B, "B"),
    input(0, Button::Select, "Select"),
    input(0, Button::Start, "Start"),
    input(0, Button::Up, "Up"),
    input(0, Button::Down, "Down"),
    input(0, Button::Left, "Left"),
    input(0, Button::Right, "Right"),
    input(1, Button::A, "A"),
    input(1, Button::B, "B"),
    input(1, Button::Select, "Select"),
    input(1, Button::Start, "Start"),
    input(1, Button::Up, "Up"),
    input(1, Button::Down, "Down"),
    input(1, Button::Left, "Left"),
    input(1, Button::Right, "Right"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Aspect {
    #[default]
    Reference,
    FourThree,
    Square,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Display {
    full: bool,
    aspect: Aspect,
}

impl Display {
    pub(crate) fn height(self) -> usize {
        if self.full { LINES } else { HEIGHT }
    }

    pub(crate) fn av_info(self) -> AvInfo {
        let height = self.height();
        let aspect = match self.aspect {
            // The pinned core computes this in double precision before narrowing.
            Aspect::Reference => (WIDTH as f64 * (8.0 / 7.0)) / height as f64,
            Aspect::FourThree => 4.0 / 3.0,
            Aspect::Square => WIDTH as f64 / height as f64,
        };
        AvInfo {
            geometry: Geometry {
                width: WIDTH as u32,
                height: height as u32,
                aspect_ratio: Some(aspect as f32),
            },
            frames_per_second: FPS,
            sample_rate_hz: SAMPLE_RATE as f64,
        }
    }
}

#[derive(Default)]
pub(crate) enum Palette {
    #[default]
    Reference,
    Vivid,
    Soft,
    Grayscale,
    Custom(Box<[u32; 64]>),
}

fn read_palette(mut file: impl Read) -> Option<Box<[u32; 64]>> {
    let mut bytes = [0; 192];
    file.read_exact(&mut bytes).ok()?;
    if file.read(&mut [0]).ok()? != 0 {
        return None;
    }
    Some(Box::new(std::array::from_fn(|i| {
        let [r, g, b] = bytes.as_chunks::<3>().0[i];
        u32::from_be_bytes([0, r, g, b])
    })))
}

fn custom_palette() -> Option<Palette> {
    let path = std::path::PathBuf::from(std::env::var_os("RETROFLUX_NES_PALETTE")?);
    if !path.is_file() {
        return None;
    }
    read_palette(std::fs::File::open(path).ok()?).map(Palette::Custom)
}

#[derive(Default)]
pub(crate) struct Settings {
    pub display: Display,
    pub palette: Palette,
    pub palette_warning: bool,
    pub unlimited: bool,
    pub reference_audio: bool,
    neutral: bool,
}

impl Settings {
    pub fn set(&mut self, key: &str, value: &str) -> Result<(), CoreError> {
        match (key, value) {
            (AUDIO, "reference" | "bandlimited") => self.reference_audio = value == "reference",
            (OVERSCAN, "cropped" | "full") => self.display.full = value == "full",
            (ASPECT, "reference") => self.display.aspect = Aspect::Reference,
            (ASPECT, "4:3") => self.display.aspect = Aspect::FourThree,
            (ASPECT, "square") => self.display.aspect = Aspect::Square,
            (SPRITES, "hardware" | "unlimited") => self.unlimited = value == "unlimited",
            (DIRECTIONS, "allowed" | "neutral") => self.neutral = value == "neutral",
            (PALETTE, _) => {
                self.palette = match value {
                    "reference" => Palette::Reference,
                    "vivid" => Palette::Vivid,
                    "soft" => Palette::Soft,
                    "grayscale" => Palette::Grayscale,
                    "custom" if matches!(self.palette, Palette::Custom(_)) => return Ok(()),
                    "custom" => custom_palette().unwrap_or_default(),
                    _ => return Err(format!("unknown palette {value:?}").into()),
                };
                self.palette_warning =
                    value == "custom" && matches!(self.palette, Palette::Reference);
            }
            _ => return Err(format!("invalid NES option {key:?}={value:?}").into()),
        }
        Ok(())
    }

    pub fn pad(&self, mut pad: Joypad) -> Joypad {
        if self.neutral {
            for (a, b) in [(Button::Up, Button::Down), (Button::Left, Button::Right)] {
                if pad.pressed(a) && pad.pressed(b) {
                    pad.0 &= !((1 << a as u32) | (1 << b as u32));
                }
            }
        }
        pad
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_ports_describe_the_buttons_actually_sampled() {
        for port in [0, 1] {
            let descriptors: Vec<_> = INPUTS.iter().filter(|d| d.port == port).collect();
            assert_eq!(descriptors.len(), 8);
            for descriptor in descriptors {
                let button = descriptor.description.parse::<Button>().unwrap();
                assert_eq!(descriptor.control, button.control());
            }
        }
    }

    #[test]
    fn custom_palettes_require_exactly_64_rgb_triples() {
        let bytes = std::array::from_fn::<_, 193, _>(|i| i as u8);
        let colors = read_palette(&bytes[..192]).unwrap();
        assert_eq!(colors[0], 0x000102);
        assert_eq!(colors[63], 0xbdbebf);
        for size in [0, 191, 193] {
            assert!(read_palette(&bytes[..size]).is_none());
        }
    }
}
