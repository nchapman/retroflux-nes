use native_retroflux_nes::Core;
use retroflux_sdk::host::AvSink;
use retroflux_sdk::{AvInfo, Content, Load, NativeSession};
use retroflux_test_host::{AudioRecorder, FrameRecorder, TestHost};

fn system_ram(host: &TestHost<Core>) -> Vec<u8> {
    host.session()
        .memory_map()
        .unwrap()
        .layout()
        .system
        .as_ref()
        .unwrap()
        .snapshot()
}

/// Build a minimal NROM image whose reset code writes a palette entry, enables
/// background + sprites, and spins. NMI/IRQ vector to an RTI.
fn tiny_rom() -> Vec<u8> {
    let mut prg = vec![0xeau8; 16 * 1024]; // NOP fill
    let code: &[u8] = &[
        0xa9, 0x3f, // LDA #$3F
        0x8d, 0x06, 0x20, // STA $2006
        0xa9, 0x00, // LDA #$00
        0x8d, 0x06, 0x20, // STA $2006
        0xa9, 0x0f, // LDA #$0F
        0x8d, 0x07, 0x20, // STA $2007
        0xa9, 0x1e, // LDA #$1E
        0x8d, 0x01, 0x20, // STA $2001
        0x4c, 0x14, 0x80, // JMP $8014
        0x40, // RTI at $8017
    ];
    prg[..code.len()].copy_from_slice(code);
    prg[0x3ffa] = 0x17; // NMI -> $8017
    prg[0x3ffb] = 0x80;
    prg[0x3ffc] = 0x00; // reset -> $8000
    prg[0x3ffd] = 0x80;
    prg[0x3ffe] = 0x17; // IRQ -> $8017
    prg[0x3fff] = 0x80;
    let mut v = vec![0u8; 16];
    v[..4].copy_from_slice(b"NES\x1a");
    v[4] = 1; // 16 KiB PRG
    v[5] = 1; // 8 KiB CHR
    v[6] = 0x01; // vertical mirroring
    v.extend_from_slice(&prg);
    v.extend_from_slice(&vec![0; 8 * 1024]);
    v
}

#[test]
fn rejects_no_content() {
    assert!(TestHost::<Core>::load(Content::None).is_err());
}

#[test]
fn rejects_garbage() {
    assert!(TestHost::<Core>::load(Content::Bytes(&[0; 32])).is_err());
}

#[test]
fn unsupported_mapper_reports_header_and_supported_ids() {
    let mut rom = tiny_rom();
    rom[6] = 0xb0;
    for (flags, mapper) in [(0, "mapper 11"), (0x08, "mapper 267")] {
        rom[7] = flags;
        rom[8] = 0x31;
        let error = Load::content(Content::Bytes(&rom))
            .build::<Core>()
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains(mapper), "{error}");
        assert_eq!(error.contains("submapper 3"), flags == 8, "{error}");
        assert!(error.contains("0, 1, 2, 3, 4, 5, 7"), "{error}");
    }
}

#[test]
fn first_reset_reads_use_live_battery_and_new_input_on_both_ports() {
    use retroflux_sdk::Button;

    let mut rom = tiny_rom();
    rom[6] |= 2;
    let code = [
        0xad, 0, 0x60, 0x85, 0, // $6000 -> $00
        0xa9, 1, 0x8d, 0x16, 0x40, 0xa9, 0, 0x8d, 0x16, 0x40, // strobe
        0xad, 0x16, 0x40, 0x29, 1, 0x85, 1, // P1 A -> $01
        0xad, 0x17, 0x40, 0x29, 1, 0x85, 2, // P2 A -> $02
        0x4c, 0x1d, 0x80, // spin until reset
    ];
    rom[16..][..code.len()].copy_from_slice(&code);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let a = Button::A.control();
    host.input.push([((0, a), 1)].into_iter().collect());
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..3], &[0, 1, 0]);
    let checkpoint = host.capture_state().unwrap();
    host.restore_save_ram(&vec![0x55; 8192]).unwrap();
    host.restore_state(&checkpoint).unwrap();
    host.reset().unwrap();
    host.input.push([((1, a), 1)].into_iter().collect());
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..3], &[0x55, 0, 1]);
}

#[test]
fn bandlimited_audio_resumes_the_same_pulse_and_rejects_cross_mode_states() {
    let mut rom = tiny_rom();
    // Enable pulse 1, continuous constant volume, start the timer and loop.
    rom[16..39].copy_from_slice(&[
        0xa9, 1, 0x8d, 0x15, 0x40, 0xa9, 0xbf, 0x8d, 0x00, 0x40, 0xa9, 0x37, 0x8d, 0x02, 0x40,
        0xa9, 0x08, 0x8d, 0x03, 0x40, 0x4c, 0x14, 0x80,
    ]);
    let key = "retroflux_nes_audio";
    let load = Load::content(Content::Bytes(&rom));
    let mut reference = TestHost::<Core>::load(load.options(&[(key, "reference")])).unwrap();
    let mut host = TestHost::<Core>::load(load).unwrap();
    assert!(host.session_mut().set_option(key, "reference").is_err());
    host.run_frames(3).unwrap();
    let state = host.capture_state().unwrap();
    let start = host.audio.samples().len();
    host.run_frames(5).unwrap();
    reference.run_frames(8).unwrap();
    let pcm = |h: &TestHost<Core>| h.audio.samples().iter().map(|s| s.left).collect::<Vec<_>>();
    let expected = pcm(&host);
    assert_eq!(expected.len(), reference.audio.samples().len());
    assert_ne!(expected, pcm(&reference));
    let mut fresh = TestHost::<Core>::load(load.options(&[(key, "bandlimited")])).unwrap();
    fresh.restore_state(&state).unwrap();
    fresh.run_frames(5).unwrap();
    assert_eq!(pcm(&fresh), &expected[start..]);
    let other = reference.capture_state().unwrap();
    assert_eq!(other.len(), state.len());
    assert!(reference.restore_state(&state).is_err());
    assert!(host.restore_state(&other).is_err());
}

#[test]
fn runs_frames_with_ntsc_geometry_and_audio() {
    let rom = tiny_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(10).unwrap();
    let frame = host.video.last_frame().unwrap();
    assert_eq!((frame.width, frame.height), (256, 224));
    assert_eq!(host.video.presentations(), 10);
    // ~798.67 samples per frame; 10 frames must be near 7987, not a fixed 8000.
    let n = host.audio.samples().len();
    assert!((7980..=7995).contains(&n), "audio samples {n}");
}

#[test]
fn rejected_live_geometry_keeps_the_previous_mode_until_another_request() {
    struct FixedHeight(usize);
    impl AvSink for FixedHeight {
        fn configure(&mut self, info: AvInfo) -> bool {
            self.0 += 1;
            info.geometry.height == 224
        }
    }

    let rom = tiny_rom();
    let session = NativeSession::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut host = TestHost::from_session(
        session,
        FrameRecorder::default(),
        AudioRecorder::default(),
        FixedHeight(0),
    );
    host.run_frames(3).unwrap();
    let original = host.session().av_info();
    host.session_mut()
        .set_option("retroflux_nes_overscan", "full")
        .unwrap();
    host.run_frames(2).unwrap();
    assert_eq!(host.av.0, 2, "do not retry rejected modes every frame");
    assert_eq!(host.session().av_info(), original);
    assert_eq!(host.video.last_frame().unwrap().height, 224);
    host.session_mut()
        .set_option("retroflux_nes_aspect", "square")
        .unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(
        host.session().av_info().geometry.aspect_ratio,
        Some(256.0 / 224.0)
    );
}

#[test]
fn reset_returns_to_power_on_output() {
    let rom = tiny_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(5).unwrap();
    let before = host.video.last_frame().unwrap().data.to_vec();
    host.reset().unwrap();
    host.run_frames(5).unwrap();
    let after = host.video.last_frame().unwrap().data.to_vec();
    assert_eq!(before, after);
}

#[test]
fn core_writes_only_complete_snapshots() {
    use retroflux_sdk::Emulator;

    let rom = tiny_rom();
    let mut core = Load::content(Content::Bytes(&rom)).build::<Core>().unwrap();
    let size = core.state_bytes();
    for len in [0, size - 1, size + 1] {
        let mut bytes = vec![0xaa; len];
        assert!(core.serialize(&mut bytes).is_err(), "length {len}");
        assert!(bytes.iter().all(|&byte| byte == 0xaa));
    }
    let mut bytes = vec![0; size];
    core.serialize(&mut bytes).unwrap();
    core.unserialize(&bytes).unwrap();
}

#[test]
fn mmc5_open_slots_keep_the_sdk_state_size_and_round_trip() {
    use retroflux_compare::parity::buttons;
    use retroflux_sdk::Button;
    use retroflux_test_host::conformance::{Checks, Frame};

    let mut rom = tiny_rom();
    rom[6] = 0x50;
    rom[7] = 8;
    // Execute in the last 8 KiB. Select absent RAM in all four other slots.
    let code = [
        0xa9, 4, 0x8d, 0x13, 0x51, 0x8d, 0x14, 0x51, 0x8d, 0x15, 0x51, 0x8d, 0x16, 0x51, 0x4c,
        0x0e, 0xe0,
    ];
    rom[16 + 0x2000..][..code.len()].copy_from_slice(&code);
    rom[16 + 0x3ffc..][..2].copy_from_slice(&0xe000u16.to_le_bytes());
    // $6000 either starts open or loses its backing on the first write.
    for shift in [0, 7] {
        rom[10] = shift;
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        let initial = host.capture_state().unwrap();
        host.run_frames(1).unwrap();
        let open = host.capture_state().unwrap();
        assert_eq!(open.len(), initial.len());
        host.restore_state(&initial).unwrap();
        host.restore_state(&open).unwrap();
        assert_eq!(host.capture_state().unwrap(), open);
        let mut bad = open;
        *bad.last_mut().unwrap() = 1;
        assert!(host.restore_state(&bad).is_err());

        // Rollback compares differently prefilled buffers, including slot padding.
        Checks::<Core>::new(Content::Bytes(&rom), &[Frame::default(); 4])
            .rollback(1, &[buttons(&[(0, Button::A)])])
            .unwrap();
    }
}

#[test]
fn failed_restore_leaves_live_ram_and_the_entire_core_record_untouched() {
    use retroflux_sdk::Emulator;

    let mut rom = tiny_rom();
    rom[6] |= 2; // battery
    rom[16..21].copy_from_slice(&[0xe6, 0x10, 0x4c, 2, 0x80]);
    let load = Load::content(Content::Bytes(&rom));
    let mut host = TestHost::<Core>::load(load).unwrap();
    host.run_frames(2).unwrap();
    let live = host.capture_state().unwrap();
    let mut core = load.build::<Core>().unwrap();
    let mut bad = vec![0; core.state_bytes()];
    core.serialize(&mut bad).unwrap();
    core.unserialize(&live).unwrap();
    let system = core.memory_layout().system.unwrap();
    let ram = system.snapshot();
    assert_eq!(ram[0x10], 0);
    *bad.last_mut().unwrap() = 2; // last flag, after RAM and cartridge data
    for len in [0, 16, bad.len() / 2, bad.len() - 1, bad.len()] {
        assert!(core.unserialize(&bad[..len]).is_err());
        assert_eq!(system.snapshot(), ram);
        let mut after = vec![0; live.len()];
        core.serialize(&mut after).unwrap();
        assert!(after == live);
    }
}

#[test]
fn mmc1_host_battery_replaces_only_the_saved_bank_after_restore() {
    let mut rom = tiny_rom();
    rom[6] = 0x12; // MMC1 with battery
    rom[7] = 8;
    rom[10] = 0x77; // 8 KiB volatile, then 8 KiB battery
    let mut code = vec![0xa9, 0x37, 0x8d, 0, 0x60]; // STA $6000, volatile
    for bank in [8, 0] {
        for bit in 0..5 {
            code.extend([0xa9, (bank >> bit) & 1, 0x8d, 0, 0xa0]); // CHR bank 0 selects WRAM
        }
        code.extend([0xad, 0, 0x60, 0x85, bank >> 3]); // bank 0 -> $00, bank 1 -> $01
    }
    code.extend([0x4c, 5, 0x80]); // repeat reads without rewriting volatile RAM
    rom[16..][..code.len()].copy_from_slice(&code);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.restore_save_ram(&vec![0xaa; 8192]).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..2], &[0x37, 0xaa]);
    let saved = host.capture_state().unwrap();
    host.restore_save_ram(&vec![0x55; 8192]).unwrap();
    host.restore_state(&saved).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..2], &[0x37, 0x55]);
    assert!(host.session().battery().iter().all(|c| c.get() == 0x55));
}

fn trainer_rom() -> Vec<u8> {
    let mut rom = tiny_rom();
    let code = [
        0xad, 0xff, 0x6f, 0x85, 0, // byte before trainer -> $00
        0xad, 0x00, 0x70, 0x85, 1, // first byte -> $01
        0xad, 0xff, 0x71, 0x85, 2, // last byte -> $02
        0xad, 0x00, 0x72, 0x85, 3, // byte after trainer -> $03
        0xee, 0x00, 0x70, // INC $7000 once per reset
        0x4c, 0x17, 0x80,
    ];
    rom[16..][..code.len()].copy_from_slice(&code);
    rom[6] |= 4;
    rom.splice(16..16, [0x37; 512]);
    rom[16 + 511] = 0x92;
    rom
}

#[test]
fn trainer_seeds_work_ram_only_at_power_on() {
    for mmc1 in [false, true] {
        let mut rom = trainer_rom();
        if mmc1 {
            rom[6] = 0x16; // MMC1 with trainer and battery
            rom[7] = 8;
            rom[10] = 0x77; // volatile bank first, saved bank second
        }
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        if mmc1 {
            host.restore_save_ram(&vec![0xaa; 8192]).unwrap();
        }
        host.run_frames(1).unwrap();
        assert_eq!(&system_ram(&host)[..4], &[0, 0x37, 0x92, 0]);
        host.reset().unwrap();
        host.run_frames(1).unwrap();
        assert_eq!(&system_ram(&host)[..4], &[0, 0x38, 0x92, 0]);
        assert!(host.session().battery().iter().all(|c| c.get() == 0xaa));
    }
}

#[test]
fn snapshots_distinguish_trainer_payloads() {
    let mut rom = trainer_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let snapshot = host.capture_state().unwrap();
    rom[16 + 256] ^= 1;
    let mut other = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    assert!(other.restore_state(&snapshot).is_err());
}

#[test]
fn fresh_battery_starts_with_the_trainer_before_the_first_frame() {
    let mut rom = trainer_rom();
    rom[6] |= 2;
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    assert_eq!(host.session().battery()[0x1000].get(), 0x37);
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..4], &[0, 0x37, 0x92, 0]);
    assert_eq!(host.session().battery()[0x1000].get(), 0x38);
}

#[test]
fn host_save_takes_precedence_over_overlapping_trainer_bytes() {
    let mut rom = trainer_rom();
    rom[6] |= 2; // NROM saves the whole work RAM window
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.restore_save_ram(&vec![0xaa; 8192]).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(&system_ram(&host)[..4], &[0xaa; 4]);
    assert_eq!(host.session().battery()[0x1000].get(), 0xab);
}

#[path = "support/counter.rs"]
mod counter;

#[test]
fn temporary_checkpoints_resume_the_machine_and_its_live_battery() {
    use retroflux_sdk::{
        Button,
        StateContext::{Normal, SameBinary, SameInstance},
    };

    let rom = counter::counter_rom();
    let load = || TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();

    for context in [Normal, SameInstance, SameBinary] {
        let mut clean = load();
        let mut trial = load();
        // Keep the pulse audible at capture, then speculate with neutral input.
        for host in [&mut clean, &mut trial] {
            for _ in 0..8 {
                host.input.push([((0, Button::Right.control()), 1)].into());
            }
            host.run_frames(8).unwrap();
        }
        let machine = clean.capture_state().unwrap();
        let battery = clean.save_ram().unwrap();
        assert_eq!(&battery[..2], &[4, 0x80]); // Counter after warm-up and pad.
        let mut checkpoint = vec![0; trial.session().state_bytes_for(context)];
        trial
            .session()
            .serialize_for(context, &mut checkpoint)
            .unwrap();
        if context == SameBinary {
            trial = load();
        }
        trial.run_frames(6).unwrap();
        let newer = trial.save_ram().unwrap();
        let count = if context == SameBinary { 2 } else { 10 };
        assert_eq!(&newer[..2], &[count, 0]);
        trial
            .session_mut()
            .unserialize_for(context, &checkpoint)
            .unwrap();
        assert!(trial.capture_state().unwrap() == machine);
        if context == Normal {
            assert_eq!(trial.save_ram().unwrap(), newer);
            continue;
        }
        assert_eq!(trial.save_ram().unwrap(), battery);

        for _ in 0..3 {
            let start = trial.audio.samples().len();
            let expected = clean.audio.samples().len();
            for host in [&mut trial, &mut clean] {
                host.input.push([((0, Button::Left.control()), 1)].into());
                host.run_frames(1).unwrap();
            }
            assert_eq!(trial.session().av_info(), clean.session().av_info());
            assert_eq!(trial.video.last_frame(), clean.video.last_frame());
            assert_eq!(
                trial.audio.samples()[start..],
                clean.audio.samples()[expected..]
            );
            assert_eq!(trial.save_ram().unwrap(), clean.save_ram().unwrap());
            assert!(trial.capture_state().unwrap() == clean.capture_state().unwrap());
        }
    }
}

#[test]
fn live_cpu_and_ciram_are_the_bus_storage_across_transitions() {
    let mut rom = tiny_rom();
    let code = [
        0xa9, 0x24, 0x8d, 6, 0x20, 0xa9, 0, 0x8d, 6, 0x20, // PPU $2400 (vertical)
        0xad, 7, 0x20, 0xad, 7, 0x20, 0x85, 1, // buffered read -> $01
        0xad, 0, 0x18, 0x8d, 7, 0x20, // CPU mirror $1800 -> PPU $2402
        0x4c, 0x18, 0x80, // spin
    ];
    rom[16..][..code.len()].copy_from_slice(&code);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let map = host.session().memory_map().unwrap();
    let layout = map.layout();
    let cpu = layout.system.as_ref().expect("live CPU RAM").cells();
    let video = layout.video.as_ref().expect("live CIRAM").cells();
    assert_eq!((cpu.len(), video.len()), (2048, 2048));
    assert_eq!(layout.achievements, None);
    assert_eq!(layout.descriptors.len(), 2);
    for address in 0..0x2000 {
        let (d, index) = map.resolve("", address).unwrap();
        assert!(d.flags.system_ram);
        assert_eq!(index, address & 0x7ff);
    }
    for address in [0x2000, 0x6000, 0x8000, 0xffff, 0x10000] {
        assert!(map.resolve("", address).is_none());
    }
    assert!(map.resolve("CIRAM", 0).is_none());
    assert!(map.resolve("CIRAM", 0x107ff).unwrap().0.flags.video_ram);
    assert!(map.resolve("CIRAM", 0x10800).is_none());
    assert!(map.resolve("ppu", 0x2400).is_none());
    for byte in [0x36, 0x57] {
        host.reset().unwrap();
        cpu[0].set(byte);
        video[0x400].set(!byte);
        let view = map.view(host.session()).unwrap();
        assert_eq!(view.read("", 0x1800), Some(byte));
        assert_eq!(view.read("CIRAM", 0x10400), Some(!byte));
        host.run_frames(1).unwrap();
        assert_eq!((cpu[1].get(), video[0x402].get()), (!byte, byte));
        let saved = host.capture_state().unwrap();
        cpu[0].set(0);
        video[0x400].set(0);
        let before = host.capture_state().unwrap();
        let mut bad = saved.clone();
        *bad.last_mut().unwrap() = 2; // invalid final bool, after both RAM fields
        assert!(host.restore_state(&bad).is_err());
        assert!(before == host.capture_state().unwrap());
        assert_eq!((cpu[0].get(), video[0x400].get()), (0, 0));
        host.session_mut()
            .set_option("retroflux_nes_palette", "grayscale")
            .unwrap();
        host.restore_state(&saved).unwrap();
        assert!(saved == host.capture_state().unwrap());
        assert_eq!((cpu[0].get(), video[0x400].get()), (byte, !byte));
        host.run_frames(1).unwrap(); // apply the pending live option
        let again = host.session().memory_map().unwrap();
        assert!(std::ptr::eq(
            cpu,
            again.layout().system.as_ref().unwrap().cells()
        ));
        assert!(std::ptr::eq(
            video,
            again.layout().video.as_ref().unwrap().cells()
        ));
    }
}

#[test]
fn host_tile_edit_reaches_the_next_render_even_with_warm_row_caches() {
    let mut rom = tiny_rom();
    let code = [
        0xa9, 0x3f, 0x8d, 6, 0x20, 0xa9, 0, 0x8d, 6, 0x20, // palette
        0xa9, 0x0f, 0x8d, 7, 0x20, 0xa9, 0x30, 0x8d, 7, 0x20, // black, white
        0xa9, 0, 0x8d, 6, 0x20, 0x8d, 6, 0x20, // scroll origin
        0xa9, 0x0a, 0x8d, 1, 0x20, // background on
        0x4c, 0x21, 0x80,
    ];
    rom[16..][..code.len()].copy_from_slice(&code);
    let chr = 16 + 0x4000;
    rom[chr + 16..chr + 24].fill(0xff); // tile 1: solid foreground
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let map = host.session().memory_map().unwrap();
    let tile = &map.layout().video.as_ref().unwrap().cells()[10 * 32 + 10];
    host.run_frames(5).unwrap();
    let blank = host.video.last_frame().unwrap().data.to_vec();
    tile.set(1);
    host.run_frames(1).unwrap();
    assert!(host.video.last_frame().unwrap().data != blank);
    tile.set(0);
    host.run_frames(1).unwrap();
    assert!(host.video.last_frame().unwrap().data == blank);
}
