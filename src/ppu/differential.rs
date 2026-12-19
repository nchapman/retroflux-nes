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
