use super::*;

/// MMC5 image: 8 KiB PRG bank `b` reads `b * 0x11` and 1 KiB CHR bank `b`
/// reads `b ^ (b >> 8)`, over `chr_units` 8 KiB of CHR. A NES 2.0 header
/// is used when `ram` is `Some`, with that PRG RAM size byte (bits 0-3 the
/// plain RAM shift, bits 4-7 the battery-backed one).
fn mmc5(prg_banks: u8, chr_units: u8, ram: Option<u8>) -> Cartridge {
    let mut v = vec![0u8; 16];
    v[..4].copy_from_slice(b"NES\x1a");
    v[4] = prg_banks / 2;
    v[5] = chr_units;
    v[6] = 0x50;
    if let Some(shift) = ram {
        v[7] = 0x08;
        v[10] = shift;
    }
    let prg = prg_banks as usize * 0x2000;
    v.resize(16 + prg + chr_units as usize * 8192, 0);
    for b in 0..prg_banks as usize {
        v[16 + b * 0x2000..16 + (b + 1) * 0x2000].fill((b * 0x11) as u8);
    }
    for b in 0..chr_units as usize * 8 {
        let base = 16 + prg + b * 0x400;
        v[base..base + 0x400].fill((b ^ (b >> 8)) as u8);
    }
    Cartridge::new(&parse(&v).unwrap()).unwrap()
}

fn mmc5_writable(cart: &mut Cartridge) {
    cart.cpu_write(0x5102, 0x02, 100);
    cart.cpu_write(0x5103, 0x01, 101);
}

#[test]
fn mmc5_power_on_shows_the_last_banks_and_protected_work_ram() {
    let mut cart = mmc5(16, 16, None);
    for a in [0x8000, 0xa000, 0xc000, 0xe000] {
        assert_eq!(cart.cpu_read(a), 0xff, "{a:04x} shows the last bank");
    }
    assert_eq!(cart.ppu_read_sprite(0x0000), 127);
    assert_eq!(cart.ppu_read_bg(0x1c00, true), 127);
    assert!(cart.cpu_mapped(0x6000), "64 KiB of work RAM");
    cart.cpu_write(0x6000, 0x33, 100);
    assert_eq!(
        cart.cpu_read(0x6000),
        0,
        "write protected until $5102/$5103"
    );
    mmc5_writable(&mut cart);
    cart.cpu_write(0x6000, 0x33, 101);
    assert_eq!(cart.cpu_read(0x6000), 0x33);
    cart.cpu_write(0x5102, 0x00, 102);
    cart.cpu_write(0x6000, 0x44, 103);
    assert_eq!(cart.cpu_read(0x6000), 0x33, "protected again");
    assert!(!cart.cpu_mapped(0x5200));
    assert!(cart.cpu_mapped(0x5204) && cart.cpu_mapped(0x5c00));
    assert_eq!(cart.register_read(0x5200), None, "open bus");
}

#[test]
fn mmc5_without_work_ram_leaves_its_slots_open() {
    let mut cart = mmc5(16, 16, Some(0));
    assert!(!cart.cpu_mapped(0x6000));
    assert!(
        cart.cpu_mapped(0xa000),
        "PRG register 1 selects ROM at power-on"
    );
    assert!(cart.cpu_mapped(0xe000));
    cart.cpu_write(0x5115, 0x00, 100);
    assert!(!cart.cpu_mapped(0xa000), "RAM selected: nothing there");
    cart.cpu_write(0x5116, 0x03, 101);
    assert!(!cart.cpu_mapped(0xc000));
    let mut cart = mmc5(16, 16, Some(0x07));
    assert!(
        cart.cpu_mapped(0x6000),
        "8 KiB: bank registers 0-3 reach it"
    );
    cart.cpu_write(0x5116, 0x03, 102);
    assert!(cart.cpu_mapped(0xc000));
    cart.cpu_write(0x5113, 0x04, 103);
    assert!(!cart.cpu_mapped(0x6000), "bank 4 is past 8 KiB");
}

#[test]
fn mmc5_prg_modes_lay_out_rom_and_work_ram_banks() {
    let mut cart = mmc5(16, 16, None);
    mmc5_writable(&mut cart);
    // Mode 3: four 8 KiB banks. $5117 selects ROM only, initially the last bank.
    cart.cpu_write(0x5114, 0x83, 100);
    cart.cpu_write(0x5115, 0x82, 101);
    cart.cpu_write(0x5116, 0x05, 102);
    assert_eq!(cart.cpu_read(0x8000), 0x33);
    assert_eq!(cart.cpu_read(0xa000), 0x22);
    cart.cpu_write(0xc000, 0x66, 103);
    assert_eq!(cart.cpu_read(0xc000), 0x66, "work RAM bank 5");
    assert_eq!(cart.cpu_read(0x6000), 0, "another bank stays at $6000");
    assert_eq!(cart.cpu_read(0xe000), 0xff);
    cart.cpu_write(0x5117, 0x85, 104);
    assert_eq!(cart.cpu_read(0xe000), 0x55, "$E000 follows register 3");
    cart.cpu_write(0x5117, 0xff, 104);
    cart.cpu_write(0x5115, 0x9f, 104);
    assert_eq!(cart.cpu_read(0xa000), 0xff, "bank 31 wraps to 15");
    // Mode 2: 16 KiB at $8000, 8 KiB registers at $C000 and $E000.
    cart.cpu_write(0x5100, 0x02, 105);
    cart.cpu_write(0x5115, 0x88, 106);
    assert_eq!(cart.cpu_read(0x8000), 0x88, "16 KiB bank 4");
    assert_eq!(cart.cpu_read(0xa000), 0x99);
    assert_eq!(
        cart.cpu_read(0xc000),
        0x66,
        "register 2 keeps its work RAM bank"
    );
    cart.cpu_write(0x5116, 0x81, 107);
    assert_eq!(cart.cpu_read(0xc000), 0x11);
    cart.cpu_write(0x5117, 0x86, 107);
    assert_eq!(
        cart.cpu_read(0xe000),
        0x66,
        "$E000 follows register 3 here too"
    );
    cart.cpu_write(0x5117, 0xff, 107);
    cart.cpu_write(0x5115, 0x06, 108);
    assert_eq!(cart.cpu_read(0x8000), 0, "work RAM banks 6 and 7");
    cart.cpu_write(0x8000, 0x77, 109);
    assert_eq!(cart.cpu_read(0xa000), 0, "bank 7");
    assert_eq!(cart.cpu_read(0x8000), 0x77);
    // Mode 1: 16 KiB at $8000 and $C000.
    cart.cpu_write(0x5100, 0x01, 110);
    cart.cpu_write(0x5115, 0x80 | 3 << 1, 111);
    cart.cpu_write(0x5117, 0x80 | 6 << 1, 112);
    assert_eq!(cart.cpu_read(0x8000), 0x66, "16 KiB bank 3");
    assert_eq!(cart.cpu_read(0xa000), 0x77);
    assert_eq!(cart.cpu_read(0xc000), 0xcc, "16 KiB bank 6");
    assert_eq!(cart.cpu_read(0xe000), 0xdd);
    // Mode 0: one 32 KiB bank.
    cart.cpu_write(0x5100, 0x00, 113);
    cart.cpu_write(0x5115, 0x80 | 2 << 2, 114);
    assert_eq!(cart.cpu_read(0x8000), 0x88, "32 KiB bank 2");
    assert_eq!(cart.cpu_read(0xe000), 0xbb);
}

#[test]
fn mmc5_fetch_windows_track_switchable_rom_only_ram_and_open_bus() {
    let mut cart = mmc5(16, 1, Some(7));
    mmc5_writable(&mut cart);
    cart.cpu_write(0x6000, 0x5a, 0);
    for bank in [0, 4, 0x83, 0x8f, 6] {
        cart.cpu_write(0x5114, bank, 0);
        cart.cpu_write(0x5117, bank, 0);
        // Even with bit 7 clear, $5117 selects ROM, never RAM or open bus.
        assert_eq!(cart.cpu_read(0xe000), (bank & 15) * 0x11);
        for addr in [0x8000, 0x9ffe, 0x9fff, 0xe000, 0xfffe, 0xffff] {
            let window = cart.code_window(addr);
            if addr < 0xa000 && bank < 0x80 {
                assert!(window.is_empty());
                assert_eq!(cart.read_prg(addr), None);
                assert_eq!(cart.cpu_mapped(addr), bank == 0);
            } else {
                assert_eq!(window.len(), 0x2000 - (addr as usize & 0x1fff));
                assert_eq!(window[0], cart.cpu_read(addr));
                assert_eq!(cart.read_prg(addr), Some(cart.cpu_read(addr)));
            }
        }
    }
}

#[test]
fn mmc5_chr_sets_follow_the_size_and_the_fetch() {
    let mut cart = mmc5(16, 16, None);
    for i in 0..8u8 {
        cart.cpu_write(0x5120 + i as u16, 10 + i, 100);
    }
    assert_eq!(cart.ppu_read_sprite(0x0c00), 13);
    assert_eq!(
        cart.ppu_read(0x0c00),
        13,
        "the CPU window follows the last set"
    );
    assert_eq!(
        cart.ppu_read_bg(0x0c00, false),
        13,
        "8x8 sprites: background from the sprite set"
    );
    assert_eq!(
        cart.ppu_read_bg(0x0c00, true),
        127,
        "8x16 sprites: from the background set"
    );
    for i in 0..4u8 {
        cart.cpu_write(0x5128 + i as u16, 40 + i, 200);
    }
    assert_eq!(cart.ppu_read_bg(0x1400, true), 41);
    assert_eq!(
        cart.ppu_read_bg(0x1400, false),
        41,
        "a background write claims the background fetch"
    );
    assert_eq!(cart.ppu_read(0x1400), 41);
    assert_eq!(
        cart.ppu_read_sprite(0x1400),
        15,
        "sprites always use their set"
    );
    cart.cpu_write(0x5101, 0x03, 201);
    assert_eq!(
        cart.ppu_read(0x0000),
        40,
        "a $5101 write maps the set written last"
    );
    cart.cpu_write(0x5120, 10, 202);
    assert_eq!(
        cart.ppu_read(0x0000),
        10,
        "a sprite register write maps the sprite set"
    );
    // 2 KiB banks: registers 1, 3, 5 and 7 (each two 1 KiB banks).
    cart.cpu_write(0x5101, 0x02, 203);
    for (addr, a, b) in [
        (0x0000, 22, 82),
        (0x0800, 26, 86),
        (0x1000, 30, 82),
        (0x1800, 34, 86),
    ] {
        assert_eq!(cart.ppu_read_sprite(addr), a, "{addr:04x}");
        assert_eq!(cart.ppu_read_bg(addr, true), b, "{addr:04x}");
    }
    // 4 KiB banks: register 3 at $0000, 7 at $1000; 3 for the background.
    cart.cpu_write(0x5101, 0x01, 204);
    assert_eq!(cart.ppu_read_sprite(0x0000), 52);
    assert_eq!(cart.ppu_read_sprite(0x1000), 68);
    assert_eq!(cart.ppu_read_bg(0x0000, true), 44, "bank 43 wraps to 11");
    assert_eq!(cart.ppu_read_bg(0x1fff, true), 47);
    // 8 KiB banks.
    cart.cpu_write(0x5101, 0x00, 206);
    assert_eq!(cart.ppu_read_sprite(0x0000), 8, "bank 17 wraps to 1");
    assert_eq!(cart.ppu_read_sprite(0x1000), 12);
    assert_eq!(cart.ppu_read_bg(0x0000, true), 88, "bank 43 wraps to 11");
    // $5130 supplies bits 8-9, masked to the image.
    cart.cpu_write(0x5101, 0x03, 205);
    cart.cpu_write(0x5130, 0x01, 206);
    cart.cpu_write(0x5120, 0x00, 207);
    assert_eq!(cart.ppu_read_sprite(0x0000), 0, "masked away in 256 KiB");
    let mut big = mmc5(16, 64, None);
    big.cpu_write(0x5130, 0x01, 1);
    big.cpu_write(0x5120, 0x00, 2);
    assert_eq!(big.ppu_read_sprite(0x0000), 1, "bank 0x100");
}

#[test]
fn mmc5_nametable_slots_pick_ram_exram_or_the_fill_page() {
    let mut cart = mmc5(16, 16, None);
    let mut vram = [0u8; 2048];
    cart.cpu_write(0x5105, 0xe4, 100);
    cart.nametable_write(0x2010, 0x11, &mut vram);
    cart.nametable_write(0x2410, 0x22, &mut vram);
    cart.nametable_write(0x2810, 0x33, &mut vram);
    assert_eq!(vram[0x10], 0x11);
    assert_eq!(vram[0x410], 0x22);
    assert_eq!(
        cart.cpu_read(0x5c10),
        0x33,
        "the CPU reads the same external RAM"
    );
    assert_eq!(cart.register_read(0x5c10), Some(0x33));
    assert_eq!(cart.nametable_read(0x2010, &vram), 0x11);
    assert_eq!(cart.nametable_read(0x2410, &vram), 0x22);
    assert_eq!(cart.nametable_read(0x2810, &vram), 0x33);
    assert_eq!(
        cart.nametable_read(0x2c10, &vram),
        0xff,
        "fill tile: the power-on value"
    );
    assert_eq!(cart.nametable_read(0x2fc2, &vram), 0xff, "fill attribute");
    cart.nametable_write(0x2c10, 0x55, &mut vram);
    cart.cpu_write(0x5106, 0x7e, 101);
    cart.cpu_write(0x5107, 0x02, 102);
    assert_eq!(
        cart.nametable_read(0x2c10, &vram),
        0x7e,
        "the fill page rejects writes"
    );
    assert_eq!(cart.nametable_read(0x2fc2, &vram), 0xaa);
    cart.cpu_write(0x5c00, 0x44, 103);
    assert_eq!(
        cart.nametable_read(0x2800, &vram),
        0x44,
        "external RAM is writable by default"
    );
    cart.cpu_write(0x5104, 0x03, 104);
    cart.cpu_write(0x5c00, 0x55, 105);
    assert_eq!(
        cart.nametable_read(0x2800, &vram),
        0x44,
        "ExRAM mode 3 protects it"
    );
    cart.cpu_write(0x5104, 0x02, 106);
    cart.cpu_write(0x5c00, 0x55, 107);
    assert_eq!(cart.nametable_read(0x2800, &vram), 0x55);
}

#[test]
fn mmc5_scanline_irq_counts_rendered_lines() {
    let mut cart = mmc5(16, 16, None);
    cart.cpu_write(0x5203, 0x02, 100);
    cart.cpu_write(0x5204, 0x80, 101);
    cart.line_start_hook(0);
    assert_eq!(
        cart.register_read(0x5204),
        Some(0x40),
        "in frame, counting from 0"
    );
    cart.line_start_hook(1);
    assert_eq!(cart.register_read(0x5204), Some(0x40));
    cart.line_start_hook(2);
    assert_eq!(cart.register_read(0x5204), Some(0xc0), "line 2 reached");
    assert!(!cart.irq_level(), "reading acknowledges the line");
    cart.line_start_hook(3);
    assert_eq!(cart.register_read(0x5204), Some(0x40), "past the target");
    assert!(!cart.irq_level());
    // The count restarts each frame; a target of 0 never matches.
    cart.line_start_hook(240);
    assert_eq!(cart.register_read(0x5204), Some(0x00));
    cart.line_start_hook(0);
    assert_eq!(cart.register_read(0x5204), Some(0x40));
    cart.cpu_write(0x5203, 0x00, 102);
    for n in 1..240 {
        cart.line_start_hook(n);
    }
    assert_eq!(cart.register_read(0x5204), Some(0x40));
    // Disabled: the status flag still sets, the line does not.
    cart.cpu_write(0x5203, 0x01, 103);
    cart.line_start_hook(240);
    cart.line_start_hook(0);
    cart.line_start_hook(1);
    assert_eq!(cart.register_read(0x5204), Some(0xc0));
    assert!(!cart.irq_level());
}

#[test]
fn mmc5_multiplier_and_reset() {
    let mut cart = mmc5(16, 16, None);
    cart.cpu_write(0x5205, 0x07, 100);
    cart.cpu_write(0x5206, 0x06, 101);
    assert_eq!(cart.register_read(0x5205), Some(42));
    assert_eq!(cart.register_read(0x5206), Some(0));
    cart.cpu_write(0x5205, 0xff, 102);
    cart.cpu_write(0x5206, 0xff, 103);
    assert_eq!(cart.cpu_read(0x5205), 0x01);
    assert_eq!(cart.cpu_read(0x5206), 0xfe);
    cart.cpu_write(0x5115, 0x82, 104);
    cart.cpu_write(0x5204, 0x80, 105);
    cart.cpu_write(0x5120, 0x09, 106);
    cart.reset();
    assert_eq!(cart.cpu_read(0xa000), 0x22, "reset keeps the mapper state");
    assert_eq!(cart.ppu_read_sprite(0x0000), 9);
    assert_eq!(cart.register_read(0x5204), Some(0x00));
}

#[test]
fn mmc5_catches_the_line_up_only_on_chr_registers() {
    let cart = mmc5(16, 16, None);
    assert!(cart.write_catches_up(0x5101, 3, 100));
    assert!(cart.write_catches_up(0x5120, 0, 100));
    assert!(cart.write_catches_up(0x512b, 0, 100));
    for a in [
        0x5100, 0x5104, 0x5105, 0x5113, 0x5115, 0x5130, 0x5200, 0x5c00, 0x8000,
    ] {
        assert!(!cart.write_catches_up(a, 0, 100), "{a:04x}");
    }
    assert!(cart.watches_line());
    assert!(!mmc3(16, false).watches_line());
}

#[test]
fn mmc5_small_images_mirror_and_odd_work_ram_sizes_stay_on_the_first_bank() {
    // A 16 KiB PRG image: mode 0 mirrors it across $8000-$FFFF like the
    // reference's page mapping, and the other modes stay within it.
    let mut cart = mmc5(2, 16, None);
    assert_eq!(cart.cpu_read(0x8000), 0x11);
    cart.cpu_write(0x5100, 0x00, 100);
    assert_eq!(cart.cpu_read(0x8000), 0x00);
    assert_eq!(cart.cpu_read(0xa000), 0x11);
    assert_eq!(cart.cpu_read(0xc000), 0x00);
    assert_eq!(cart.cpu_read(0xe000), 0x11);
    cart.cpu_write(0x5115, 0x9f, 101);
    assert_eq!(
        cart.cpu_read(0x8000),
        0x00,
        "the bank number does not matter"
    );
    cart.cpu_write(0x5100, 0x01, 102);
    cart.cpu_write(0x5117, 0x87, 103);
    assert_eq!(cart.cpu_read(0xc000), 0x00);
    assert_eq!(cart.cpu_read(0xe000), 0x11);
    // 24 KiB of work RAM (8 KiB plus 16 KiB battery-backed): every bank
    // register selects the first bank, as in the reference's size table.
    let mut cart = mmc5(16, 16, Some(0x87));
    mmc5_writable(&mut cart);
    for reg in [0x5113, 0x5114, 0x5115, 0x5116] {
        cart.cpu_write(reg, 0x07, 200);
    }
    assert!(cart.cpu_mapped(0x6000) && cart.cpu_mapped(0xc000));
    cart.cpu_write(0x6000, 0x5a, 201);
    assert_eq!(cart.cpu_read(0xc000), 0x5a);
}
