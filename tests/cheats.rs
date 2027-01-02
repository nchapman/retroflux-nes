//! Frame-start writes must reach CPU reads, not just the frontend's RAM view.
#[path = "support/counter.rs"]
mod counter;

use native_retroflux_nes::Core;
use retroflux_sdk::{Content, StateContext};
use retroflux_test_host::TestHost;

fn byte(host: &TestHost<Core>, addr: usize) -> u8 {
    let session = host.session();
    session
        .memory_map()
        .unwrap()
        .view(session)
        .unwrap()
        .read("", addr)
        .unwrap()
}

#[test]
fn indexed_freezes_precede_cpu_execution_and_reject_bad_replacements() {
    let rom = counter::counter_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.run_frames(6).unwrap();
    let high = u32::MAX;
    host.session_mut().set_cheat(high, true, "0000:5a").unwrap();
    host.session_mut().set_cheat(2, true, "1800:10").unwrap();
    for code in [
        "0011:5G",
        "+011:55",
        "0011:+5",
        "2000:44",
        "0011:55+0012:66+",
        "0011:55+2000:66",
        "0011?00:66",
        "éé:55",
        "AAAAAB",
    ] {
        assert!(
            host.session_mut().set_cheat(high, true, code).is_err(),
            "{code}"
        );
    }
    host.run_frames(1).unwrap();
    assert_eq!(
        byte(&host, 0),
        0x5b,
        "INC $00 reads the highest index's byte"
    );
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x5b);
    host.session_mut()
        .set_cheat(high, false, "0000:5a")
        .unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x11);
    host.session_mut().clear_cheats().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0), 0x12);
}

#[test]
fn grouped_writes_are_one_atomic_slot_in_list_order() {
    let rom = counter::counter_rom();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let code = "0011:01+0012:02+1811:03";
    host.session_mut().set_cheat(7, true, code).unwrap();
    for bad in ["0011:FF+", "0011:FF+2000:AA", "0012:FF+ABCDEF"] {
        assert!(host.session_mut().set_cheat(7, true, bad).is_err());
        assert!(host.session_mut().set_cheat(7, false, bad).is_err());
    }
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 0x11), byte(&host, 0x12)], [3, 2]);
    let full = vec!["0012:05"; 1024].join("+");
    host.session_mut().set_cheat(7, true, &full).unwrap();
    assert!(host.session_mut().set_cheat(8, true, "0012:44").is_err());
    host.run_frames(1).unwrap();
    assert_eq!(byte(&host, 0x12), 5);
}

#[test]
fn genie_patches_instruction_windows_without_changing_mirrored_rom_or_state() {
    let mut rom = counter::counter_rom();
    // LDX #$11; STA $10; LDA $8001; STA $11; JMP $C000. Mirrored at $8000.
    rom[16..28].copy_from_slice(&[
        0xa2, 0x11, 0x85, 0x10, 0xad, 1, 0x80, 0x85, 0x11, 0x4c, 0, 0xc0,
    ]);
    rom[16 + 0x3ffd] = 0xc0;
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let context = StateContext::Rollback;
    let mut state = vec![0; host.session().state_bytes_for(context)];
    host.session().serialize_for(context, &mut state).unwrap();
    // Replace LDX with LDA and #$11 with #$40, only in the upper mirror.
    let group = "ozagae+AGAGPA+0012:5A";
    host.session_mut().set_cheat(1, true, group).unwrap();
    let mut patched = state.clone();
    host.session().serialize_for(context, &mut patched).unwrap();
    assert!(state == patched);
    host.reset().unwrap();
    host.session_mut().unserialize_for(context, &state).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(
        [byte(&host, 16), byte(&host, 17), byte(&host, 18)],
        [0x40, 0x11, 0x5a]
    );
    host.session_mut().set_cheat(1, false, group).unwrap();
    host.session_mut().unserialize_for(context, &state).unwrap();
    host.run_frames(1).unwrap();
    assert_eq!(
        [byte(&host, 16), byte(&host, 17), byte(&host, 18)],
        [0x11, 0x11, 0xff]
    );
}

#[test]
fn genie_compares_the_original_byte_in_each_selected_uxrom_bank() {
    let mut rom = vec![0; 16 + 4 * 16384];
    rom[..7].copy_from_slice(b"NES\x1a\x04\x00\x20");
    // Submapper 2: writes see the original ROM on the bus. Both banks
    // have bit zero set, even when a patch clears that bit for CPU reads.
    rom[7] = 8;
    rom[8] = 0x20;
    rom[16] = 0x19;
    rom[16 + 16384] = 0x27;
    // Fixed bank reads $8000 through bank 0 and then bank 1 into $12/$13.
    let fixed = 16 + 3 * 16384;
    let program = [
        0xa2, 0, 0x8e, 0, 0x80, 0xad, 0, 0x80, 0x85, 0x12, 0xe8, 0x8e, 0, 0x80, 0xad, 0, 0x80,
        0x85, 0x13, 0x4c, 0, 0xc0,
    ];
    rom[fixed..fixed + program.len()].copy_from_slice(&program);
    rom[fixed + 0x3ffd] = 0xc0;
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.session_mut().set_cheat(1, true, "UZEAAEPO").unwrap(); // $19 -> $AB
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0xab, 0x27]);
    host.session_mut().set_cheat(2, true, "ILEAAAYZ").unwrap(); // $27 -> $35
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0xab, 0x35]);
    // Earlier unconditional substitution must not defeat later comparisons.
    host.session_mut().set_cheat(0, true, "AAAAAA").unwrap();
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0xab, 0x35]);
    host.session_mut().set_cheat(3, true, "ZGAAAA").unwrap();
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0x42, 0x42]);
    host.session_mut().clear_cheats().unwrap();
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0x19, 0x27]);
}

#[test]
fn genie_leaves_mmc5_work_ram_alone_at_the_same_address() {
    let mut rom = counter::counter_rom();
    rom[6] = 0x52;
    rom[16 + 0x3ffd] = 0xe0;
    // Run in the fixed last page. Unlock work RAM and switch $8000
    // between that RAM and PRG page zero; save both observations.
    let program = [
        0xa9, 2, 0x8d, 2, 0x51, 0xa9, 1, 0x8d, 3, 0x51, 0xa9, 0, 0x8d, 0x14, 0x51, 0xa9, 0x19,
        0x8d, 0, 0x80, 0xad, 0, 0x80, 0x85, 0x12, 0xa9, 0x80, 0x8d, 0x14, 0x51, 0xad, 0, 0x80,
        0x85, 0x13, 0x4c, 0, 0xe0,
    ];
    rom[16 + 0x2000..16 + 0x2000 + program.len()].copy_from_slice(&program);
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    host.session_mut().set_cheat(0, true, "ZGAAAA").unwrap();
    host.run_frames(1).unwrap();
    assert_eq!([byte(&host, 18), byte(&host, 19)], [0x19, 0x42]);
}

#[test]
fn dmc_sample_drives_the_next_open_bus_opcode() {
    // MMC5 with 8 KiB WRAM. Map ROM at $8000 and $C000, but leave $A000
    // open by selecting an absent WRAM bank. Fetch one byte from $C040.
    let mut rom = vec![0; 16 + 32768 + 8192];
    rom[..11].copy_from_slice(b"NES\x1a\x02\x01\x50\x08\0\0\x07");
    let mut put = |addr: usize, bytes: &[u8]| {
        let at = 16 + addr - 0x8000;
        rom[at..at + bytes.len()].copy_from_slice(bytes);
    };
    put(
        0xe000,
        &[
            0x78, 0xa2, 0xff, 0x9a, // SEI; initialize stack
            0xa9, 3, 0x8d, 0, 0x51, // PRG mode 3
            0xa9, 0x80, 0x8d, 0x14, 0x51, 0xa9, 4, 0x8d, 0x15, 0x51, 0xa9, 0x82, 0x8d, 0x16, 0x51,
            0xa9, 1, 0x8d, 0x12, 0x40, // sample address
            0xa9, 0, 0x8d, 0x13, 0x40, // one byte
            0x4c, 0xfa, 0x9f,
        ],
    );
    // DMC DMA runs after the NOP fetch. $EA keeps executing NOPs up to
    // $C000; $00 executes BRK at $A000 instead. Each path sets a marker.
    put(0x9ffa, &[0xa9, 0x10, 0x8d, 0x15, 0x40, 0xea]);
    put(0xc000, &[0xa9, 0x11, 0x85, 0x12, 0x4c, 4, 0xc0]);
    put(0xe100, &[0xa9, 0x22, 0x85, 0x12, 0x4c, 4, 0xe1]);
    put(0xfffa, &[0, 0xe1, 0, 0xe0, 0, 0xe1]);
    for (sample, patch, marker) in [(0xea, false, 0x11), (0, false, 0x22), (0xea, true, 0x22)] {
        rom[16 + 0x4040] = sample;
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        if patch {
            host.session_mut().set_cheat(0, true, "AAGGAA").unwrap(); // $C040 -> $00
        }
        host.run_frames(2).unwrap();
        assert_eq!(byte(&host, 0x12), marker, "sample={sample}, patch={patch}");
    }
}

#[test]
fn restore_keeps_current_codes_outside_the_snapshot() {
    let rom = counter::counter_rom();
    for context in [StateContext::Normal, StateContext::Rollback] {
        let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
        let mut state = vec![0; host.session().state_bytes_for(context)];
        host.session_mut().set_cheat(5, true, "0011:42").unwrap();
        host.session().serialize_for(context, &mut state).unwrap();
        host.session_mut().set_cheat(5, true, "0011:5A").unwrap();
        let mut changed = state.clone();
        host.session().serialize_for(context, &mut changed).unwrap();
        assert!(changed == state);
        host.reset().unwrap();
        host.session_mut().unserialize_for(context, &state).unwrap();
        host.run_frames(1).unwrap();
        assert_eq!(byte(&host, 0x11), 0x5a);
        host.session_mut().clear_cheats().unwrap();
        host.session_mut().unserialize_for(context, &state).unwrap();
        host.run_frames(1).unwrap();
        assert_eq!(byte(&host, 0x11), 0xff);
    }
}
