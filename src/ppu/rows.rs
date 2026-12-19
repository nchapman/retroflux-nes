//! Cache complete, uninterrupted background fetches. The cartridge owns the
//! cache so a different CHR image can never inherit a row. Compare the actual
//! tile and attribute bytes, not just the address or a hash of VRAM.

use super::{BEHIND, Ppu, TILES, WIDTH, background_palettes, tile_pixels};
use crate::board::Cartridge;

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
    pixels: [u8; WIDTH + 8],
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
            // Store an unclipped row plus the first lookahead tile so fine X
            // can move between frames without refetching patterns.
            self.render_span(0, TILES, cart, 0);
            let mut pixels = [0; WIDTH + 8];
            pixels[..WIDTH].copy_from_slice(&self.raster.bg);
            let [lo, hi] = self.raster.pshift;
            let tail = tile_pixels(
                &background_palettes(&self.pal),
                self.raster.atlatch,
                lo >> 8,
                hi >> 8,
            );
            pixels[WIDTH..].copy_from_slice(&tail.to_le_bytes());
            cart.rows.entries[y] = Some(Row {
                inputs,
                generation,
                pixels,
                next: self.refresh_addr,
                patterns: self.raster.pshift,
                latch: self.raster.atlatch,
            });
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
