//! Scalar checks of the packed renderer, independent of games or frame timing.

use super::*;
use crate::snapshot::{Pack, Reader, Writer};

fn patterned_cart() -> Cartridge {
    let mut cart = tests::cart();
    for a in 0..0x2000u16 {
        cart.ppu_write(a, (a.wrapping_mul(0x9e37) >> 8) as u8);
    }
    cart
}

/// Fetch each attribute afresh and resolve each individual pixel directly
/// from the two pattern registers, including patterns fetched in a prior span.
fn scalar_span(p: &mut Ppu, first: i32, last: i32, cart: &Cartridge) {
    let r = &mut p.raster;
    for x in first..last {
        if x >= 2 {
            for i in 0..8 {
                if let Some(dst) = r.bg.get_mut(r.pline + i) {
                    let col = i + usize::from(p.x_offset);
                    let bit = 15 - col;
                    let pattern = ((r.pshift[0] >> bit) & 1) | ((r.pshift[1] >> bit) & 1) << 1;
                    let attr = (r.atlatch >> (2 * (col / 8))) & 3;
                    *dst = p.pal[usize::from(attr) * 4 + pattern as usize];
                    if pattern == 0 {
                        *dst |= BEHIND;
                    }
                }
            }
            r.pline += 8;
        }
        let v = p.refresh_addr;
        let tile = cart.nametable_read(0x2000 | (v & 0xfff), &p.vram);
        let a = 0x23c0 | (v & 0xc00) | ((v >> 4) & 0x38) | ((v >> 2) & 7);
        let attr = cart.nametable_read(a, &p.vram) >> ((v & 2) | ((v >> 4) & 4));
        r.atlatch = (r.atlatch >> 2) | ((attr & 3) << 2);
        let row = (u16::from(p.ctrl & 16) << 8) + u16::from(tile) * 16 + ((v >> 12) & 7);
        for (reg, addr) in r.pshift.iter_mut().zip([row, row + 8]) {
            *reg = (*reg << 8) | u32::from(cart.ppu_read_bg(addr, p.ctrl & 32 != 0));
        }
        p.refresh_addr = if v & 31 == 31 { v ^ 0x41f } else { v + 1 };
    }
    if first <= 2 && last > 2 && p.mask & 2 == 0 {
        r.bg[..8].fill(p.pal[0] | BEHIND);
    }
    if p.mask & 8 == 0 {
        let start = (first - 2).max(0) as usize * 8;
        let end = (last - 2).max(0) as usize * 8;
        r.bg[start..end].fill(p.pal[0] | BEHIND);
    }
}

#[test]
fn packed_spans_match_scalar_fetches_across_scroll_and_palette_changes() {
    let cart = patterned_cart();
    let mut fast = Ppu::power();
    fast.vram = std::array::from_fn(|i| (i * 149 + i / 9) as u8);
    let mut slow = fast.clone();
    for seed in 0..64u16 {
        for p in [&mut fast, &mut slow] {
            p.arm(0);
            p.refresh_addr = seed.wrapping_mul(0x1235) & 0x7fff;
            if seed & 8 != 0 {
                p.fill_backdrop(1);
                p.raster.firsttile = 1;
            }
        }
        for last in [2, 3, 10, 17, 33, 34] {
            let first = fast.raster.firsttile;
            for p in [&mut fast, &mut slow] {
                p.x_offset = (seed as u8 + last as u8) & 7;
                p.ctrl = seed as u8;
                p.mask = if last == 17 { 16 } else { 8 | (seed as u8 & 2) };
                p.pal = std::array::from_fn(|i| (i as u8 + last as u8) & 63);
                p.vram[0x3c0..0x400].fill((seed + last as u16) as u8);
                p.raster.firsttile = last;
            }
            fast.render_tiles(first, last, &cart);
            scalar_span(&mut slow, first, last, &cart);
            assert_eq!(fast.refresh_addr, slow.refresh_addr);
            assert_eq!(fast.raster.pshift, slow.raster.pshift);
            assert_eq!(fast.raster.atlatch, slow.raster.atlatch);
            assert_eq!(fast.raster.pline, slow.raster.pline);
            assert_eq!(fast.raster.bg, slow.raster.bg, "seed {seed}, tile {last}");
            if last == 10 {
                let mut bytes = Vec::new();
                fast.put(&mut Writer::new(&mut bytes));
                fast.reset();
                fast.get(&mut Reader::new(&bytes)).unwrap();
            }
        }
    }
}

#[test]
fn cached_rows_match_fresh_fetches_across_scroll_ram_and_palette_changes() {
    let mut cart = patterned_cart();
    let mut p = Ppu::power();
    p.vram = std::array::from_fn(|i| (i * 71 + i / 13) as u8);
    p.pal = std::array::from_fn(|i| i as u8);
    for addr in [0x0000, 0x041f, 0x73fe, 0x7bff] {
        for change in 0..6 {
            match change {
                1 => p.vram[..].fill(0),
                2 => p.vram[0x3c0..0x400].fill(0xaa),
                3 => p.pal[..16].reverse(),
                4 => cart.ppu_write(addr >> 12, 0x77),
                5 => p.ctrl ^= 0x10,
                _ => {}
            }
            for x in 0..8 {
                p.arm(0);
                p.refresh_addr = addr;
                p.x_offset = x;
                p.mask = 8 | (x & 2);
                let mut exact = p.clone();
                scalar_span(&mut exact, 0, TILES, &cart);
                p.finish_background(&mut cart);
                assert_eq!(p.raster.bg, exact.raster.bg, "{addr:x} {change} {x}");
                assert_eq!(p.refresh_addr, exact.refresh_addr);
                assert_eq!(p.raster.atlatch, exact.raster.atlatch);
                assert_eq!(p.raster.pshift, exact.raster.pshift);
                assert_eq!(p.raster.pline, exact.raster.pline);
            }
        }
    }
}

#[test]
fn mmc5_cached_and_uncached_rows_follow_nametable_and_pattern_remaps() {
    let mut bytes = vec![0; 16 + 0x4000 + 0x4000];
    bytes[..7].copy_from_slice(b"NES\x1a\x01\x02\x50");
    for (i, b) in bytes[16 + 0x4000..].iter_mut().enumerate() {
        *b = (i ^ (i >> 4) ^ (i >> 10)) as u8;
    }
    let mut cart = Cartridge::new(&crate::rom::parse(&bytes).unwrap()).unwrap();
    let mut p = Ppu::power();
    p.mask = 0x0a;
    p.pal = std::array::from_fn(|i| i as u8);
    p.vram[0x400..].fill(3);
    cart.cpu_write(0x5c00, 7, 0);
    cart.cpu_write(0x5106, 8, 0);
    for (addr, value) in [
        (0x5105, 0x44), // VRAM 0/1: cacheable
        (0x5120, 1),    // sprite set for 8x8 backgrounds
        (0x5128, 5),    // background set
        (0x5105, 0x55), // remap to VRAM 1
        (0x5105, 0xaa), // ExRAM and fill must bypass cached VRAM
        (0x5105, 0xff),
        (0x5105, 0x44),
        (0x5120, 9),
    ] {
        cart.cpu_write(addr, value, 0);
        for ctrl in [0, 0x20] {
            p.arm(0);
            p.ctrl = ctrl;
            p.refresh_addr = 31;
            let mut exact = p.clone();
            scalar_span(&mut exact, 0, TILES, &cart);
            p.finish_background(&mut cart);
            assert_eq!(
                p.raster.bg, exact.raster.bg,
                "{addr:04x}={value} ctrl={ctrl}"
            );
            assert_eq!(p.raster.pshift, exact.raster.pshift);
            assert_eq!(p.raster.atlatch, exact.raster.atlatch);
        }
    }
}

#[test]
fn full_row_fetches_match_scalar_shifters_for_every_horizontal_start() {
    let mut cart = patterned_cart();
    let mut p = Ppu::power();
    p.vram = std::array::from_fn(|i| (i * 19 + i / 7) as u8);
    p.pal = std::array::from_fn(|i| i as u8);
    p.mask = 0x0a;
    for x in 0..64u16 {
        p.arm(0);
        p.refresh_addr = (x & 31) | ((x & 32) << 5) | ((x & 7) << 12) | (x & 3) << 5;
        p.x_offset = (x & 7) as u8;
        p.ctrl = (x & 0x10) as u8;
        let mut exact = p.clone();
        scalar_span(&mut exact, 0, TILES, &cart);
        p.finish_background(&mut cart);
        assert_eq!(p.raster.bg, exact.raster.bg, "start {x}");
        assert_eq!(p.refresh_addr, exact.refresh_addr);
        assert_eq!(p.raster.pshift, exact.raster.pshift);
        assert_eq!(p.raster.atlatch, exact.raster.atlatch);
    }
}

#[test]
fn cached_row_sees_a_single_wrapped_tile_edit() {
    let mut bytes = vec![0; 16 + 0x4000];
    bytes[..7].copy_from_slice(b"NES\x1a\x01\x00\x01"); // vertical mirroring
    let mut cart = Cartridge::new(&crate::rom::parse(&bytes).unwrap()).unwrap();
    cart.ppu_write(0, 0);
    cart.ppu_write(8, 0);
    cart.ppu_write(16, 0xff);
    cart.ppu_write(24, 0);
    let mut p = Ppu::power();
    p.mask = 0x0a;
    p.pal[1] = 5;
    p.vram.fill(0);
    for tile in [0, 1] {
        p.arm(0);
        p.refresh_addr = 30;
        p.vram[0x400] = tile;
        p.finish_background(&mut cart);
        assert_eq!(
            p.raster.bg[16],
            if tile == 0 { p.pal[0] | BEHIND } else { 5 }
        );
    }
}

#[test]
fn sprite_selection_tracks_oam_writes_dma_and_midframe_height_changes() {
    let mut cart = patterned_cart();
    let mut p = Ppu::power();
    p.transfer_oam(&[255; 256]);
    p.fetch_sprites(0, &cart);
    assert_eq!(p.raster.numsprites, 0);
    p.write_oam(0);
    p.fetch_sprites(7, &cart);
    assert!(p.raster.blurp);
    p.fetch_sprites(8, &cart);
    assert_eq!(p.raster.numsprites, 0);
    p.ctrl = 0x20;
    p.fetch_sprites(15, &cart);
    assert_eq!(p.raster.numsprites, 1);
    p.write(0x2003, 0, 0, &mut cart);
    p.transfer_oam(&[255; 256]);
    p.fetch_sprites(15, &cart);
    assert_eq!(p.raster.numsprites, 0);
}

#[test]
fn sprite_selection_matches_ordered_oam_scan() {
    let cart = patterned_cart();
    let mut p = Ppu::power();
    for height in [8, 16] {
        p.ctrl = if height == 16 { 32 } else { 8 };
        for (i, e) in p.oam.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let y = if i % 3 == 0 { 9 } else { (i * 73) as u8 };
            *e = [y, i as u8, (i * 129) as u8, 255 - i as u8];
        }
        for n in 0..LINES {
            let mut expected = p.raster.sprbuf;
            let mut count = 0;
            let mut zero = false;
            for (i, &[y, tile, attr, x]) in p.oam.as_chunks::<4>().0.iter().enumerate() {
                let t = n.wrapping_sub(y as usize);
                if t < height {
                    if count < 8 {
                        let a = p.sprite_row(tile, attr, t as u32, 0x1000) as u16;
                        expected[count] = (
                            cart.ppu_read_sprite(a),
                            cart.ppu_read_sprite(a + 8),
                            attr,
                            x,
                        );
                    }
                    zero |= i == 0;
                    count += 1;
                }
            }
            p.status = 0x40;
            p.fetch_sprites(n, &cart);
            assert_eq!(p.raster.sprbuf, expected);
            assert_eq!(p.raster.numsprites, count.min(8));
            assert_eq!(p.raster.blurp, zero);
            assert_eq!(p.status, if count > 8 { 0x60 } else { 0x40 });
        }
    }
}

#[test]
fn unlimited_sprites_show_the_last_oam_entry_without_changing_priority_or_overflow() {
    let mut cart = tests::cart();
    cart.ppu_write(0, 0xff);
    let mut p = Ppu::power();
    p.pal[0x11] = 1;
    p.pal[0x15] = 2;
    p.pal[0x19] = 3;
    // First eight overlap at x=8; the ninth overlaps them and the last
    // sprite. The last four pixels can come only from sprite 63.
    let mut oam = [255; 256];
    for entry in oam[..32].as_chunks_mut::<4>().0 {
        *entry = [0, 0, 0, 8];
    }
    oam[32..36].copy_from_slice(&[0, 0, 1, 12]);
    oam[252..].copy_from_slice(&[0, 0, 2, 16]);
    p.transfer_oam(&oam);
    for unlimited in [false, true, false] {
        p.configure_video(HEIGHT, &Palette::Reference, unlimited);
        p.status = 0;
        p.fetch_sprites(0, &cart);
        p.build_sprite_line();
        assert_eq!(p.status, 0x20);
        assert_eq!((p.raster.sphitx, p.raster.sphitdata), (8, 0xff));
        assert_eq!(p.raster.sprline[8..16], [1; 8]);
        assert_eq!(
            p.raster.sprline[16..20],
            [if unlimited { 2 } else { NO_SPRITE }; 4]
        );
        assert_eq!(
            p.raster.sprline[20..24],
            [if unlimited { 3 } else { NO_SPRITE }; 4]
        );
    }
}

#[test]
fn changing_crop_or_palette_recolors_unchanged_rows() {
    let mut p = Ppu::power();
    for (y, row) in p.pixels.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
        row.fill((y % 64) as u8);
    }
    p.convert();
    let cropped = p.frame.clone();
    p.rgb_valid = true;
    p.unchanged.fill(true);
    p.configure_video(LINES, &Palette::Reference, false);
    p.convert();
    assert_eq!(p.frame.len(), WIDTH * LINES);
    assert_eq!(&p.frame[CROP * WIDTH..(CROP + HEIGHT) * WIDTH], cropped);
    assert_eq!(p.frame[0], PALETTE[0]);
    assert_eq!(p.frame[WIDTH * LINES - 1], PALETTE[47]);

    let custom = Palette::Custom(Box::new([0x205080; 64]));
    p.emph_lines[2] = 3;
    p.rgb_valid = true;
    p.unchanged.fill(true);
    p.configure_video(LINES, &custom, false);
    p.convert();
    assert_eq!(p.frame[WIDTH], 0x205080);
    assert_eq!(p.frame[2 * WIDTH], emph(0x205080, 3));
    p.emph_lines[2] = 0;
    p.configure_video(HEIGHT, &Palette::Reference, false);
    p.convert();
    assert_eq!(p.frame, cropped);
}

#[test]
fn color_presets_scale_chroma_and_keep_grays_neutral() {
    let mut p = Ppu::power();
    // Reference index 1 is (36, 24, 142), with rounded luma 41.
    p.pixels[CROP * WIDTH] = 1;
    for (preset, expected) in [
        (Palette::Vivid, 0x2314a7),
        (Palette::Soft, 0x261d74),
        (Palette::Grayscale, 0x292929),
    ] {
        p.configure_video(HEIGHT, &preset, false);
        p.convert();
        assert_eq!(p.frame[0], expected);
        assert_eq!(p.frame[1], PALETTE[0]);
    }
}

#[test]
fn conversion_matches_channel_scaling_for_all_emphasis_and_pixel_bytes() {
    let mut p = Ppu::power();
    for y in 0..LINES {
        p.emph_lines[y] = ((y / 3) & 7) as u8;
        for x in 0..WIDTH {
            p.pixels[y * WIDTH + x] = (x + y) as u8;
        }
    }
    p.convert();
    for (i, &actual) in p.frame.iter().enumerate() {
        let y = i / WIDTH + CROP;
        let rgb = PALETTE[((i % WIDTH) + y) & 63];
        let mut expected = 0;
        for c in 0..3 {
            let (mul, shift) = EMPHASIS[((y / 3) & 7) * 3 + c];
            let channel = (rgb >> (16 - 8 * c)) & 255;
            expected = (expected << 8) | ((channel * mul) >> shift).min(255);
        }
        assert_eq!(actual, expected);
    }
}
