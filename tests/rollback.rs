//! Correct retained predictions on the original conformance cartridge.
#[path = "support/counter.rs"]
mod counter;

use native_retroflux_nes::Core;
use retroflux_compare::parity::buttons;
use retroflux_sdk::{Button, Content, Load, StateContext};
use retroflux_test_host::{
    TestHost,
    conformance::{Channel, Checks},
};

#[test]
fn corrected_inputs_match_uninterrupted_peers_in_both_mixers() {
    let rom = counter::counter_rom();
    let load = Load::content(Content::Bytes(&rom));
    let configured = [
        ("retroflux_nes_audio", "reference"),
        ("retroflux_nes_overscan", "full"),
        ("retroflux_nes_aspect", "square"),
        ("retroflux_nes_palette", "grayscale"),
        ("retroflux_nes_sprite_limit", "unlimited"),
        ("retroflux_nes_opposing_directions", "neutral"),
    ];
    let mut route = [buttons(&[(0, Button::Right)]); 14];
    route[8] = buttons(&[(0, Button::A), (0, Button::Left)]);
    route[9] = buttons(&[(0, Button::Left), (0, Button::Right)]);
    route[10] = buttons(&[(0, Button::B), (1, Button::Start)]);
    let predicted = [buttons(&[(0, Button::A)]); 3];
    for (boot, digest) in [
        (
            load,
            "b957c316e2963a6f6dada4ab9c9e8a7619a8e941204edae6781ebe8330f0d740",
        ),
        (
            load.options(&configured),
            "fcaa0f69f67f6800590e41568eff1fde2d8b40427e8a39d11a29bdd2e89928ee",
        ),
    ] {
        let checks = Checks::<Core>::new(boot, &route).memory(&[Channel::System, Channel::Save]);
        checks.rollback(8, &predicted).unwrap();

        // Independently drive a third peer, including an audible pulse and live save.
        let mut peer = TestHost::<Core>::load(boot).unwrap();
        for _ in 0..8 {
            peer.input.push([((0, Button::Right.control()), 1)].into());
        }
        peer.run_frames(8).unwrap();
        let context = StateContext::Rollback;
        let mut bytes = vec![0x55; peer.session().state_bytes_for(context)];
        peer.session().serialize_for(context, &mut bytes).unwrap();
        let battery = peer.save_ram().unwrap();
        assert_eq!(&battery[..2], &[4, 0x80]);
        assert!(bytes.ends_with(&battery));
        checks.rollback_from(8, &predicted, &bytes).unwrap();
        assert_eq!(blake3::hash(&bytes).to_hex().as_str(), digest);
    }
}

#[test]
fn player_one_a_changes_the_export_probe_window() {
    let rom = counter::counter_rom();
    let load = || TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut clean = load();
    let mut wrong = load();
    clean.run_frames(60).unwrap();
    // Independently matched and exchanged on macOS arm64 and wasm32.
    let context = StateContext::Rollback;
    let mut bytes = vec![0xaa; clean.session().state_bytes_for(context)];
    clean.session().serialize_for(context, &mut bytes).unwrap();
    assert_eq!(
        blake3::hash(&bytes).to_hex().as_str(),
        "5b1b76a1b749c9f77730cace6ddbdac866172543d5eaa3741b61234f95cefbc9"
    );
    wrong.run_frames(60).unwrap();
    for _ in 0..3 {
        wrong.input.push([((0, Button::A.control()), 1)].into());
        clean.run_frames(1).unwrap();
        wrong.run_frames(1).unwrap();
        for (host, pad) in [(&clean, 0), (&wrong, 1)] {
            let map = host.session().memory_map().unwrap();
            assert_eq!(map.view(host.session()).unwrap().read("", 1), Some(pad));
            assert_eq!(host.session().battery()[1].get(), pad);
        }
        assert!(clean.capture_state().unwrap() != wrong.capture_state().unwrap());
    }
}
