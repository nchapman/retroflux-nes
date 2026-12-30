use super::discrete::{pages, variant};
use super::*;
use crate::snapshot::{Pack, Reader};

#[test]
fn bandai_save_sizes_and_prg_decode() {
    for (mapper, size) in [(16, 256), (159, 128), (157, 512), (153, 0)] {
        let mut c = pages(mapper);
        assert_eq!(c.save_ram().len(), size);
        c.cpu_write(0x6008, 3, 0);
        assert_eq!(
            c.cpu_read(0x8000),
            if matches!(mapper, 16 | 159) { 6 } else { 0 }
        );
        c.cpu_write(0xfff8, 4, 1);
        assert_eq!(c.cpu_read(0x8000), 8);
        c.cpu_write(0x8009, 3, 2);
        assert_eq!(c.mirroring(), Mirroring::SingleScreen1);
    }
}

#[test]
fn namco_ram_port_wraps_and_nametables_mix_rom_and_ram() {
    let mut c = pages(19);
    c.cpu_write(0xf800, 255, 0);
    c.cpu_write(0x4800, 42, 1);
    c.cpu_write(0x4800, 31, 2);
    c.cpu_write(0xf800, 255, 3);
    assert_eq!(
        c.cpu_read(0x4800),
        42,
        "inspection leaves the pointer alone"
    );
    assert_eq!(c.register_read(0x4800), Some(42));
    assert_eq!(c.register_read(0x4fff), Some(31));
    let mut ram = [0; 2048];
    c.cpu_write(0xc000, 42, 4);
    c.nametable_write(0x2000, 9, &mut ram);
    c.nametable_write(0x2400, 12, &mut ram);
    assert_eq!(c.nametable_read(0x2000, &ram), 42);
    assert_eq!(c.nametable_read(0x2800, &ram), 12);
}

#[test]
fn sunsoft_command_window_selects_rom_open_bus_or_ram() {
    let mut c = pages(69);
    c.cpu_write(0x8000, 8, 0);
    c.cpu_write(0xa000, 5, 1);
    assert_eq!(c.cpu_read(0x6000), 5);
    c.cpu_write(0xa000, 64, 2);
    assert!(!c.cpu_mapped(0x6000));
    c.cpu_write(0xa000, 192, 3);
    c.cpu_write(0x6000, 42, 4);
    assert_eq!(c.cpu_read(0x6000), 42);
}

#[test]
fn cycle_board_bank_wiring() {
    for (m, reg, bank, page) in [
        (18, 0xa002, 5, 1),
        (65, 0xb001, 5, 1),
        (67, 0x9800, 10, 2),
        (68, 0x9000, 10, 2),
        (72, 0x6000, 40, 0),
    ] {
        let mut c = pages(m);
        c.cpu_write(reg, if m == 72 { 0x45 } else { 5 }, 0);
        assert_eq!(c.ppu_read(page * 1024), bank);
        let bytes = c.record();
        c.cpu_write(reg, 0, 1);
        c.get(&mut Reader::new(&bytes)).unwrap();
        assert_eq!(c.ppu_read(page * 1024), bank);
    }
}

#[test]
fn cnrom_enable_and_karaoke_fixed_upper_bank() {
    let mut c = pages(185);
    assert_eq!(c.ppu_read(0), 255);
    c.cpu_write(0x8000, 2, 1);
    assert_eq!(c.ppu_read(0), 0);
    c.cpu_write(0x8000, 0x13, 2);
    assert_eq!(c.ppu_read(0), 255);
    let mut c = pages(188);
    assert_eq!(c.cpu_read(0x6000), 3);
    c.cpu_write(0x8000, 0x13, 1);
    assert_eq!(c.cpu_read(0x8000), 6);
    assert_eq!(c.cpu_read(0xc000), 14);
}

#[test]
fn vrc4_submapper_lines_select_swap_and_chr() {
    for (m, sub, lo, hi) in [
        (21, 1, 2, 4),
        (21, 2, 64, 128),
        (23, 2, 4, 8),
        (25, 1, 2, 1),
        (25, 2, 8, 4),
    ] {
        let mut rom = variant(m, sub);
        rom.prg[0x1c000] = 42;
        rom.chr[0x4000] = 27;
        let mut c = Cartridge::new(&rom).unwrap();
        c.cpu_write(0x9000 | hi, 2, 0);
        assert_eq!(c.cpu_read(0x8000), 42);
        c.cpu_write(0xb000 | lo, 1, 1);
        assert_eq!(c.ppu_read(0), 27);
    }
}

#[test]
fn h3001_vertical_is_selected_with_bit_seven_clear() {
    let mut c = pages(65);
    c.cpu_write(0x9001, 0, 0);
    assert_eq!(c.mirroring(), Mirroring::Vertical);
    c.cpu_write(0x9001, 128, 1);
    assert_eq!(c.mirroring(), Mirroring::Horizontal);
}

#[test]
fn sunsoft_four_keeps_chr_after_nine_prg_banks() {
    let mut image = vec![0; 16 + 9 * 16384 + 8192];
    image[..9].copy_from_slice(&[78, 69, 83, 26, 9, 1, 0x40, 0x48, 16]);
    image[16 + 7 * 16384] = 9;
    image[16 + 9 * 16384] = 17;
    let c = Cartridge::new(&parse(&image).unwrap()).unwrap();
    assert_eq!(c.cpu_read(0xc000), 9);
    assert_eq!(c.ppu_read(0), 17);
}

#[test]
fn mmc2_and_mmc4_latch_pattern_halves_independently() {
    for m in [9, 10] {
        let mut c = pages(m);
        c.cpu_write(0xa000, 3, 1);
        assert_eq!(c.cpu_read(0x8000), if m == 9 { 3 } else { 6 });
        for i in 0..4 {
            c.cpu_write(0xb000 + i * 4096, i as u8 + 1, 2);
        }
        assert_eq!(c.ppu_read(0), 8);
        let mut p = crate::ppu::Ppu::power();
        p.write(0x2006, 15, 0, &mut c);
        p.write(0x2006, 0xd8, 0, &mut c);
        assert_eq!((c.ppu_read(0), c.ppu_read(4096)), (4, 16));
        let record = c.record();
        p.write(0x2006, 15, 0, &mut c);
        p.write(0x2006, 0xe8, 0, &mut c);
        assert_eq!(c.ppu_read(0), 8);
        c.get(&mut Reader::new(&record)).unwrap();
        assert_eq!(c.ppu_read(0), 4);
    }
}

#[test]
fn namco_95_and_oekakids_follow_the_ppu_address_bus() {
    let mut c = pages(95);
    c.cpu_write(0x8000, 2, 0);
    c.cpu_write(0x8001, 0x25, 1);
    assert_eq!(c.ppu_read(4096), 5);
    let mut p = crate::ppu::Ppu::power();
    p.write(0x2006, 16, 0, &mut c);
    p.write(0x2006, 0, 0, &mut c);
    assert_eq!(c.mirroring(), Mirroring::SingleScreen1);
    let mut c = pages(96);
    c.cpu_write(0x8000, 4, 0);
    p.write(0x2006, 0x22, 0, &mut c);
    p.write(0x2006, 0, 0, &mut c);
    assert_eq!((c.ppu_read(0), c.ppu_read(4096)), (24, 28));
}

#[test]
fn namco_95_fetches_move_the_nametable_only_when_their_bit_changes() {
    let mut c = pages(95);
    c.cpu_write(0x8001, 0x20, 0);
    assert_eq!(
        c.mirroring(),
        Mirroring::SingleScreen1,
        "the write shows it"
    );
    c.observe_ppu(0x1000);
    assert_eq!(
        c.mirroring(),
        Mirroring::SingleScreen1,
        "no fetch has selected table 1 yet, so table 0 is no change"
    );
    c.observe_ppu(0x0000);
    c.observe_ppu(0x1000);
    assert_eq!(c.mirroring(), Mirroring::SingleScreen0);
}

#[test]
fn mmc3_four_screen_adds_two_nametables_and_ignores_mirroring() {
    let mut r = variant(4, 0);
    r.mirroring = Mirroring::FourScreen;
    let mut c = Cartridge::new(&r).unwrap();
    let mut ram = [0; 2048];
    for i in 0..4 {
        c.nametable_write(0x2000 + i * 1024, i as u8, &mut ram);
    }
    let saved = c.clone();
    for mirroring in [0, 1] {
        c.cpu_write(0xa000, mirroring, 0);
        for i in 0..4 {
            assert_eq!(c.nametable_read(0x2000 + i * 1024, &ram), i as u8);
        }
    }
    let bytes = saved.record();
    let mut restored = Cartridge::new(&r).unwrap();
    restored.get(&mut Reader::new(&bytes)).unwrap();
    assert_eq!(restored.nametable_read(0x2c00, &ram), 3);
}

#[test]
fn irem_77_mixed_chr_and_four_distinct_name_tables() {
    let mut r = variant(77, 0);
    r.mirroring = Mirroring::FourScreen;
    let mut c = Cartridge::new(&r).unwrap();
    let mut ram = [0; 2048];
    for i in 0..4 {
        c.nametable_write(0x2000 + i * 1024, i as u8, &mut ram);
    }
    for i in 0..4 {
        assert_eq!(c.nametable_read(0x2000 + i * 1024, &ram), i as u8);
    }
    c.ppu_write(0, 99);
    c.ppu_write(2048, 42);
    c.ppu_write(4096, 24);
    c.cpu_write(0x8000, 0x31, 1);
    assert_eq!(
        (c.ppu_read(0), c.ppu_read(2048), c.ppu_read(4096)),
        (0, 42, 24)
    );
}

#[test]
fn vrc6b_swaps_address_lines_for_chr_and_irq() {
    let mut c = pages(26);
    c.cpu_write(0xd001, 17, 0);
    assert_eq!(c.ppu_read(2048), 17);
    c.cpu_write(0xf000, 255, 1);
    c.cpu_write(0xf002, 2, 2);
    assert!(!c.clock_cpu(113));
    assert!(c.clock_cpu(1));
    c.cpu_write(0xf001, 0, 3);
    assert!(!c.irq_level());
}

#[test]
fn competition_timer_and_outer_prg() {
    let mut c = pages(105);
    shift(&mut c, 0xa000, 6);
    assert_eq!(c.cpu_read(0x8000), 12);
    assert!(!c.clock_cpu(0x1fff_ffff));
    assert!(c.clock_cpu(1));
    shift(&mut c, 0xa000, 16);
    assert!(!c.irq_level());
    assert!(!c.timer_running());
    c.reset();
    assert!(c.timer_running());
}

#[test]
fn vrc7_address_aliases_and_repeat_irq() {
    let mut c = pages(85);
    c.cpu_write(0x8008, 9, 0);
    assert_eq!(c.cpu_read(0xa000), 9);
    c.cpu_write(0xa010, 31, 1);
    assert_eq!(c.ppu_read(1024), 31);
    c.cpu_write(0xe008, 255, 2);
    c.cpu_write(0xf000, 3, 3);
    assert!(c.clock_cpu(114));
    c.cpu_write(0xf010, 0, 4);
    assert!(!c.irq_level());
    assert!(c.clock_cpu(114));
}

#[test]
fn serial_devices_are_not_byte_addressable_work_ram() {
    for m in [16, 157, 159] {
        assert!(!pages(m).has_prg_ram());
    }
}

#[test]
fn namco_battery_excludes_the_internal_sound_ram_like_libretro() {
    let mut rom = variant(19, 2);
    rom.battery = true;
    let mut c = Cartridge::new(&rom).unwrap();
    c.cpu_write(0x7fff, 36, 0);
    c.cpu_write(0xf800, 0, 1);
    c.cpu_write(0x4800, 7, 2);
    assert_eq!(c.save_ram().len(), 8192);
    assert_eq!(c.save_ram()[8191], 36);
    c.save_ram_mut().fill(42);
    assert_eq!(c.register_read(0x4800), Some(7));
}

fn pulse(c: &mut Cartridge, bit: bool) -> u8 {
    let pins = u8::from(bit) << 6;
    c.cpu_write(0x800d, pins, 0);
    c.cpu_write(0x800d, pins | 32, 0);
    c.serial_read(0xff) >> 4 & 1
}
fn start(c: &mut Cartridge) {
    c.cpu_write(0x800d, 0x40, 0);
    c.cpu_write(0x800d, 0x60, 0);
    c.cpu_write(0x800d, 0x20, 0);
}
fn send(c: &mut Cartridge, value: u8) {
    for i in (0..8).rev() {
        pulse(c, value & (1 << i) != 0);
    }
    assert_eq!(pulse(c, true), 0, "acknowledge");
}

#[test]
fn bandai_eeprom_round_trips_msb_first_and_restores_mid_byte() {
    // FCEUmm fb919fb eeprom_24C0x.c shifts both devices MSB first.
    for mapper in [16, 157, 159] {
        let mut c = pages(mapper);
        let small = mapper == 159;
        let offset = if mapper == 157 { 256 } else { 0 };
        start(&mut c);
        if small {
            send(&mut c, 0x2a);
        } else {
            send(&mut c, 0xa0);
            send(&mut c, 0x15);
        }
        send(&mut c, 0x96);
        assert_eq!(c.save_ram()[offset + 0x15], 0x96);
        if !small {
            start(&mut c);
            send(&mut c, 0xa0);
            send(&mut c, 0x15);
        }
        start(&mut c);
        send(&mut c, if small { 0x2b } else { 0xa1 });
        let mut result = 0;
        for i in 0..8 {
            if i == 3 {
                let record = c.record();
                pulse(&mut c, false);
                c.get(&mut Reader::new(&record)).unwrap();
            }
            result = result * 2 + pulse(&mut c, false);
        }
        assert_eq!(result, 0x96);
        assert_eq!(
            c.serial_read(255) & 0xef,
            if mapper == 157 { 0xe7 } else { 0xef }
        );
    }
}

#[test]
fn signed_timer_thresholds_and_one_shot_acknowledgement() {
    for (mapper, hi, lo, control, gate, delay) in [
        (16, 0x800c, 0x800b, 0x800a, 1, 1),
        (65, 0x9005, 0x9006, 0x9003, 128, 5),
        (67, 0xc000, 0xc800, 0xd800, 16, 0),
    ] {
        let mut c = pages(mapper);
        for (value, cycles) in [(4u16, 4 + delay), (65535, if mapper == 65 { 4 } else { 1 })] {
            c.cpu_write(hi, (value >> 8) as u8, 0);
            c.cpu_write(lo, value as u8, 1);
            if mapper == 65 {
                c.cpu_write(0x9004, 0, 2);
            }
            c.cpu_write(control, gate, 3);
            if cycles > 1 {
                assert!(!c.clock_cpu(cycles - 1));
            }
            assert!(c.clock_cpu(1));
            assert!(!c.timer_running());
            c.cpu_write(control, 0, 4);
            assert!(!c.irq_level());
        }
    }
}

#[test]
fn namco_and_jaleco_terminate_at_opposite_ends_of_the_counter() {
    let mut n = pages(19);
    n.cpu_write(0x5000, 0xf0, 0);
    n.cpu_write(0x5800, 255, 1);
    assert!(!n.clock_cpu(14));
    assert_eq!(n.register_read(0x5000), Some(254));
    assert!(n.clock_cpu(1));
    assert_eq!(n.register_read(0x5800), Some(127));
    n.cpu_write(0x5000, 0, 2);
    assert!(!n.irq_level());
    let mut j = pages(18);
    j.cpu_write(0xe001, 1, 0);
    j.cpu_write(0xf000, 0, 1);
    j.cpu_write(0xf001, 1, 2);
    assert!(!j.clock_cpu(15));
    assert!(j.clock_cpu(1));
    j.cpu_write(0xf001, 0, 3);
    assert!(!j.irq_level());
}

#[test]
fn vrc4_cycle_mode_reloads_and_repeat_follows_ack() {
    let mut c = Cartridge::new(&variant(23, 1)).unwrap();
    c.cpu_write(0xf000, 14, 0);
    c.cpu_write(0xf001, 15, 1);
    c.cpu_write(0xf002, 7, 2);
    assert!(!c.clock_cpu(1));
    assert!(c.clock_cpu(1));
    c.cpu_write(0xf003, 0, 3);
    assert!(!c.irq_level());
    assert!(c.clock_cpu(2));
    c.cpu_write(0xf002, 0, 4);
    assert!(!c.timer_running());
}

#[test]
fn sunsoft_sound_command_wraps_at_fourteen_like_the_reference() {
    let mut direct = pages(69);
    let mut wrapped = pages(69);
    for (c, command) in [(&mut direct, 0), (&mut wrapped, 14)] {
        c.cpu_write(0xc000, command, 0);
        c.cpu_write(0xe000, 55, 1);
    }
    assert_eq!(direct.record(), wrapped.record());
}
