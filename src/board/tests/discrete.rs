use super::*;
use crate::snapshot::{Pack, Reader};

// Each 8 KiB CPU and 1 KiB PPU page identifies itself, even in pairs.
fn pages(mapper: u8) -> Cartridge {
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
