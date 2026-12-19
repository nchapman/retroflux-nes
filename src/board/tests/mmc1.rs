use super::*;

#[test]
fn mmc1_power_on_shows_the_first_and_last_banks_and_single_screen_0() {
    let cart = mmc1(8, 0, 8);
    assert_eq!(cart.cpu_read(0x8000), 0x00);
    assert_eq!(cart.cpu_read(0xc000), 0x77, "the last bank is fixed");
    assert_eq!(cart.mirroring(), Mirroring::SingleScreen0);
    assert_eq!(cart.ppu_read(0x1fff), 0xff, "8 KiB of CHR RAM");
    assert!(cart.cpu_mapped(0x6000), "PRG RAM is enabled");
    assert_eq!(board(1, 8, 0, None).cpu_read(0xc000), 0x77);
}

#[test]
fn mmc1_commits_the_fifth_bit_to_the_register_the_address_selects() {
    let mut cart = mmc1(8, 32, 0);
    shift(&mut cart, 0xe000, 3);
    assert_eq!(cart.cpu_read(0x8000), 0x33, "bank 3 at $8000 in mode 3");
    // Four bits into the control register...
    for bit in 0..4 {
        cart.cpu_write(0x8000, 0, 200 + bit);
    }
    assert_eq!(cart.mirroring(), Mirroring::SingleScreen0);
    // ...and the fifth through $A000 lands in CHR bank 0 instead.
    cart.cpu_write(0xa000, 1, 204);
    assert_eq!(
        cart.ppu_read(0x0000),
        16,
        "8 KiB bank 8 is 4 KiB banks 16 and 17"
    );
    assert_eq!(cart.ppu_read(0x1000), 17);
    assert_eq!(
        cart.mirroring(),
        Mirroring::SingleScreen0,
        "control is untouched"
    );
    // An incomplete register never lands.
    cart.cpu_write(0xe000, 1, 300);
    cart.cpu_write(0xe000, 1, 301);
    assert_eq!(cart.cpu_read(0x8000), 0x33);
}

#[test]
fn mmc1_prg_modes() {
    let mut cart = mmc1(8, 0, 0);
    shift(&mut cart, 0xe000, 5);
    shift(&mut cart, 0x8000, 0x08);
    assert_eq!(cart.cpu_read(0x8000), 0x00, "mode 2 fixes the first bank");
    assert_eq!(cart.cpu_read(0xc000), 0x55);
    shift(&mut cart, 0x8000, 0x0c);
    assert_eq!(cart.cpu_read(0x8000), 0x55, "mode 3 switches $8000");
    assert_eq!(cart.cpu_read(0xc000), 0x77);
    shift(&mut cart, 0x8000, 0x0a);
    assert_eq!(
        cart.cpu_read(0xc000),
        0x55,
        "mode 2 again: the low bits are mirroring"
    );
    shift(&mut cart, 0x8000, 0x04);
    assert_eq!(
        cart.cpu_read(0x8000),
        0x44,
        "modes 0 and 1 show a 32 KiB pair"
    );
    assert_eq!(cart.cpu_read(0xc000), 0x55);
    shift(&mut cart, 0xe000, 4);
    assert_eq!(cart.cpu_read(0x8000), 0x44);
    assert_eq!(cart.cpu_read(0xc000), 0x55);
    // Bank numbers mask to the image.
    shift(&mut cart, 0x8000, 0x0c);
    shift(&mut cart, 0xe000, 13);
    assert_eq!(cart.cpu_read(0x8000), 0x55, "bank 13 wraps to bank 5");
}

#[test]
fn mmc1_chr_bank_0_bit_4_offsets_prg_for_surom() {
    let mut cart = mmc1(32, 0, 0);
    shift(&mut cart, 0xa000, 0x10);
    assert_eq!(
        cart.cpu_read(0x8000),
        0x10,
        "the 256 KiB select adds bank 16"
    );
    assert_eq!(cart.cpu_read(0xc000), 0x0f, "0xF + 16 is bank 31");
    shift(&mut cart, 0xa000, 0x00);
    assert_eq!(cart.cpu_read(0x8000), 0x00);
    assert_eq!(cart.cpu_read(0xc000), 0xff);
}

#[test]
fn mmc1_chr_8k_and_4k_modes() {
    let mut cart = mmc1(8, 32, 0);
    shift(&mut cart, 0xa000, 4);
    assert_eq!(
        cart.ppu_read(0x0000),
        4,
        "8 KiB bank 2 spans 4 KiB banks 4 and 5"
    );
    assert_eq!(cart.ppu_read(0x0fff), 4);
    assert_eq!(cart.ppu_read(0x1000), 5);
    shift(&mut cart, 0x8000, 0x10);
    assert_eq!(cart.ppu_read(0x0000), 4, "4 KiB mode keeps CHR bank 0");
    assert_eq!(cart.ppu_read(0x1000), 0, "CHR bank 1 starts at 0");
    shift(&mut cart, 0xc000, 9);
    assert_eq!(cart.ppu_read(0x0000), 4);
    assert_eq!(cart.ppu_read(0x1000), 9, "CHR bank 1 is separate");
    shift(&mut cart, 0x8000, 0x00);
    assert_eq!(cart.ppu_read(0x0000), 4, "8 KiB mode only sees CHR bank 0");
    assert_eq!(cart.ppu_read(0x1000), 5);
    // Bank numbers mask to the image.
    shift(&mut cart, 0xa000, 33);
    assert_eq!(
        cart.ppu_read(0x0000),
        0,
        "bank 16 (from 33 >> 1) wraps to bank 0"
    );
    assert_eq!(cart.ppu_read(0x1000), 1);
}

#[test]
fn mmc1_chr_ram_banks_mask_to_its_8k() {
    let mut cart = mmc1(8, 0, 8);
    shift(&mut cart, 0x8000, 0x10);
    cart.ppu_write(0x0000, 0x5a);
    shift(&mut cart, 0xa000, 1);
    assert_eq!(
        cart.ppu_read(0x0000),
        0xff,
        "4 KiB bank 1 is the upper half"
    );
    cart.ppu_write(0x0000, 0xa5);
    shift(&mut cart, 0xa000, 2);
    assert_eq!(cart.ppu_read(0x0000), 0x5a, "bank 2 masks to bank 0");
    assert_eq!(
        cart.ppu_read(0x1000),
        0x5a,
        "CHR bank 1 still selects bank 0"
    );
    shift(&mut cart, 0x8000, 0x00);
    shift(&mut cart, 0xa000, 2);
    assert_eq!(cart.ppu_read(0x0000), 0x5a, "8 KiB mode is always bank 0");
    assert_eq!(cart.ppu_read(0x1000), 0xa5);
}

#[test]
fn mmc1_mirroring_follows_the_control_register() {
    let mut cart = mmc1(8, 0, 0);
    assert_eq!(
        cart.mirroring(),
        Mirroring::SingleScreen0,
        "not the header's"
    );
    shift(&mut cart, 0x8000, 0x0e);
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    assert_eq!(cart.nametable_offset(0x2800, 2), 0x000);
    shift(&mut cart, 0x8000, 0x0f);
    assert_eq!(cart.mirroring(), Mirroring::Horizontal);
    assert_eq!(cart.nametable_offset(0x2800, 2), 0x400);
    assert_eq!(cart.nametable_offset(0x2400, 2), 0x000);
    shift(&mut cart, 0x8000, 0x0d);
    assert_eq!(cart.mirroring(), Mirroring::SingleScreen1);
    assert_eq!(cart.nametable_offset(0x2000, 2), 0x400);
}

#[test]
fn mmc1_prg_ram_disable_bit() {
    let mut cart = mmc1(8, 0, 8);
    assert!(cart.has_prg_ram());
    cart.cpu_write(0x6000, 0x33, 100);
    shift(&mut cart, 0xe000, 0x12);
    assert!(
        !cart.cpu_mapped(0x6000),
        "bit 4 of the PRG register disables it"
    );
    assert!(cart.has_prg_ram(), "but the RAM is still there");
    assert_eq!(cart.prg_ram_read(0x6000), 0x33);
    cart.cpu_write(0x6000, 0x44, 200);
    assert_eq!(cart.prg_ram_read(0x6000), 0x33, "writes are dropped");
    shift(&mut cart, 0xe000, 0x02);
    assert!(cart.cpu_mapped(0x6000));
    assert_eq!(cart.cpu_read(0x6000), 0x33);
}

#[test]
fn mmc1_prg_ram_size_follows_the_header() {
    assert!(!mmc1(2, 4, 0).has_prg_ram(), "none declared, none mapped");
    assert!(!mmc1(2, 4, 0).cpu_mapped(0x6000));
    assert!(mmc1(2, 4, 8).has_prg_ram());
    // 16 KiB (SOROM) banks by bit 3 of CHR bank 0.
    let mut cart = mmc1(2, 4, 16);
    cart.cpu_write(0x6000, 0x33, 100);
    shift(&mut cart, 0xa000, 0x08);
    assert_eq!(cart.prg_ram_read(0x6000), 0);
    cart.cpu_write(0x6000, 0x44, 200);
    shift(&mut cart, 0xa000, 0x00);
    assert_eq!(cart.prg_ram_read(0x6000), 0x33);
    shift(&mut cart, 0xa000, 0x08);
    assert_eq!(cart.prg_ram_read(0x6000), 0x44);
}

#[test]
fn mmc1_reset_write_fixes_the_last_bank_and_clears_the_shift() {
    let mut cart = mmc1(8, 0, 0);
    shift(&mut cart, 0x8000, 0x0a);
    shift(&mut cart, 0xe000, 1);
    assert_eq!(cart.cpu_read(0x8000), 0x00);
    assert_eq!(cart.cpu_read(0xc000), 0x11);
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
    cart.cpu_write(0xe000, 1, 300);
    cart.cpu_write(0xe000, 1, 301);
    assert!(cart.write_catches_up(0x8000, 0x80, 400));
    cart.cpu_write(0x8000, 0x80, 400);
    assert_eq!(cart.cpu_read(0x8000), 0x11, "mode 3 again");
    assert_eq!(cart.cpu_read(0xc000), 0x77);
    assert_eq!(cart.mirroring(), Mirroring::Vertical, "mirroring survives");
    // The two bits shifted before the reset are gone: three more do not
    // commit anything.
    cart.cpu_write(0xe000, 1, 500);
    cart.cpu_write(0xe000, 1, 501);
    cart.cpu_write(0xe000, 1, 502);
    assert_eq!(cart.cpu_read(0x8000), 0x11);
}

#[test]
fn mmc1_ignores_writes_for_two_cycles_after_a_reset_write() {
    let mut cart = mmc1(8, 0, 0);
    cart.cpu_write(0x8000, 0x80, 500);
    // The second write of a read-modify-write instruction lands a cycle later.
    assert!(!cart.write_catches_up(0xe000, 1, 500));
    cart.cpu_write(0xe000, 1, 500);
    cart.cpu_write(0xe000, 1, 501);
    assert!(
        !cart.write_catches_up(0xe000, 1, 502),
        "only the fifth bit syncs"
    );
    for (n, bit) in [1, 1, 0, 0, 0].into_iter().enumerate() {
        cart.cpu_write(0xe000, bit, 502 + n as u64);
    }
    assert_eq!(
        cart.cpu_read(0x8000),
        0x33,
        "bank 3, not the ignored bits' 15"
    );
}

#[test]
fn mmc1_state_survives_reset() {
    let mut cart = mmc1(8, 0, 0);
    shift(&mut cart, 0xe000, 2);
    shift(&mut cart, 0x8000, 0x02);
    cart.reset();
    assert_eq!(cart.cpu_read(0x8000), 0x22);
    assert_eq!(cart.mirroring(), Mirroring::Vertical);
}
