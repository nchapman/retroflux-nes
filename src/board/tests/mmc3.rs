use super::*;

#[test]
fn mmc3_power_on_shows_the_identity_layout_and_header_mirroring() {
    let cart = mmc3(16, false);
    assert_eq!(cart.cpu_read(0x8000), 0x00, "bank register 6 is 0");
    assert_eq!(cart.cpu_read(0xa000), 0x11, "bank register 7 is 1");
    assert_eq!(cart.cpu_read(0xc000), 0xee, "the second-last bank is fixed");
    assert_eq!(cart.cpu_read(0xe000), 0xff, "the last bank is fixed");
    for b in 0..8usize {
        assert_eq!(cart.ppu_read((b * 0x400) as u16), b as u8);
    }
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    assert_eq!(mmc3(16, true).mirroring(), Mirroring::Vertical);
    assert!(cart.cpu_mapped(0x6000), "8 KiB of work RAM");
}

#[test]
fn mmc3_bank_registers_select_chr_and_prg_banks() {
    let mut cart = mmc3(16, false);
    let select = |cart: &mut Cartridge, reg: u8, value: u8| {
        cart.cpu_write(0x8000, reg, 100);
        cart.cpu_write(0x8001, value, 101);
    };
    select(&mut cart, 2, 9);
    assert_eq!(cart.ppu_read(0x1000), 9);
    select(&mut cart, 5, 0x22);
    assert_eq!(cart.ppu_read(0x1c00), 0x22);
    select(&mut cart, 0, 3);
    assert_eq!(cart.ppu_read(0x0000), 2, "register 0 covers a 2 KiB pair");
    assert_eq!(cart.ppu_read(0x03ff), 2);
    assert_eq!(cart.ppu_read(0x0400), 3);
    select(&mut cart, 1, 6);
    assert_eq!(cart.ppu_read(0x0800), 6);
    assert_eq!(cart.ppu_read(0x0c00), 7);
    select(&mut cart, 6, 5);
    assert_eq!(cart.cpu_read(0x8000), 0x55);
    select(&mut cart, 7, 4);
    assert_eq!(cart.cpu_read(0xa000), 0x44);
    cart.cpu_write(0xa000, 0, 200);
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    cart.cpu_write(0xa000, 1, 201);
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    cart.cpu_write(0xa000, 2, 202);
    assert_eq!(cart.mirroring(), Mirroring::Vertical, "only bit 0 counts");
}

#[test]
fn mmc3_prg_mode_swaps_the_fixed_bank() {
    let mut cart = mmc3(16, false);
    cart.cpu_write(0x8000, 0x46, 100);
    cart.cpu_write(0x8001, 5, 101);
    assert_eq!(cart.cpu_read(0xc000), 0x55, "mode 1 switches $C000");
    assert_eq!(
        cart.cpu_read(0x8000),
        0xee,
        "with the second-last bank fixed at $8000"
    );
    cart.cpu_write(0x8000, 0x06, 102);
    assert_eq!(cart.cpu_read(0x8000), 0x55, "mode 0 switches $8000");
    assert_eq!(cart.cpu_read(0xc000), 0xee);
    assert_eq!(cart.cpu_read(0xe000), 0xff);
}

#[test]
fn mmc3_chr_mode_swaps_the_pairs_with_the_singles() {
    let mut cart = mmc3(16, false);
    cart.cpu_write(0x8000, 0x80, 100);
    assert_eq!(cart.ppu_read(0x1000), 0, "register 0's pair moves to $1000");
    assert_eq!(cart.ppu_read(0x1400), 1);
    assert_eq!(cart.ppu_read(0x1800), 2, "register 1's pair to $1800");
    assert_eq!(cart.ppu_read(0x1c00), 3);
    assert_eq!(cart.ppu_read(0x0000), 4, "the single banks to $0000");
    assert_eq!(cart.ppu_read(0x0400), 5);
    assert_eq!(cart.ppu_read(0x0800), 6);
    assert_eq!(cart.ppu_read(0x0c00), 7);
    cart.cpu_write(0x8001, 0x30, 101);
    assert_eq!(cart.ppu_read(0x1000), 0x30);
    assert_eq!(cart.ppu_read(0x1400), 0x31);
}

#[test]
fn mmc3_banks_mask_to_the_image() {
    let mut cart = mmc3(16, false);
    cart.cpu_write(0x8000, 6, 100);
    cart.cpu_write(0x8001, 17, 101);
    assert_eq!(cart.cpu_read(0x8000), 0x11, "PRG bank 17 wraps to bank 1");
    cart.cpu_write(0x8000, 2, 102);
    cart.cpu_write(0x8001, 130, 103);
    assert_eq!(cart.ppu_read(0x1000), 2, "CHR bank 130 wraps to bank 2");
    cart.cpu_write(0x8000, 7, 104);
    cart.cpu_write(0x8001, 0xfe, 105);
    assert_eq!(cart.cpu_read(0xa000), 0xee, "bank 254 wraps to bank 14");
}

#[test]
fn mmc3_work_ram_is_always_present_and_writable() {
    let mut cart = mmc3(2, false);
    assert!(cart.cpu_mapped(0x6000));
    cart.cpu_write(0x6000, 0x33, 100);
    cart.cpu_write(0x7fff, 0x44, 101);
    cart.cpu_write(0xa001, 0x00, 102);
    cart.cpu_write(0x6000, 0x55, 103);
    assert_eq!(cart.cpu_read(0x6000), 0x55, "$A001 does not gate it");
    assert_eq!(cart.cpu_read(0x7fff), 0x44);
    assert!(!cart.cpu_mapped(0x5000));
}

#[test]
fn mmc3_reset_restores_the_registers_but_keeps_mirroring() {
    let mut cart = mmc3(16, false);
    cart.cpu_write(0x8001, 9, 101);
    cart.cpu_write(0xa000, 1, 102);
    cart.cpu_write(0xc000, 3, 103);
    cart.reset();
    assert_eq!(cart.cpu_read(0x8000), 0x00);
    assert_eq!(cart.cpu_read(0xc000), 0xee);
    assert_eq!(cart.ppu_read(0x0000), 0);
    assert_eq!(
        cart.mirroring(),
        Mirroring::Horizontal,
        "the $A000 latch stays"
    );
}

#[test]
fn mmc3_scanline_counter_raises_the_line_on_zero() {
    let mut cart = mmc3(2, false);
    cart.cpu_write(0xc000, 3, 100);
    cart.cpu_write(0xe001, 0, 101);
    for _ in 0..3 {
        cart.scanline_hook();
        assert!(!cart.irq_level());
    }
    cart.scanline_hook();
    assert!(cart.irq_level(), "3, 2, 1, 0");
    cart.scanline_hook();
    assert!(cart.irq_level(), "the line stays until acknowledged");
    cart.cpu_write(0xe000, 0, 200);
    assert!(!cart.irq_level());
    cart.scanline_hook();
    assert!(!cart.irq_level(), "and stays disabled");
    // A pending reload lands on the next hook.
    cart.cpu_write(0xc000, 1, 201);
    cart.cpu_write(0xc001, 0, 202);
    cart.scanline_hook();
    assert!(!cart.irq_level(), "not enabled: nothing is raised");
    cart.cpu_write(0xe001, 0, 203);
    cart.scanline_hook();
    assert!(cart.irq_level(), "1 then 0");
    cart.cpu_write(0xe000, 0, 204);
    cart.scanline_hook();
    assert!(!cart.irq_level(), "disabled again");
    cart.cpu_write(0xe001, 0, 205);
    cart.scanline_hook();
    cart.scanline_hook();
    assert!(cart.irq_level(), "counting through zero keeps raising it");
    assert!(!mmc1(8, 0, 0).irq_level());
}

#[test]
fn mmc3_catches_up_only_when_the_layout_changes() {
    let mut cart = mmc3(2, false);
    assert!(!cart.write_catches_up(0x8000, 0x00, 100), "same mode bits");
    assert!(cart.write_catches_up(0x8000, 0x40, 100));
    cart.cpu_write(0x8000, 0x40, 100);
    assert!(cart.write_catches_up(0x8000, 0xc0, 101));
    assert!(!cart.write_catches_up(0x8000, 0x41, 101));
    assert!(cart.write_catches_up(0x8001, 0, 101));
    assert!(
        cart.write_catches_up(0x9fff, 0, 101),
        "odd addresses are $8001"
    );
    assert!(cart.write_catches_up(0xa000, 0, 101));
    assert!(!cart.write_catches_up(0xa001, 0, 101));
    assert!(!cart.write_catches_up(0xc000, 0, 101));
    assert!(!cart.write_catches_up(0xe001, 0, 101));
    assert!(!cart.write_catches_up(0x7fff, 0, 101));
}
