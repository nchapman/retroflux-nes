use super::*;
use crate::snapshot::{Pack, Reader};

// Each 8 KiB CPU and 1 KiB PPU page identifies itself, even in pairs.
pub(super) fn pages(mapper: u8) -> Cartridge {
    let mut image = vec![0; 16 + 0x20000 + 0x20000];
    image[..8].copy_from_slice(&[
        b'N',
        b'E',
        b'S',
        26,
        8,
        16,
        mapper << 4,
        (mapper & 0xf0) | 8,
    ]);
    for (i, page) in image[16..16 + 0x20000].chunks_mut(8192).enumerate() {
        page.fill(i as u8);
    }
    for (i, page) in image[16 + 0x20000..].chunks_mut(1024).enumerate() {
        page.fill(i as u8);
    }
    Cartridge::new(&parse(&image).unwrap()).unwrap()
}

#[test]
fn nrom_exponent_encoded_8k_mirrors_each_cpu_page() {
    let mut image = vec![0; 16 + 0x2000 + 0x2000];
    image[..10].copy_from_slice(&[b'N', b'E', b'S', 26, 13 << 2, 1, 0, 8, 0, 15]);
    image[16 + 0x1fff] = 42;
    image[16 + 0x2000] = 83;
    let cart = Cartridge::new(&parse(&image).unwrap()).unwrap();
    for addr in [0x9fff, 0xbfff, 0xdfff, 0xffff] {
        assert_eq!(cart.cpu_read(addr), 42);
    }
    assert_eq!(cart.ppu_read(0), 83);
    image.pop();
    assert_eq!(parse(&image).unwrap_err(), crate::rom::RomError::Truncated);
}

#[test]
fn latch_wiring_decodes_cpu_and_pattern_banks() {
    for (mapper, start, end, value, prg, upper, chr, high) in [
        (66, 0x8000, 0xffff, 0x32, 12, 14, 16, 20),
        (70, 0x8000, 0xffff, 0x35, 6, 14, 40, 44),
        (78, 0x8000, 0xffff, 0x5b, 6, 14, 40, 44),
        (87, 0x6000, 0xffff, 1, 0, 2, 16, 20),
        (89, 0x8000, 0xffff, 0xba, 6, 14, 80, 84),
        (93, 0x8000, 0xffff, 0x30, 6, 14, 0, 4),
        (140, 0x6000, 0x7fff, 0x32, 12, 14, 16, 20),
        (152, 0x8000, 0xffff, 0xb5, 6, 14, 40, 44),
        (180, 0x8000, 0xffff, 3, 0, 6, 0, 4),
        (184, 0x6000, 0x7fff, 0x32, 0, 2, 8, 12),
    ] {
        let mut c = pages(mapper);
        assert!(!c.cpu_mapped(0x6000));
        assert!(!c.write_catches_up(start - 1, value, 0));
        assert!(c.write_catches_up(end, value, 0));
        if mapper == 87 {
            assert_eq!(c.ppu_read(0), 24);
        }
        c.cpu_write(start, value, 1);
        if end < 0xffff {
            c.cpu_write(end + 1, 0, 2);
        }
        c.reset();
        assert_eq!(
            [
                c.cpu_read(0x8000),
                c.cpu_read(0xc000),
                c.ppu_read_bg(0, false),
                c.ppu_read_sprite(0x1000)
            ],
            [prg, upper, chr, high],
            "{mapper}"
        );
        if matches!(mapper, 78 | 89 | 152) {
            assert_eq!(c.mirroring(), Mirroring::SingleScreen1);
        }
    }
}

#[test]
fn cprom_writes_independent_upper_pattern_ram() {
    let mut c = board(13, 2, 0, None);
    c.ppu_write(0, 42);
    c.cpu_write(0x8000, 3, 0);
    c.ppu_write(0x1000, 17);
    assert_eq!(c.ppu_read(0), 42);
    c.cpu_write(0x8000, 0, 1);
    assert_eq!(c.ppu_read(0x1000), 42);
}

#[test]
fn namco_108_has_no_swap_irq_or_mirroring_registers() {
    let mut c = pages(206);
    assert_eq!(c.cpu_read(0xa000), 1);
    assert_eq!(c.ppu_read(0x1400), 0);
    c.cpu_write(0x8000, 0xc0, 1);
    c.cpu_write(0x8001, 0x47, 2);
    assert_eq!(c.ppu_read(0x400), 7);
    c.cpu_write(0xfffe, 6, 3);
    let record = c.record();
    c.cpu_write(0x8000, 2, 4);
    c.get(&mut Reader::new(&record)).unwrap();
    c.cpu_write(0xffff, 5, 5);
    c.reset();
    assert_eq!(c.cpu_read(0x8000), 5);
    assert_eq!(c.cpu_read(0xc000), 14);
    assert_eq!(c.mirroring(), Mirroring::Horizontal);
    assert!(!c.irq_level());
}

#[test]
fn taito_pair_banks_and_scanline_irq() {
    for mapper in [33, 48] {
        let mut c = pages(mapper);
        c.cpu_write(0x8002, 3, 1);
        c.cpu_write(0xa003, 5, 2);
        c.cpu_write(0x8000, 2, 3);
        assert_eq!(c.ppu_read(0x400), 7);
        assert_eq!(c.ppu_read(0x1c00), 5);
        assert_eq!(c.cpu_read(0x8000), 2);
        assert_eq!(c.mirroring() == Mirroring::Vertical, mapper == 33);
        c.cpu_write(0xc000, 254, 4);
        c.cpu_write(0xc001, 0, 5);
        c.cpu_write(0xc002, 0, 6);
        c.scanline_hook();
        assert!(!c.irq_level());
        c.scanline_hook();
        assert_eq!(c.irq_level(), mapper == 48);
        c.cpu_write(0xc003, 0, 7);
        assert!(!c.irq_level());
    }
}

#[test]
fn vrc1_mode_supplies_high_chr_bits_independently() {
    let mut c = pages(75);
    c.cpu_write(0xefff, 2, 0);
    c.cpu_write(0xf000, 1, 1);
    c.cpu_write(0x9000, 3, 2);
    c.cpu_write(0xc000, 7, 3);
    assert_eq!(c.cpu_read(0xc000), 7);
    assert_eq!(c.ppu_read(0), 72);
    assert_eq!(c.ppu_read(0x1000), 4);
    assert_eq!(c.mirroring(), Mirroring::Horizontal);
}

#[test]
fn irem_swaps_fixed_bank_and_keeps_ram() {
    let mut c = pages(32);
    c.cpu_write(0x6000, 42, 0);
    c.cpu_write(0x8000, 7, 1);
    c.cpu_write(0x9000, 2, 2);
    c.cpu_write(0xb005, 10, 3);
    assert_eq!(c.cpu_read(0x8000), 14);
    assert_eq!(c.cpu_read(0xc000), 7);
    assert_eq!(c.cpu_read(0x6000), 42);
    assert_eq!(c.ppu_read(0x1400), 10);
}

#[test]
fn namco_210_maps_eight_chr_slots_and_three_prg_slots() {
    let mut c = pages(210);
    assert_eq!(c.mirroring(), Mirroring::Horizontal);
    c.cpu_write(0xe000, 0x42, 0);
    c.cpu_write(0xefff, 4, 1);
    c.cpu_write(0xf000, 6, 2);
    c.cpu_write(0xbfff, 13, 3);
    assert_eq!(c.mirroring(), Mirroring::Vertical);
    assert_eq!(
        [0x8000, 0xa000, 0xc000, 0xe000].map(|a| c.cpu_read(a)),
        [2, 4, 6, 15]
    );
    assert_eq!(c.ppu_read(0x1c00), 13);
}

#[test]
fn irem_does_not_decode_vrc1_chr_registers() {
    let mut c = pages(32);
    c.cpu_write(0xb000, 3, 0);
    c.cpu_write(0xe000, 4, 1);
    c.cpu_write(0x8000, 2, 2);
    assert_eq!(c.ppu_read_bg(0, false), 3);
}

#[test]
fn x1_005_has_a_keyed_256_byte_window_and_paired_prg_registers() {
    let mut c = pages(80);
    assert!(!c.cpu_mapped(0x7eff));
    assert!(c.cpu_mapped(0x7f00));
    c.cpu_write(0x7f00, 1, 0);
    assert_eq!(c.cpu_read(0x7f00), 0xff);
    c.cpu_write(0x7ef8, 0xa3, 1);
    assert_eq!(c.cpu_read(0x7f00), 0);
    c.cpu_write(0x7fff, 12, 2);
    c.cpu_write(0x7eff, 9, 3);
    c.cpu_write(0x7ef0, 0x87, 4);
    c.cpu_write(0x7ef6, 1, 5);
    let saved = c.record();
    c.cpu_write(0x7ef8, 0, 6);
    assert_eq!(c.cpu_read(0x7fff), 0xff);
    c.get(&mut Reader::new(&saved)).unwrap();
    c.reset();
    assert_eq!(c.cpu_read(0x7fff), 12);
    assert_eq!(c.cpu_read(0xc000), 9);
    assert_eq!(c.ppu_read_sprite(0x400), 7);
    assert_eq!(c.mirroring(), Mirroring::Vertical);
}

#[test]
fn x1_017_swaps_chr_halves_and_overlays_writes_only() {
    let mut c = pages(82);
    c.cpu_write(0x7efd, 17, 0);
    c.cpu_write(0x7efc, 21, 1);
    assert_eq!(c.cpu_read(0x7efd), 17);
    assert_eq!(c.cpu_read(0x7efc), 0);
    assert_eq!(c.cpu_read(0xc000), 5);
    c.cpu_write(0x7ef0, 13, 2);
    c.cpu_write(0x7ef2, 3, 3);
    c.cpu_write(0x7ef6, 2, 4);
    assert_eq!(c.ppu_read_bg(0x1400, false), 13);
    assert_eq!(c.ppu_read(0), 3);
    assert_eq!(c.mirroring(), Mirroring::Horizontal);
}

#[test]
fn txsrom_selects_each_vram_page_from_chr_bit_seven() {
    // The nametable each PPU access to $2000, $2400, $2800 and $2C00 selects.
    fn tables(c: &mut Cartridge) -> [usize; 4] {
        [0x2000, 0x2400, 0x2800, 0x2c00].map(|addr| {
            c.observe_ppu(addr);
            c.nametable_offset(addr, 2048)
        })
    }
    let mut c = pages(118);
    c.cpu_write(0x8000, 1, 0);
    c.cpu_write(0x8001, 0x86, 1);
    c.cpu_write(0xa000, 0, 2);
    assert_eq!(tables(&mut c), [0, 0, 1024, 1024]);
    assert_eq!(c.ppu_read(0x800), 6);
    c.cpu_write(0x8000, 0x83, 3);
    c.cpu_write(0x8001, 0x89, 4);
    assert_eq!(tables(&mut c), [0, 1024, 0, 0]);
    let mut ram = [0; 2048];
    c.observe_ppu(0x2402);
    c.nametable_write(0x2402, 13, &mut ram);
    assert_eq!(ram[1026], 13);
    assert_eq!(
        c.nametable_read(0x2002, &ram),
        13,
        "the table stays selected until the next access"
    );
    c.observe_ppu(0x2002);
    assert_eq!(c.nametable_read(0x2002, &ram), 0);
    c.cpu_write(0xe001, 0, 5);
    c.scanline_hook();
    assert!(c.irq_level());
    c.reset();
    assert_eq!(tables(&mut c), [0; 4]);
}

#[test]
fn txsrom_first_fetch_after_a_bank_write_keeps_the_old_table() {
    let mut c = pages(118);
    c.observe_ppu(0x2000);
    c.cpu_write(0x8000, 0, 0);
    // The machine catches the line up between the two halves of this write.
    c.switch_nametable_early(0x8001, 0x80);
    assert_eq!(c.nt_page(0x2000), 0);
    c.observe_ppu(0x2000);
    assert_eq!(c.nt_page(0x2000), 1024);
}

#[test]
fn reset_drops_a_pending_cartridge_interrupt() {
    for mapper in [4, 48, 118] {
        let mut c = pages(mapper);
        let (latch, enable) = if mapper == 48 {
            c.cpu_write(0xc001, 0, 1);
            (0xff, 0xc002)
        } else {
            (0, 0xe001)
        };
        c.cpu_write(0xc000, latch, 0);
        c.cpu_write(0xc001, 0, 1);
        c.cpu_write(enable, 0, 2);
        c.scanline_hook();
        assert!(c.irq_level(), "mapper {mapper}");
        c.reset();
        assert!(!c.irq_level(), "mapper {mapper}");
    }
}

#[test]
fn mmc1a_ignores_work_ram_disable_while_banking() {
    let mut c = pages(155);
    for i in 0..5 {
        c.cpu_write(0xe000, (0x13 >> i) & 1, i + 3);
    }
    c.cpu_write(0x6000, 7, 10);
    assert_eq!(c.cpu_read(0x6000), 7);
    assert_eq!(c.cpu_read(0x8000), 6);
}

#[test]
fn namco_high_chr_pages_and_command_mirroring() {
    for mapper in [88, 154] {
        let mut c = pages(mapper);
        assert_eq!(c.ppu_read(0x1000), 64);
        c.cpu_write(0xfffe, 0x42, 0);
        c.cpu_write(0xffff, 9, 1);
        assert_eq!(c.ppu_read(0x1000), 73);
        assert_eq!(c.mirroring() == Mirroring::SingleScreen1, mapper == 154);
        c.cpu_write(0x8000, 0, 2);
        c.cpu_write(0x8001, 5, 3);
        assert_eq!(c.ppu_read(0), 4);
    }
}

#[test]
fn mapper76_uses_four_double_pages_from_upper_mmc3_slots() {
    let mut c = pages(76);
    assert_eq!(c.ppu_read(0), 8);
    c.cpu_write(0x8000, 5, 0);
    c.cpu_write(0x8001, 8, 1);
    assert_eq!(c.ppu_read(0x1c00), 17);
    c.cpu_write(0x8000, 0x80, 2);
    c.cpu_write(0x8001, 6, 3);
    assert_eq!(c.ppu_read(0x800), 14);
    assert!(!c.cpu_mapped(0x6000));
}

#[test]
fn mapper34_nina_and_bnrom_bank_windows() {
    let mut c = pages(34);
    c.cpu_write(0x7ffc, 42, 0);
    c.cpu_write(0x7ffd, 2, 1);
    c.cpu_write(0x7fff, 5, 2);
    assert_eq!(c.cpu_read(0x7ffc), 42);
    assert!(!c.cpu_mapped(0x7ffd));
    assert_eq!(c.cpu_read(0x8000), 8);
    assert_eq!(c.ppu_read(0x1000), 20);
    c.cpu_write(0xffff, 3, 3);
    assert_eq!(c.cpu_read(0x8000), 12);
}

pub(super) fn variant(mapper: u8, submapper: u8) -> Rom {
    let mut image = vec![0; 16 + 0x20000 + 0x10000];
    image[..9].copy_from_slice(&[
        b'N',
        b'E',
        b'S',
        26,
        8,
        8,
        mapper << 4,
        (mapper & 0xf0) | 8,
        submapper << 4,
    ]);
    parse(&image).unwrap()
}

#[test]
fn vrc2_address_lines_and_microwire_latch() {
    for (mapper, sub, high, odd) in [(22, 0, 2, 1), (23, 3, 1, 2), (25, 3, 2, 1)] {
        let mut rom = variant(mapper, sub);
        rom.chr
            .chunks_mut(1024)
            .enumerate()
            .for_each(|(n, bytes)| bytes.fill(n as u8));
        let mut c = Cartridge::new(&rom).unwrap();
        c.cpu_write(0x6fff, 0xa5, 0);
        assert_eq!(c.cpu_read(0x6000), 0xa5);
        assert!(!c.cpu_mapped(0x7000));
        c.cpu_write(0xb000 | odd, 6, 1);
        c.cpu_write(0xb000 | odd | high, 2, 2);
        assert_eq!(c.ppu_read(0x400), if mapper == 22 { 19 } else { 38 });
        c.cpu_write(0x9003, 3, 3);
        assert_eq!(c.mirroring(), Mirroring::Horizontal);
    }
}

#[test]
fn vrc2_ram_replaces_pins() {
    for mapper in [23, 25] {
        let mut rom = variant(mapper, 3);
        rom.prg_ram_save = 8192;
        rom.battery = true;
        let mut c = Cartridge::new(&rom).unwrap();
        c.cpu_write(0x7fff, 42, 0);
        assert_eq!(c.save_ram()[8191], 42);
    }
}

#[test]
fn tqrom_interleaves_read_only_rom_and_stateful_pattern_ram() {
    let mut rom = variant(119, 0);
    rom.chr.fill(77);
    let mut c = Cartridge::new(&rom).unwrap();
    assert!(!c.cpu_mapped(0x6000));
    c.cpu_write(0x8000, 2, 0);
    c.cpu_write(0x8001, 0x49, 1);
    c.ppu_write(0x1000, 19);
    c.ppu_write(0, 9);
    assert_eq!(c.ppu_read(0), 77);
    assert_eq!(c.ppu_read_sprite(0x1000), 19);
    let state = c.record();
    c.ppu_write(0x1000, 99);
    c.get(&mut Reader::new(&state)).unwrap();
    c.cpu_write(0x8000, 0, 2);
    c.cpu_write(0x8001, 0x40, 3);
    assert_eq!(c.ppu_read_bg(0x400, false), 19);
    c.reset();
    assert_eq!(c.ppu_read(0x400), 77);
    rom.chr.clear();
    assert!(matches!(
        Cartridge::new(&rom),
        Err(crate::rom::RomError::BadChrSize)
    ));
}

#[test]
fn battery_windows_follow_the_board_not_the_header_size() {
    for (mapper, size) in [(80, 256), (82, 8192), (118, 8192), (155, 8192)] {
        let mut rom = variant(mapper, 0);
        rom.battery = true;
        rom.prg_ram_save = 128;
        let mut c = Cartridge::new(&rom).unwrap();
        assert_eq!(c.save_ram().len(), size);
        if mapper == 80 {
            c.cpu_write(0x7ef8, 0xa3, 0);
        }
        c.cpu_write(0x7fff, 25, 1);
        assert_eq!(c.save_ram()[size - 1], 25);
    }
}

#[test]
fn oversized_vrc2_images_do_not_silently_alias_banks() {
    let mut rom = variant(23, 3);
    rom.chr.resize(512 * 1024, 0);
    assert!(matches!(
        Cartridge::new(&rom),
        Err(crate::rom::RomError::BadChrSize)
    ));
    rom.chr.truncate(64 * 1024);
    rom.prg.resize(1024 * 1024, 0);
    assert!(matches!(
        Cartridge::new(&rom),
        Err(crate::rom::RomError::BadPrgSize)
    ));
}

#[test]
fn txsrom_uses_upper_chr_slots_for_the_3000_mirror() {
    let mut c = pages(118);
    c.cpu_write(0x8000, 2, 0);
    c.cpu_write(0x8001, 0x80, 1);
    let mut ram = [0; 2048];
    c.observe_ppu(0x3000);
    c.nametable_write(0x3000, 42, &mut ram);
    c.observe_ppu(0x2000);
    assert_eq!(c.nametable_read(0x2000, &ram), 0);
    c.observe_ppu(0x3000);
    assert_eq!(c.nametable_read(0x3000, &ram), 42);
}

#[test]
fn vrc2a_shifts_the_full_high_register_like_the_reference() {
    let mut rom = variant(22, 0);
    rom.chr.resize(256 * 1024, 0);
    rom.chr[128 * 1024] = 67;
    let mut c = Cartridge::new(&rom).unwrap();
    c.cpu_write(0xb002, 0x10, 0);
    assert_eq!(c.ppu_read(0), 67);
}
