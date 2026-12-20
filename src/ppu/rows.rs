//! Cache complete, uninterrupted background fetches. The cartridge owns the
//! cache so a different CHR image can never inherit a row. Compare the actual
//! tile and attribute bytes, not just the address or a hash of VRAM.

use super::{BEHIND, Ppu, TILES, WIDTH, background_palettes, tile_pixels};
use crate::board::Cartridge;
#[cfg(feature = "profile")]
use crate::profile::{Counter, add};

#[derive(Clone, PartialEq, Eq)]
struct Inputs {
    addr: u16,
    banks: [usize; 4],
    palette: [u8; 16],
    tiles: [[u8; 32]; 2],
    attributes: [[u8; 8]; 2],
}

#[derive(Clone)]
struct Row {
    inputs: Inputs,
    generation: u64,
    pixels: [u8; TILES as usize * 8],
    next: u16,
    patterns: [u32; 2],
    latch: u8,
}

/// One entry per coarse/fine Y pair. Not machine state.
#[derive(Clone)]
pub(crate) struct Rows {
    entries: Vec<Option<Row>>,
    generation: u64,
}

impl std::fmt::Debug for Rows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Rows")
    }
}

impl Rows {
    pub(crate) fn new() -> Self {
        Self {
            entries: vec![None; 256],
            generation: 0,
        }
    }

    pub(crate) fn invalidate(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.entries.fill(None);
        }
    }
}

impl Ppu {
    pub(super) fn finish_background(&mut self, cart: &mut Cartridge) {
        if self.raster.firsttile != 0 || !self.screen_on() || !cart.cacheable_nametables() {
            #[cfg(feature = "profile")]
            add(Counter::BackgroundFallback, 1);
            self.refresh_line(super::LINE_END, cart);
            return;
        }
        let addr = self.refresh_addr;
        let y = usize::from((addr >> 12) & 7 | (addr >> 2) & 0xf8);
        let inputs = self.row_inputs(cart);
        let generation = cart.rows.generation;
        if !cart.rows.entries[y]
            .as_ref()
            .is_some_and(|row| row.generation == generation && row.inputs == inputs)
        {
            #[cfg(feature = "profile")]
            add(Counter::BackgroundBuild, 1);
            cart.rows.entries[y] = Some(self.fetch_row(inputs, generation, cart));
        } else {
            #[cfg(feature = "profile")]
            add(Counter::BackgroundReuse, 1);
        }
        if let Some(row) = &cart.rows.entries[y] {
            let x = usize::from(self.x_offset & 7);
            self.raster.bg.copy_from_slice(&row.pixels[x..x + WIDTH]);
            if self.mask & 2 == 0 {
                self.raster.bg[..8].fill(self.pal[0] | BEHIND);
            }
            self.refresh_addr = row.next;
            self.raster.pshift = row.patterns;
            self.raster.atlatch = row.latch;
            self.raster.pline = WIDTH;
            self.raster.firsttile = TILES;
        }
        self.check_sprite_hit(super::LINE_END);
    }

    // The key already holds both nametable rows in fetch order. Walk that
    // 64-tile ring directly and keep both lookahead tiles in the shifters.
    fn fetch_row(&self, inputs: Inputs, generation: u64, cart: &Cartridge) -> Row {
        let addr = inputs.addr;
        let first = usize::from(addr & 31);
        let fine_y = (addr >> 12) & 7;
        let attr_y = (addr >> 4) & 4;
        let palettes = background_palettes(&self.pal);
        let chr = cart.chr_image();
        let mut pixels = [0; TILES as usize * 8];
        let mut patterns = [0; 2];
        let mut latch = 0;
        for (i, dst) in pixels.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let x = (first + i) & 63;
            let tile = inputs.tiles.as_flattened()[x];
            let attr = inputs.attributes.as_flattened()[x >> 2];
            let cc = (attr >> (attr_y | (x as u16 & 2))) & 3;
            let base = inputs.banks[usize::from(tile >> 6)];
            let offset = base | (usize::from(tile & 63) << 4) | usize::from(fine_y);
            let (lo, hi) = (chr[offset], chr[offset | 8]);
            *dst = tile_pixels(&palettes, cc, u32::from(lo), u32::from(hi)).to_le_bytes();
            patterns[0] = (patterns[0] << 8) | u32::from(lo);
            patterns[1] = (patterns[1] << 8) | u32::from(hi);
            latch = (latch >> 2) | (cc << 2);
        }
        let end = first as u16 + TILES as u16;
        let next = ((addr & !31) | (end & 31)) ^ ((end & 32) << 5);
        Row {
            inputs,
            generation,
            pixels,
            next,
            patterns,
            latch,
        }
    }

    fn row_inputs(&self, cart: &Cartridge) -> Inputs {
        let addr = self.refresh_addr;
        let pages = [cart.nt_page(addr), cart.nt_page(addr ^ 0x400)];
        let tile = usize::from(addr & 0x3e0);
        let attr = 0x3c0 | usize::from((addr >> 4) & 0x38);
        let mut inputs = Inputs {
            addr,
            banks: cart.pattern_banks(self.ctrl),
            palette: [0; 16],
            tiles: [[0; 32]; 2],
            attributes: [[0; 8]; 2],
        };
        inputs.palette.copy_from_slice(&self.pal[..16]);
        for (i, base) in pages.into_iter().enumerate() {
            inputs.tiles[i].copy_from_slice(&self.vram[base + tile..][..32]);
            inputs.attributes[i].copy_from_slice(&self.vram[base + attr..][..8]);
        }
        inputs
    }
}
