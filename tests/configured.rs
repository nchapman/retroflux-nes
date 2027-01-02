//! The libretro loader allows one load per process, so configured launch
//! runs in its own integration test binary, separate from default parity.
mod support;

use retroflux_sdk::host::SaveState;
use support::parity::Parity;

impl Parity {
    fn check_display(&self, height: u32, aspect: f32, grayscale: bool) {
        let geometry = self.native.av.changes().last().unwrap().geometry;
        assert_eq!((geometry.width, geometry.height), (256, height));
        assert_eq!(geometry.aspect_ratio, Some(aspect));
        let frame = self.native.video.last_frame().unwrap();
        assert_eq!((frame.width, frame.height), (256, height));
        assert_eq!(frame.format, retroflux_sdk::PixelFormat::Xrgb8888);
        let monochrome = frame.data.as_chunks::<4>().0.iter().all(|&pixel| {
            let [b, g, r, _] = u32::from_ne_bytes(pixel).to_le_bytes();
            r == g && g == b
        });
        assert_eq!(monochrome, grayscale);
    }
}

#[test]
fn export_matches_native_through_configured_launch_live_changes_and_restore() {
    let choices = [
        ("retroflux_nes_palette", "grayscale"),
        ("retroflux_nes_overscan", "full"),
        ("retroflux_nes_aspect", "square"),
        ("retroflux_nes_sprite_limit", "unlimited"),
        ("retroflux_nes_opposing_directions", "neutral"),
        ("retroflux_nes_audio", "reference"),
    ];
    let mut p = Parity::start(&choices);
    // The initial mode must be resolved at load, before the first host step.
    let initial = p.native.session().av_info().geometry;
    assert_eq!((initial.width, initial.height), (256, 240));
    assert_eq!(initial.aspect_ratio, Some(256.0 / 240.0));
    assert_eq!(p.session.options().len(), choices.len());
    for (key, value) in choices {
        let option = p.session.options().iter().find(|o| o.key == key).unwrap();
        assert_eq!(option.value, value);
    }

    p.frames(0, 6);
    // Cancel each opposed axis independently, keeping A and any single direction.
    for (pad, expected) in [(0x71, 0x41), (0xe1, 0x21), (0xf1, 0x01)] {
        p.frame([pad, 0]);
        assert_eq!(p.native.session().system_ram()[1], expected);
    }
    p.check_display(240, 256.0 / 240.0, true);
    let checkpoint = p.native.capture_state().unwrap();
    let framed = p.session.capture_state(&mut p.exported.host()).unwrap();
    let payload = support::normal_machine(&framed, p.native.session().battery().len());
    assert!(framed[payload] == checkpoint);

    for (key, value) in [
        ("retroflux_nes_palette", "reference"),
        ("retroflux_nes_overscan", "cropped"),
        ("retroflux_nes_aspect", "4:3"),
        ("retroflux_nes_sprite_limit", "hardware"),
        ("retroflux_nes_opposing_directions", "allowed"),
    ] {
        p.native.session_mut().set_option(key, value).unwrap();
        p.session.set_option(key, value).unwrap();
    }
    assert_eq!(p.exported.av.changes().len(), 1);
    p.frame([0xf1, 0]);
    assert_eq!(p.exported.av.changes().len(), 2);
    p.check_display(224, 4.0 / 3.0, false);
    assert_eq!(p.native.session().system_ram()[1], 0xf1);

    // The snapshot predates every live change, but host choices are not state.
    p.native.restore_state(&checkpoint).unwrap();
    p.session
        .restore_state(&mut p.exported.host(), &framed)
        .unwrap();
    p.frame([0xf1, 0]);
    p.check_display(224, 4.0 / 3.0, false);
    assert_eq!(p.native.session().system_ram()[1], 0xf1);

    // Grow beyond the cropped mode again and keep the new settings on reset.
    for (key, value) in [
        ("retroflux_nes_overscan", "full"),
        ("retroflux_nes_palette", "grayscale"),
    ] {
        p.native.session_mut().set_option(key, value).unwrap();
        p.session.set_option(key, value).unwrap();
    }
    p.frame([1, 0]);
    p.check_display(240, 4.0 / 3.0, true);
    p.native.reset().unwrap();
    p.session.reset(&mut p.exported.host()).unwrap();
    p.frames(0, 6);
    p.check_display(240, 4.0 / 3.0, true);
}
