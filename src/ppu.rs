//! PPU registers, progressive scanline raster and frame timing.
//!
//! The frame begins at vblank, as on the pinned reference: the image
//! presented for a frame is the 240 scanlines drawn during it. A scanline
//! is drawn in tile-sized chunks while the CPU runs — a PPU register
//! access first brings the line up to the current dot, and the remainder
//! is drawn at dot 256 of the line — so a mid-scanline register write
//! splits the line at the right pixel. Palette and emphasis are resolved
//! per scanline when the frame is presented.
//!
//! Two power-on frames run the CPU without a vblank flag, NMI or drawing
//! and present a plain backdrop image (`ppudead`).

mod rows;
pub(crate) use rows::Rows;

use crate::board::Cartridge;
use crate::options::Palette;
#[cfg(feature = "profile")]
use crate::profile::{Counter, add};
use crate::ram::{Chip, Ram};
use crate::snapshot::snapshot_record;
use crate::tables::{EMPHASIS, PALETTE};

/// Visible output width.
pub const WIDTH: usize = 256;
/// Default height after the 8-row top and bottom overscan crop.
pub const HEIGHT: usize = 224;
const CROP: usize = 8;
const DOTS_PER_LINE: u32 = 341;
const FRAME_DOTS: u32 = 89_342;
/// Scanlines drawn per frame.
pub(crate) const LINES: usize = 240;

// Frame dot thresholds; the frame origin is the start of vblank.
/// $2002 bit 7 is set.
const VB_SET: u32 = 341;
/// The NMI line is asserted.
const NMI_DOT: u32 = 353;
/// Status bits are cleared (pre-render line).
const VB_CLEAR: u32 = 7161;
/// Mapper scanline hook on the pre-render line (the reference's hblank IRQ hook).
const PRERENDER_HOOK: u32 = VB_CLEAR + 256;
/// Refresh address reloaded and scanline 0 rendering armed.
const ADDR_RELOAD: u32 = 7486;
/// Scanline 0 begins (one dot earlier on odd frames).
const VIS_START: u32 = 7502;

// Dots within a visible scanline.
const LINE_HOOK_DOT: u32 = 0;
const RENDER_DOT: u32 = 256;
const HRELOAD_DOT: u32 = 262;
/// Mapper scanline hook (the reference's hblank IRQ hook), ten dots after the line end.
const IRQ_DOT: u32 = 266;
const ARM_DOT: u32 = 325;

/// `lastpixel` passed when the rest of the line is drawn at `RENDER_DOT`.
const LINE_END: i32 = 272;
/// `lastpixel` from which the vertical address increment is applied.
const FIX_DOT: i32 = 268;
/// Tiles fetched per line: two ahead of the 256 pixels.
const TILES: i32 = 34;

/// Line-buffer marker: background palette entry 0, or a sprite behind the background.
const BEHIND: u8 = 0x40;
/// Line-buffer marker: no sprite pixel.
const NO_SPRITE: u8 = 0x80;
/// Sprite-0 hit tracker value when no sprite 0 candidate is on the line.
const NO_HIT: u32 = 0x100;

/// PPU register, raster and timing state. Standalone instances use an inline
/// nametable array; the SDK machine supplies the host-visible allocation.
#[derive(Clone, Debug)]
pub struct Ppu<R = [u8; 2048]> {
    /// $2000 control.
    pub ctrl: u8,
    /// $2001 mask.
    pub mask: u8,
    /// $2002 status.
    pub status: u8,
    /// $2003 OAM address.
    pub oam_addr: u8,
    /// Secondary-OAM pointer the $2004 write path uses (`$2003 & 7`, advancing with `oam_addr`).
    oam_layout: u8,
    vtoggle: u8,
    x_offset: u8,
    temp_addr: u16,
    refresh_addr: u16,
    vram_buffer: u8,
    gen_latch: u8,
    /// 2 KiB nametable RAM.
    pub vram: R,
    /// Palette RAM.
    pub pal: [u8; 32],
    /// Palette mirrors at $3F04/$3F08/$3F0C, kept apart from the backdrop copies.
    pub upal: [u8; 3],
    /// OAM.
    oam: [u8; 256],
    // Derived from OAM only. Pad beyond Y=255 so offscreen sprites never wrap.
    sprite_rows: Option<[u64; 256 + 8]>,
    /// Odd-frame toggle: odd live frames are one dot shorter.
    pub kook: u8,
    /// Warm-up frames still to run without vblank flag, NMI or drawing.
    pub ppudead: u8,
    /// Dots elapsed in the current frame.
    pub dots: u32,
    /// Whether a frame has been drawn since power-on (the reference's scanline counter is
    /// 240 rather than 0 in vblank only after that).
    drawn: bool,
    /// NMI request edge handed to the CPU.
    pub nmi_edge: bool,
    /// NMI requested by enabling it during vblank; the reference takes it one
    /// instruction later than a vblank-start NMI.
    pub nmi_delayed: bool,
    // Output preferences and scratch data, not serialized machine state.
    colors: Option<Box<[[u32; 64]; 8]>>,
    unlimited: bool,
    extra_sprites: Vec<(u8, u8, u8, u8)>,
    /// Rendered XRGB8888 image of the last frame.
    pub frame: Vec<u32>,
    /// Scanline image: `LINES` rows of 256 resolved palette indices.
    pixels: Vec<u8>,
    /// Colour emphasis in force when each scanline was finished.
    emph_lines: [u8; LINES],
    raster: Raster,
    /// This line did not earn its scanline hook at the line end, so the
    /// reference checks again at `ARM_DOT`. Never set at a frame boundary.
    hook_retry: bool,
    /// Frame dot up to which the reference drew the current line when it
    /// started, or 0. Drawn only before a change that would show: until then
    /// the whole line can still come from the row cache. Never set at a frame
    /// boundary.
    owed_start: u32,
    /// End of the CPU step that crossed the latest line start, if the machine
    /// reported it before catching the raster up. Reset with each frame.
    line_crossing: u32,
    // Host output is absent from snapshots. Only a complete machine frame
    // can establish that the previous RGB buffer matches its index rows.
    rgb_valid: bool,
    unchanged: [bool; LINES],
}

macro_rules! ppu_record {
    ($($fields:tt)*) => {
        snapshot_record!(Ppu<Chip> $($fields)*);
        #[cfg(test)]
        snapshot_record!(Ppu $($fields)*);
    };
}

ppu_record!({
    ctrl,
    mask,
    status,
    oam_addr,
    oam_layout,
    vtoggle,
    x_offset,
    temp_addr,
    refresh_addr,
    vram_buffer,
    gen_latch,
    vram,
    pal,
    upal,
    oam,
    kook,
    ppudead,
    dots,
    drawn,
    nmi_edge,
    nmi_delayed,
    pixels,
    emph_lines,
    raster,
} skip { hook_retry, owed_start, line_crossing, sprite_rows, colors, unlimited, extra_sprites, frame, rgb_valid, unchanged });

/// Progressive scanline renderer: the current line is drawn in tile-sized chunks.
#[derive(Clone, Debug)]
struct Raster {
    /// Frame dot at which the line was armed (dot 325 of the previous line, or of
    /// the pre-render line); a register access draws up to `dots - armed_at`.
    armed_at: i32,
    /// Whether the scanline hook at this line's `IRQ_DOT` fires, decided at the
    /// line end like the reference.
    hook_pending: bool,
    /// Whether register accesses draw; cleared once the line is finished, set when armed.
    active: bool,
    /// Next tile to fetch; pixels of tile n are emitted at fetch n + 2.
    firsttile: i32,
    /// Pixel where the next fetched tile, or the next backdrop span with rendering off, lands.
    pline: usize,
    /// 16-bit pattern shift registers holding the two most recent tiles.
    pshift: [u32; 2],
    /// Attribute values of the last two tiles (low two bits: the earlier tile).
    atlatch: u8,
    /// Whether the vertical address increment is still owed for this line.
    tofix: bool,
    /// Background pixels of the current line: palette entries, with `BEHIND` on entry 0.
    bg: [u8; 256],
    /// Sprite pixels of the current line: palette entry, `BEHIND` or `NO_SPRITE`.
    sprline: [u8; 256],
    /// Sprites fetched for the next line: pattern rows, attributes and x.
    sprbuf: [(u8, u8, u8, u8); 8],
    numsprites: usize,
    /// Sprite 0 is among the fetched sprites.
    blurp: bool,
    /// Sprite pixels are present on the current line.
    spork: bool,
    /// X of sprite 0 on the current line; `NO_HIT` when none.
    sphitx: u32,
    /// Opaque-pixel mask of sprite 0 on the current line.
    sphitdata: u8,
}

snapshot_record!(Raster {
    armed_at,
    hook_pending,
    active,
    firsttile,
    pline,
    pshift,
    atlatch,
    tofix,
    bg,
    sprline,
    sprbuf,
    numsprites,
    blurp,
    spork,
    sphitx,
    sphitdata,
});

impl Default for Ppu {
    fn default() -> Self {
        Self::power()
    }
}

impl Ppu {
    /// Power-on state.
    pub fn power() -> Self {
        Self::with_vram([0; 2048])
    }
}

impl<R: Ram> Ppu<R> {
    pub(crate) fn with_vram(vram: R) -> Self {
        Self {
            ctrl: 0,
            mask: 0,
            status: 0,
            oam_addr: 0,
            oam_layout: 0,
            vtoggle: 0,
            x_offset: 0,
            temp_addr: 0,
            refresh_addr: 0,
            vram_buffer: 0,
            gen_latch: 0,
            vram,
            pal: [0; 32],
            upal: [0; 3],
            oam: [0; 256],
            kook: 0,
            ppudead: 2,
            dots: 0,
            drawn: false,
            nmi_edge: false,
            nmi_delayed: false,
            colors: None,
            unlimited: false,
            extra_sprites: Vec::new(),
            frame: vec![0; WIDTH * HEIGHT],
            pixels: vec![0; 256 * LINES],
            emph_lines: [0; LINES],
            sprite_rows: None,
            rgb_valid: false,
            unchanged: [false; LINES],
            hook_retry: false,
            owed_start: 0,
            line_crossing: 0,
            raster: Raster {
                armed_at: 0,
                hook_pending: false,
                active: false,
                firsttile: 0,
                pline: 0,
                pshift: [0; 2],
                atlatch: 0,
                tofix: false,
                bg: [0xff; 256],
                sprline: [NO_SPRITE; 256],
                sprbuf: [(0, 0, 0, 0); 8],
                numsprites: 0,
                blurp: false,
                spork: false,
                sphitx: NO_HIT,
                sphitdata: 0,
            },
        }
    }

    pub(crate) fn configure_video(&mut self, height: usize, palette: &Palette, unlimited: bool) {
        self.frame.resize(WIDTH * height, 0);
        self.colors = palette.colors();
        self.rgb_valid = false;
        self.unlimited = unlimited;
    }

    /// Reset state (register file only; memory persists as on the reference).
    pub fn reset(&mut self) {
        self.ctrl = 0;
        self.mask = 0;
        self.status = 0;
        self.oam_addr = 0;
        self.oam_layout = 0;
        self.gen_latch = 0;
        self.vram_buffer = 0;
        self.temp_addr = 0;
        self.refresh_addr = 0;
        self.vtoggle = 0;
        self.rgb_valid = false;
        self.ppudead = 2;
        self.kook = 0;
        self.raster.active = false;
    }

    /// Whether background or sprites are enabled.
    fn rendering(&self) -> bool {
        self.mask & 0x18 != 0
    }

    /// Show background (`$2001` bit 3).
    fn screen_on(&self) -> bool {
        self.mask & 0x08 != 0
    }

    /// Show sprites (`$2001` bit 4).
    fn sprite_on(&self) -> bool {
        self.mask & 0x10 != 0
    }

    /// Total dots in the current frame: odd live frames are one dot shorter.
    fn frame_dots(&self) -> u32 {
        FRAME_DOTS - self.kook as u32
    }

    /// First dot of the visible region for this frame.
    fn vis_base(&self) -> u32 {
        VIS_START - self.kook as u32
    }

    /// Frame dot at which visible scanline `n` reaches offset `off`.
    fn line_dot(&self, n: usize, off: u32) -> u32 {
        self.vis_base() + n as u32 * DOTS_PER_LINE + off
    }

    /// Reference scanline counter at frame dot `dots`: 0 from power-on until the first
    /// drawn frame, then the line being drawn (its end counts as the next), and 240 in vblank.
    fn scanline_at(&self, dots: u32) -> i32 {
        if self.ppudead != 0 {
            return 0;
        }
        let base = self.vis_base();
        if dots < base {
            return if self.drawn { LINES as i32 } else { 0 };
        }
        let rel = dots - base;
        ((rel / DOTS_PER_LINE) + u32::from(rel % DOTS_PER_LINE >= ARM_DOT)) as i32
    }

    // ----- frame timing ---------------------------------------------------

    /// Run the PPU to frame dot `target` (clamped to the frame end); true when
    /// the frame ended. The cartridge's scanline hook fires where the reference
    /// calls its hblank IRQ hook.
    pub fn advance(&mut self, target: u32, cart: &mut Cartridge) -> bool {
        // Public callers can mutate the frame buffer between calls.
        self.rgb_valid = false;
        self.advance_from(self.deadline(), target, cart).is_none()
    }

    /// Consume due events and return the next deadline, or None at frame end.
    pub(crate) fn advance_from(
        &mut self,
        mut next: u32,
        target: u32,
        cart: &mut Cartridge,
    ) -> Option<u32> {
        let end = self.frame_dots();
        while next <= target {
            self.dots = next;
            if next >= end {
                self.end_frame(cart);
                return None;
            }
            if next >= self.vis_base() {
                next = self.advance_line_events(target, cart);
            } else {
                self.fire_event(cart);
                next = self.next_event();
            }
        }
        self.dots = target;
        Some(next)
    }

    /// First boundary requiring PPU work. Warm-up has no intermediate events.
    pub(crate) fn deadline(&self) -> u32 {
        if self.ppudead != 0 {
            self.frame_dots()
        } else {
            self.next_event()
        }
    }

    /// With no intervening I/O, the CPU only needs to stop for NMI,
    /// mapper IRQ clocks and the frame boundary. Schedule even masked
    /// clocks: intervening instructions can enable rendering or IRQs.
    pub(crate) fn cpu_deadline(&self, cart: &Cartridge) -> u32 {
        self.mapper_deadline(cart).min(self.sprite_zero_deadline())
    }

    /// First dot after `dots` where a visible line is armed, or never.
    pub(crate) fn line_start_after(&self, dots: u32) -> u32 {
        let first = self.line_dot(0, ARM_DOT);
        let line = (dots + DOTS_PER_LINE).saturating_sub(first) / DOTS_PER_LINE;
        if self.ppudead == 0 && line < LINES as u32 - 1 {
            first + line * DOTS_PER_LINE
        } else {
            u32::MAX
        }
    }

    /// The CPU step crossing the latest line start ended at `dots`. What the
    /// new line draws at once depends on how far that step ran past it.
    pub(crate) fn cross_line_start(&mut self, dots: u32) {
        self.line_crossing = dots;
    }

    /// Next line start with sprite 0 on it, or never. The hit check depends on
    /// how far the CPU step crossing that dot ran past it.
    fn sprite_zero_deadline(&self) -> u32 {
        let base = self.vis_base();
        if self.ppudead != 0 || self.dots >= base && self.status & 0x40 != 0 {
            return u32::MAX;
        }
        let height = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let first = usize::from(self.oam[0]);
        let reached = (self.dots + DOTS_PER_LINE - ARM_DOT).saturating_sub(base) / DOTS_PER_LINE;
        let line = first.max(reached as usize);
        if line < (first + height).min(LINES - 1) {
            self.line_dot(line, ARM_DOT)
        } else {
            u32::MAX
        }
    }

    /// Where a loop without side effects must stop, given that something else
    /// ends it at `limit`. No access can expose how the lines it crosses began,
    /// except for the last one before it ends and those with sprite 0.
    pub(crate) fn idle_deadline(&self, cart: &Cartridge, now: u32, limit: u32) -> u32 {
        let end = self
            .mapper_deadline(cart)
            .min(self.sprite_zero_deadline())
            .min(limit);
        let first = self.line_dot(0, ARM_DOT);
        if self.ppudead != 0 || end <= first {
            return end;
        }
        let line = ((end - 1 - first) / DOTS_PER_LINE).min(LINES as u32 - 2);
        let last = first + line * DOTS_PER_LINE;
        if last > now { last } else { end }
    }

    fn mapper_deadline(&self, cart: &Cartridge) -> u32 {
        let end = self.frame_dots();
        if self.ppudead != 0 {
            return end;
        }
        if self.dots < NMI_DOT {
            return NMI_DOT;
        }
        let first = match cart.mapper() {
            4 | 48 | 76 | 118 | 119 if self.dots < PRERENDER_HOOK => return PRERENDER_HOOK,
            4 | 48 | 76 | 118 | 119 => self.vis_base() + IRQ_DOT,
            5 => self.vis_base() + LINE_HOOK_DOT,
            _ => return end,
        };
        if self.dots < first {
            return first;
        }
        let elapsed = (self.dots - first) % DOTS_PER_LINE;
        (self.dots - elapsed + DOTS_PER_LINE).min(end)
    }

    /// Earliest scheduled event after the current dot, or the frame end.
    fn next_event(&self) -> u32 {
        let d = self.dots;
        let base = self.vis_base();
        if d < base {
            for ev in [VB_SET, NMI_DOT, VB_CLEAR, PRERENDER_HOOK, ADDR_RELOAD] {
                if ev > d {
                    return ev;
                }
            }
            return base;
        }
        let off = (d - base) % DOTS_PER_LINE;
        let at = if off < RENDER_DOT {
            RENDER_DOT
        } else if off < HRELOAD_DOT {
            HRELOAD_DOT
        } else if off < IRQ_DOT {
            IRQ_DOT
        } else if off < ARM_DOT {
            ARM_DOT
        } else {
            DOTS_PER_LINE
        };
        d - off + at
    }

    fn fire_event(&mut self, cart: &mut Cartridge) {
        match self.dots {
            VB_SET => {
                self.status |= 0x80;
                self.oam_addr = 0;
                self.oam_layout = 0;
            }
            NMI_DOT => {
                if self.ctrl & 0x80 != 0 {
                    self.nmi_edge = true;
                }
            }
            VB_CLEAR => self.status &= 0x1f,
            PRERENDER_HOOK => {
                self.raster.hook_pending = self.hook_enabled();
                self.fire_hook(cart);
                if self.rendering() {
                    cart.observe_ppu(0x2000);
                    cart.observe_ppu(0);
                }
            }
            ADDR_RELOAD => {
                self.start_visible();
                if self.rendering() {
                    cart.observe_ppu(self.refresh_addr & 0x3fff);
                }
            }
            _ => {}
        }
    }

    /// Whether the reference calls its hblank IRQ hook: rendering is on, and
    /// not both pattern tables come from `$1000` (the A12 shortcut).
    fn hook_enabled(&self) -> bool {
        self.rendering() && self.ctrl & 0x38 != 0x18
    }

    /// Call the cartridge's scanline hook if the line earned one.
    fn fire_hook(&mut self, cart: &mut Cartridge) {
        if self.raster.hook_pending {
            cart.scanline_hook();
        }
        self.raster.hook_pending = false;
    }

    /// Pre-render line: reload the refresh address and arm scanline 0.
    fn start_visible(&mut self) {
        if self.rendering() {
            self.refresh_addr = self.temp_addr;
        }
        self.raster.numsprites = 0;
        self.extra_sprites.clear();
        self.raster.spork = false;
        self.arm(ADDR_RELOAD as i32);
    }

    /// Run the visible events reached in this line in dot order. A CPU
    /// access can split the line anywhere; resume at the first unspent dot.
    fn advance_line_events(&mut self, target: u32, cart: &mut Cartridge) -> u32 {
        let rel = self.dots - self.vis_base();
        let n = (rel / DOTS_PER_LINE) as usize;
        let off = rel % DOTS_PER_LINE;
        let start = self.dots - off;
        if off == LINE_HOOK_DOT && self.rendering() {
            cart.line_start_hook(n);
        }
        if target < start + RENDER_DOT {
            return start + RENDER_DOT;
        }
        if off <= RENDER_DOT {
            self.raster.hook_pending = self.hook_enabled();
            self.hook_retry = !self.raster.hook_pending;
            self.finish_line(n, cart);
        }
        if target < start + HRELOAD_DOT {
            return start + HRELOAD_DOT;
        }
        if off <= HRELOAD_DOT {
            self.reload_horizontal();
        }
        if target < start + IRQ_DOT {
            return start + IRQ_DOT;
        }
        if off <= IRQ_DOT {
            self.fire_hook(cart);
        }
        if target < start + ARM_DOT {
            return start + ARM_DOT;
        }
        self.dots = start + ARM_DOT;
        if std::mem::take(&mut self.hook_retry) && self.hook_enabled() {
            cart.scanline_hook();
        }
        self.advance_line(n, target, cart);
        start + DOTS_PER_LINE
    }

    fn end_frame(&mut self, cart: &mut Cartridge) {
        if self.ppudead != 0 {
            // Warm-up: the reference fills the image with palette entry 0 and
            // leaves the emphasis of the lines last drawn before a reset.
            let colors = self.colors.as_deref().unwrap_or(&COLORS);
            let crop = if self.frame.len() == WIDTH * HEIGHT {
                CROP
            } else {
                0
            };
            for (row, &e) in self.frame.chunks_mut(WIDTH).zip(&self.emph_lines[crop..]) {
                row.fill(colors[usize::from(e)][0]);
            }
            self.ppudead -= 1;
        } else {
            self.convert();
            self.rgb_valid = true;
            self.drawn = true;
            self.kook ^= 1;
            // Past the last visible line: MMC5 ends its scanline count here.
            if self.rendering() {
                cart.line_start_hook(LINES);
            }
        }
        self.dots = 0;
        self.line_crossing = 0;
    }

    // ----- progressive line drawing -----------------------------------------

    /// Bring the current scanline up to `dots` (frame dot): tiles the CPU has
    /// already reached are rendered with the state before the pending change.
    pub(crate) fn line_update(&mut self, dots: u32, cart: &mut Cartridge) {
        self.settle_line_start(cart);
        self.draw_to(dots, cart);
    }

    /// Draw what the reference drew when the current line started. Call before
    /// anything that changes the picture without a catch-up of its own.
    pub(crate) fn settle_line_start(&mut self, cart: &mut Cartridge) {
        let dots = std::mem::take(&mut self.owed_start);
        if dots != 0 {
            // The reference leaves the scroll increment to a later catch-up.
            self.raster.tofix = false;
            self.draw_to(dots, cart);
            self.raster.tofix = true;
        }
    }

    fn draw_to(&mut self, dots: u32, cart: &mut Cartridge) {
        if self.raster.active {
            let lastpixel = dots as i32 - self.raster.armed_at;
            self.refresh_line(lastpixel, cart);
        }
    }

    /// Tiles of the current scanline already rendered.
    #[cfg(test)]
    pub(crate) fn tiles_drawn(&self) -> i32 {
        self.raster.firsttile
    }

    /// Dot within the current scanline (0-340).
    #[cfg(test)]
    pub(crate) fn dot_in_line(&self) -> u32 {
        self.dots % 341
    }

    /// Arm the renderer for a scanline at frame dot `dots`.
    fn arm(&mut self, dots: i32) {
        let r = &mut self.raster;
        r.armed_at = dots;
        r.active = true;
        r.firsttile = 0;
        r.pline = 0;
        r.tofix = true;
        r.bg = [0xff; 256];
    }

    /// Draw tiles `firsttile..lastpixel / 8`, applying the owed address updates.
    fn refresh_line(&mut self, lastpixel: i32, cart: &mut Cartridge) {
        let lasttile = self.render_end(lastpixel);
        let firsttile = self.raster.firsttile;
        if lasttile <= firsttile {
            return;
        }
        let blank = !self.screen_on() && !self.sprite_on();
        if blank {
            self.fill_backdrop(lasttile - firsttile);
        } else {
            #[cfg(feature = "profile")]
            add(Counter::ProgressiveTiles, (lasttile - firsttile) as u64);
            self.render_tiles(firsttile, lasttile, cart);
        }
        self.raster.firsttile = lasttile;
        if lastpixel >= FIX_DOT && self.raster.tofix {
            self.fixit1();
            self.raster.tofix = false;
        }
        if !blank {
            self.check_sprite_hit(lastpixel);
        }
    }

    /// Last tile to fetch for a line brought up to `lastpixel` (sprite-0 hit lookahead included).
    fn render_end(&self, lastpixel: i32) -> i32 {
        let mut lasttile = lastpixel >> 3;
        let sx = self.raster.sphitx;
        if sx != NO_HIT && self.status & 0x40 == 0 {
            let sx = sx as i32;
            if sx < lastpixel - 16 && sx >= (lasttile - 2) * 8 {
                lasttile += 1;
            }
        }
        lasttile.min(TILES)
    }

    /// Dot 256 of visible line `n`: finish the line, composite sprites and fetch the next line's.
    fn finish_line(&mut self, n: usize, cart: &mut Cartridge) {
        self.finish_background(cart);
        // A status poll late in the line can fetch the last tile before the
        // beam passes sprite 0's final pixels, leaving nothing to draw here.
        self.check_sprite_hit(LINE_END);
        // The reference's line end also advances the scroll when the last catch-up
        // had already drawn every tile before the fix-up point.
        if self.raster.tofix {
            self.fixit1();
            self.raster.tofix = false;
        }
        self.raster.active = false;
        self.owed_start = 0;
        if self.sprite_on() {
            self.copy_sprites();
        }
        self.composite(n);
        self.raster.sphitx = NO_HIT;
        if self.rendering() {
            self.fetch_sprites(n, cart);
        }
    }

    /// Dot 325 of visible line `n`: build the next line's sprite pixels and arm its renderer.
    /// Nothing is armed after the last line: the reference keeps no line pending through vblank.
    fn advance_line(&mut self, n: usize, target: u32, cart: &mut Cartridge) {
        if self.sprite_on() {
            self.build_sprite_line();
        }
        if n + 1 < LINES {
            self.arm(self.dots as i32);
            let target = if self.line_crossing >= self.dots {
                self.line_crossing
            } else {
                target
            };
            // The reference catches the new line up to the CPU at once.
            if target - self.dots >= 8 {
                self.owed_start = target;
            }
            // The lookahead can draw a sprite 0 hit's tile early, which delays
            // the check to a later tile.
            let window = i64::from(target) - i64::from(self.dots) - 16;
            if self.raster.sphitx != NO_HIT && window > i64::from(self.raster.sphitx) {
                self.settle_line_start(cart);
            }
        }
    }

    /// Resolve the line's pixels to palette indices with the greyscale and emphasis category bits.
    fn composite(&mut self, n: usize) {
        let (mut and, or) = match self.mask >> 5 {
            7 => (0x3fu8, 0xc0u8),
            e if e != 0 => (0xffu8, 0x40u8),
            _ => (0x3fu8, 0x80u8),
        };
        if self.rendering() && self.mask & 1 != 0 {
            and = 0x30;
        }
        let row = &mut self.pixels[n * WIDTH..][..WIDTH];
        let mut resolved = [0; WIDTH];
        for (pixel, &bg) in resolved.iter_mut().zip(&self.raster.bg) {
            *pixel = (bg & and) | or;
        }
        self.unchanged[n] = self.emph_lines[n] == self.mask >> 5 && row == resolved;
        row.copy_from_slice(&resolved);
        self.emph_lines[n] = self.mask >> 5;
    }

    pub(crate) fn validate_snapshot(&self) -> crate::snapshot::Result<()> {
        let r = &self.raster;
        if self.dots != 0 || self.ppudead > 2 || self.kook > 1 || r.active || r.hook_pending {
            return Err(crate::snapshot::SnapshotError::Value("PPU frame boundary"));
        }
        if self.vtoggle > 1
            || self.x_offset > 7
            || self.pal.iter().chain(&self.upal).any(|&v| v > 63)
            || self.emph_lines.iter().any(|&v| v > 7)
        {
            return Err(crate::snapshot::SnapshotError::Value("PPU registers"));
        }
        if !(0..=FRAME_DOTS as i32).contains(&r.armed_at)
            || !(0..=TILES).contains(&r.firsttile)
            || r.pline > TILES as usize * 8
            || !r.pline.is_multiple_of(8)
            || r.numsprites > r.sprbuf.len()
            || r.sphitx > NO_HIT
        {
            return Err(crate::snapshot::SnapshotError::Value("raster"));
        }
        Ok(())
    }

    /// A snapshot contains neither the host image nor the OAM index.
    pub(crate) fn invalidate_caches(&mut self) {
        self.rgb_valid = false;
        self.sprite_rows = None;
    }

    fn convert(&mut self) {
        let colors = self.colors.as_deref().unwrap_or(&COLORS);
        let crop = if self.frame.len() == WIDTH * HEIGHT {
            CROP
        } else {
            0
        };
        for (y, dst) in self
            .frame
            .as_chunks_mut::<WIDTH>()
            .0
            .iter_mut()
            .take(LINES)
            .enumerate()
        {
            let sy = y + crop;
            if self.rgb_valid && self.unchanged[sy] {
                continue;
            }
            #[cfg(feature = "profile")]
            add(Counter::RgbRows, 1);
            let palette = &colors[usize::from(self.emph_lines[sy] & 7)];
            let src = &self.pixels[sy * WIDTH..][..WIDTH];
            if self.colors.is_none() && self.emph_lines[sy] == 0 {
                for (out, &[a, b]) in dst
                    .as_chunks_mut::<2>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<2>().0)
                {
                    *out = PAIRS[usize::from(a & 63) | (usize::from(b & 63) << 6)];
                }
            } else {
                for (rgb, &pixel) in dst.iter_mut().zip(src) {
                    *rgb = palette[usize::from(pixel & 0x3f)];
                }
            }
        }
        self.unchanged.fill(false);
    }

    // ----- background -----------------------------------------------------

    fn render_span(&mut self, firsttile: i32, lasttile: i32, cart: &mut Cartridge, shift: u8) {
        let mut addr = self.refresh_addr;
        let vofs = (u16::from(self.ctrl & 0x10) << 8) | ((addr >> 12) & 7);
        let sprite16 = self.ctrl & 0x20 != 0;
        let mut p = self.raster.pline;
        let [mut lo, mut hi] = self.raster.pshift;
        let mut latch = self.raster.atlatch;
        // Decode buffered patterns with the palette in force at *emission*, even
        // if the CPU changed it or fine X since the last batch of fetches.
        let palettes = background_palettes(&self.pal);
        let mut left = tile_pixels(&palettes, latch, lo >> 8, hi >> 8);
        let extended = cart.extended_attributes();
        let observed = cart.observes_ppu();
        let mut attr = 0;
        for x in firsttile..lasttile {
            let right = tile_pixels(&palettes, latch >> 2, lo, hi);
            if x >= 2 {
                if let Some(dst) = self.raster.bg.get_mut(p..p + 8) {
                    // Shift the pair by whole pixels. Split the left shift so
                    // fine X = 0 never shifts a u64 by 64.
                    let pixels = (left >> shift) | ((right << 8) << (56 - shift));
                    dst.copy_from_slice(&pixels.to_le_bytes());
                }
                p += 8;
            }
            left = right;

            let nt = addr & 0x0fff;
            let tile = cart.read_nt(0x2000 | nt, &self.vram);
            let vadr = (u16::from(tile) << 4) | vofs;
            // fb919fb pputile.h resolves the pattern pointer before the
            // pattern hook: a latch affects the *following* tile.
            if observed {
                cart.observe_ppu(0x2000 | nt);
            }
            let (cc, a, b) = if extended {
                cart.extended_tile(nt, vadr)
            } else {
                // A normal attribute byte covers four adjacent tiles. Never
                // reuse it across a CPU access that can change RAM or banks.
                if observed || x == firsttile || nt & 3 == 0 {
                    let a = 0x23c0 | (nt & 0x0c00) | ((nt >> 4) & 0x38) | ((nt >> 2) & 7);
                    attr = cart.read_nt(a, &self.vram) >> ((nt >> 4) & 4);
                }
                let (a, b) = cart.background_planes(vadr, sprite16);
                ((attr >> (nt & 2)) & 3, a, b)
            };
            if observed {
                cart.observe_ppu(vadr);
            }
            latch = (latch >> 2) | (cc << 2);
            lo = (lo << 8) | u32::from(a);
            hi = (hi << 8) | u32::from(b);
            if addr & 0x1f == 0x1f {
                addr ^= 0x041f;
            } else {
                addr += 1;
            }
            if observed {
                cart.observe_ppu(0x2000 | (addr & 4095));
            }
        }
        self.refresh_addr = addr;
        self.raster.pshift = [lo, hi];
        self.raster.atlatch = latch;
        self.raster.pline = p;
    }

    fn render_tiles(&mut self, firsttile: i32, lasttile: i32, cart: &mut Cartridge) {
        self.render_span(firsttile, lasttile, cart, (self.x_offset & 7) * 8);
        if firsttile <= 2 && lasttile > 2 && self.mask & 2 == 0 {
            self.raster.bg[..8].fill(self.pal[0] | BEHIND);
        }
        if !self.screen_on() {
            // Sprites only: the background pixels just emitted revert to the backdrop.
            let start = ((firsttile - 2).max(0) * 8) as usize;
            let end = ((lasttile - 2).max(0) * 8) as usize;
            if end > start {
                self.raster.bg[start..end].fill(self.pal[0] | BEHIND);
            }
        }
    }

    /// Backdrop over the next `tiles` spans of 8 pixels with rendering off. The reference keeps
    /// no fetch lookahead here, so the spans land 16 pixels short of the tile positions.
    fn fill_backdrop(&mut self, tiles: i32) {
        let start = self.raster.pline.min(256);
        // The reference overruns into the next line, which is always redrawn in full.
        let end = (start + tiles as usize * 8).min(256);
        self.raster.bg[start..end].fill(self.pal[0] | BEHIND);
        self.raster.pline += tiles as usize * 8;
    }

    /// Vertical scroll increment at the end of a drawn line.
    fn fixit1(&mut self) {
        if !self.rendering() {
            return;
        }
        let mut rad = self.refresh_addr;
        if rad & 0x7000 == 0x7000 {
            rad ^= 0x7000;
            if rad & 0x3e0 == 0x3a0 {
                rad ^= 0x0ba0;
            } else if rad & 0x3e0 == 0x3e0 {
                rad ^= 0x03e0;
            } else {
                rad += 0x20;
            }
        } else {
            rad += 0x1000;
        }
        self.refresh_addr = rad;
    }

    /// Horizontal scroll reload at dot 262 of a drawn line.
    fn reload_horizontal(&mut self) {
        if !self.rendering() {
            return;
        }
        self.refresh_addr = (self.refresh_addr & 0xfbe0) | (self.temp_addr & 0x041f);
    }

    // ----- sprites --------------------------------------------------------

    fn check_sprite_hit(&mut self, lastpixel: i32) {
        let sx = self.raster.sphitx;
        if sx == NO_HIT {
            return;
        }
        // x never reaches 255 (no hit there), so the next line's buffer is never touched.
        let (sx, limit) = (sx as usize, (lastpixel - 16).clamp(0, 255) as usize);
        for x in sx..(sx + 8).min(limit) {
            let opaque = self.raster.sphitdata & (0x80 >> (x - sx)) != 0;
            if opaque && self.raster.bg[x] & BEHIND == 0 && x < 255 {
                self.status |= 0x40;
                self.raster.sphitx = NO_HIT;
                return;
            }
        }
    }

    /// Merge the current line's sprite pixels over the background with priority.
    fn copy_sprites(&mut self) {
        if !self.raster.spork {
            return;
        }
        self.raster.spork = false;
        let start = if self.mask & 4 != 0 { 0 } else { 8 };
        for x in start..256 {
            let s = self.raster.sprline[x];
            let opaque = s & NO_SPRITE == 0;
            let bg = &mut self.raster.bg[x];
            let front = (!s | *bg) & BEHIND != 0;
            *bg = if opaque & front { s } else { *bg };
        }
    }

    /// Evaluate OAM for scanline `n` (displayed on line `n + 1`). Keep the
    /// hardware overflow flag and first eight fetches even in unlimited mode.
    fn fetch_sprites(&mut self, n: usize, cart: &mut Cartridge) {
        self.raster.numsprites = 0;
        self.extra_sprites.clear();
        self.raster.blurp = false;
        let h = if self.ctrl & 0x20 != 0 { 16 } else { 8 };
        let vofs = u32::from(self.ctrl & 8 & (((self.ctrl & 0x20) ^ 0x20) >> 2)) << 9;
        let entries = self.oam.as_chunks::<4>().0;
        // Bit i denotes sprite i's first eight rows. For tall sprites, also
        // include the first halves from eight lines ago. A mid-frame size
        // change therefore needs no rebuild, and low bits retain OAM priority.
        let rows = self.sprite_rows.get_or_insert_with(|| {
            let mut rows = [0; 256 + 8];
            for (i, &[y, ..]) in entries.iter().enumerate() {
                for mask in &mut rows[usize::from(y)..][..8] {
                    *mask |= 1u64 << i;
                }
            }
            rows
        });
        let mut hits = rows[n];
        if h == 16 && n >= 8 {
            hits |= rows[n - 8];
        }
        while hits != 0 {
            if self.raster.numsprites == 8 {
                self.status |= 0x20;
                if !self.unlimited {
                    return;
                }
            }
            let i = hits.trailing_zeros() as usize;
            hits &= hits - 1;
            let [y, tile, attr, x] = entries[i];
            self.raster.blurp |= i == 0;
            let row = self.sprite_row(tile, attr, n as u32 - u32::from(y), vofs) as u16;
            #[cfg(feature = "profile")]
            add(Counter::SpriteRows, 1);
            let (lo, hi) = (cart.ppu_read_sprite(row), cart.ppu_read_sprite(row + 8));
            if self.raster.numsprites < 8 {
                cart.observe_ppu(0x2000);
                cart.observe_ppu(row);
                self.raster.sprbuf[self.raster.numsprites] = (lo, hi, attr, x);
                self.raster.numsprites += 1;
            } else {
                self.extra_sprites.push((lo, hi, attr, x));
            }
        }
        if self.raster.numsprites < 8 {
            cart.observe_ppu(0x2000);
            cart.observe_ppu(vofs as u16);
        }
    }

    /// CHR address of a sprite's pattern row `t` (0..16).
    fn sprite_row(&self, tile: u8, attr: u8, t: u32, vofs: u32) -> u32 {
        let tile = tile as u32;
        let mut vadr = if self.ctrl & 0x20 != 0 {
            ((tile & 1) << 12) + ((tile & 0xfe) << 4)
        } else {
            (tile << 4) + vofs
        };
        if attr & 0x80 != 0 {
            vadr += 7 + ((self.ctrl as u32 & 0x20) >> 1);
            vadr -= t + (t & 8);
        } else {
            vadr += t + (t & 8);
        }
        vadr
    }

    /// Build the next line's sprite pixel buffer from the fetched sprites (sprite 0 on top).
    /// With rendering off at dot 256 no new sprites are fetched. If it is back on
    /// here, the old ones appear again, less the last one each time.
    fn build_sprite_line(&mut self) {
        self.raster.spork = false;
        if self.raster.numsprites == 0 {
            return;
        }
        self.raster.sprline = [NO_SPRITE; 256];
        // Later OAM entries are always behind the hardware sprites and
        // cannot contribute to sprite-zero hits.
        for i in (0..self.extra_sprites.len()).rev() {
            let (lo, hi, attr, x) = self.extra_sprites[i];
            self.draw_sprite_pixels(lo, hi, attr, x);
        }
        for n in (0..self.raster.numsprites).rev() {
            let (ca0, ca1, attr, x) = self.raster.sprbuf[n];
            let opaque = ca0 | ca1;
            if opaque == 0 {
                continue;
            }
            if n == 0 && self.raster.blurp && self.status & 0x40 == 0 {
                self.raster.sphitx = x as u32;
                self.raster.sphitdata = if attr & 0x40 != 0 {
                    opaque.reverse_bits()
                } else {
                    opaque
                };
            }
            self.draw_sprite_pixels(ca0, ca1, attr, x);
        }
        self.raster.blurp = false;
        self.raster.spork = true;
        self.raster.numsprites -= 1;
    }

    fn draw_sprite_pixels(&mut self, ca0: u8, ca1: u8, attr: u8, x: u8) {
        let base = 0x10 + ((attr & 3) << 2) as usize;
        let flag = if attr & 0x20 != 0 { BEHIND } else { 0 };
        for i in 0..8 {
            let bit = if attr & 0x40 != 0 { i } else { 7 - i };
            let pattern = ((ca0 >> bit) & 1) | (((ca1 >> bit) & 1) << 1);
            if pattern != 0 {
                let px = x as usize + i;
                if px < 256 {
                    self.raster.sprline[px] = self.pal[base + pattern as usize] | flag;
                }
            }
        }
    }

    // ----- registers ------------------------------------------------------

    /// Value of a repeated status read that cannot change any latch or
    /// advance the raster before the next scheduled event.
    pub(crate) fn stable_status(&self, cart: &Cartridge) -> Option<u8> {
        (self.vtoggle == 0
            && self.status & 0x80 == 0
            && self.gen_latch & 0xe0 == self.status
            && self.raster.sphitx == NO_HIT
            && !cart.watches_line())
        .then_some(self.gen_latch)
    }

    /// Read a PPU register (`addr` is $2000-$2007 mirrored) at frame dot `dots`.
    pub fn read(&mut self, addr: u16, dots: u32, cart: &mut Cartridge) -> u8 {
        let r = addr & 7;
        if r == 7 || self.raster.sphitx != NO_HIT || cart.watches_line() {
            self.line_update(dots, cart);
        }
        match r {
            2 => {
                let ret = self.status | (self.gen_latch & 0x1f);
                self.vtoggle = 0;
                self.status &= 0x7f;
                self.gen_latch = ret;
                ret
            }
            7 => self.read_data(dots, cart),
            _ => self.gen_latch,
        }
    }

    fn read_data(&mut self, dots: u32, cart: &mut Cartridge) -> u8 {
        let tmp = self.refresh_addr & 0x3fff;
        cart.observe_ppu(tmp);
        let ret = if tmp >= 0x3f00 {
            self.vram_buffer = self.vram_read((tmp - 0x1000) & 0x3fff, cart);
            self.read_palette(tmp)
        } else {
            let r = self.vram_buffer;
            self.gen_latch = r;
            self.vram_buffer = self.vram_read(tmp, cart);
            r
        };
        if self.rendering() && self.scanline_at(dots) < LINES as i32 {
            self.fixit1();
        } else if self.ctrl & 4 != 0 {
            self.refresh_addr = self.refresh_addr.wrapping_add(32);
        } else {
            self.refresh_addr = self.refresh_addr.wrapping_add(1);
        }
        cart.observe_ppu(self.refresh_addr & 0x3fff);
        ret
    }

    fn read_palette(&self, tmp: u16) -> u8 {
        let mut r = if tmp & 3 == 0 {
            if tmp & 0xc == 0 {
                self.pal[0]
            } else {
                self.upal[((tmp & 0xc) >> 2) as usize - 1]
            }
        } else {
            self.pal[(tmp & 0x1f) as usize]
        };
        if self.mask & 1 != 0 {
            r &= 0x30;
        }
        r
    }

    fn vram_read(&self, addr: u16, cart: &Cartridge) -> u8 {
        if addr < 0x2000 {
            cart.ppu_read(addr)
        } else if addr < 0x3f00 {
            cart.read_nt(addr, &self.vram)
        } else {
            self.read_palette(addr)
        }
    }

    /// Write a PPU register (`addr` is $2000-$2007 mirrored) at frame dot `dots`.
    pub fn write(&mut self, addr: u16, v: u8, dots: u32, cart: &mut Cartridge) {
        self.gen_latch = v;
        match addr & 7 {
            0 => {
                self.line_update(dots, cart);
                if self.ctrl & 0x80 == 0 && v & 0x80 != 0 && self.status & 0x80 != 0 {
                    self.nmi_delayed = true;
                }
                self.ctrl = v;
                self.temp_addr &= 0xf3ff;
                self.temp_addr |= ((v & 3) as u16) << 10;
            }
            1 => {
                self.line_update(dots, cart);
                self.mask = v;
            }
            3 => {
                self.oam_addr = v;
                self.oam_layout = v & 7;
            }
            4 => self.write_oam(v),
            5 => {
                self.line_update(dots, cart);
                self.write_scroll(v);
            }
            6 => {
                self.line_update(dots, cart);
                self.write_addr(v);
                if self.vtoggle == 0 {
                    cart.observe_ppu(self.refresh_addr);
                }
            }
            7 => {
                self.settle_line_start(cart);
                let tmp = self.refresh_addr & 0x3fff;
                self.write_vram(tmp, v, cart);
                if self.ctrl & 4 != 0 {
                    self.refresh_addr = self.refresh_addr.wrapping_add(32);
                } else {
                    self.refresh_addr = self.refresh_addr.wrapping_add(1);
                }
                cart.observe_ppu(self.refresh_addr & 0x3fff);
            }
            _ => {}
        }
    }

    /// Internal RAM has no read side effects, and no PPU event intervenes
    /// during DMA. A full page wraps both OAM counters to their initial values.
    pub(crate) fn transfer_oam(&mut self, bytes: &[u8; 256]) {
        self.gen_latch = bytes[255];
        if self.oam_addr == 0 && self.oam_layout == 0 {
            self.sprite_rows = None;
            self.oam = *bytes;
        } else {
            for &byte in bytes {
                self.write_oam(byte);
            }
        }
    }

    /// Single `$2004` write.
    pub fn write_oam(&mut self, v: u8) {
        self.sprite_rows = None;
        if self.oam_layout >= 8 {
            if self.oam_addr >= 8 {
                self.oam[self.oam_addr as usize] = v;
            }
        } else {
            self.oam[self.oam_layout as usize] = v;
        }
        self.oam_addr = self.oam_addr.wrapping_add(1);
        self.oam_layout = self.oam_layout.wrapping_add(1);
    }

    fn write_scroll(&mut self, v: u8) {
        if self.vtoggle == 0 {
            self.temp_addr &= 0xffe0;
            self.temp_addr |= (v >> 3) as u16;
            self.x_offset = v & 7;
        } else {
            self.temp_addr &= 0x8c1f;
            self.temp_addr |= ((v & !7) as u16) << 2;
            self.temp_addr |= ((v & 7) as u16) << 12;
        }
        self.vtoggle ^= 1;
    }

    fn write_addr(&mut self, v: u8) {
        if self.vtoggle == 0 {
            self.temp_addr &= 0x00ff;
            self.temp_addr |= ((v & 0x3f) as u16) << 8;
        } else {
            self.temp_addr &= 0xff00;
            self.temp_addr |= v as u16;
            self.refresh_addr = self.temp_addr;
        }
        self.vtoggle ^= 1;
    }

    fn write_vram(&mut self, tmp: u16, v: u8, cart: &mut Cartridge) {
        if tmp < 0x2000 {
            cart.ppu_write(tmp, v);
        } else if tmp < 0x3f00 {
            cart.write_nt(tmp, v, &mut self.vram);
        } else if tmp & 3 == 0 {
            let val = v & 0x3f;
            if tmp & 0xc == 0 {
                self.pal[0] = val;
                self.pal[4] = val;
                self.pal[8] = val;
                self.pal[0xc] = val;
            } else {
                self.upal[((tmp & 0xc) >> 2) as usize - 1] = val;
            }
        } else {
            self.pal[(tmp & 0x1f) as usize] = v & 0x3f;
        }
    }
}

// One 0xff byte per set bit, leftmost pixel in the least significant byte.
static PLANE: [u64; 256] = {
    let mut masks = [0; 256];
    let mut i = 1;
    while i < 256 {
        masks[i] = (masks[i >> 1] >> 8) | (((i & 1) as u64 * 255) << 56);
        i += 1;
    }
    masks
};

fn background_palettes(pal: &[u8; 32]) -> [[u64; 4]; 4] {
    std::array::from_fn(|i| {
        let mut colors = pal.as_chunks::<4>().0[i];
        colors[0] |= BEHIND;
        colors.map(|c| u64::from_le_bytes([c; 8]))
    })
}

/// Two planar bytes select one of four colors independently in each byte lane.
#[inline]
fn tile_pixels(palettes: &[[u64; 4]; 4], attr: u8, lo: u32, hi: u32) -> u64 {
    let [a, b, c, d] = palettes[usize::from(attr & 3)];
    let l = PLANE[(lo & 255) as usize];
    let h = PLANE[(hi & 255) as usize];
    let low = (a & !l) | (b & l);
    let high = (c & !l) | (d & l);
    (low & !h) | (high & h)
}

// Two adjacent unemphasized pixels per load and store.
static PAIRS: [[u32; 2]; 4096] = {
    let mut pairs = [[0; 2]; 4096];
    let mut i = 0;
    while i < 4096 {
        pairs[i] = [PALETTE[i & 63], PALETTE[i >> 6]];
        i += 1;
    }
    pairs
};

// Precompute the eight emphasis palettes, including identity at index 0.
static COLORS: [[u32; 64]; 8] = {
    let mut colors = [PALETTE; 8];
    let mut e = 1;
    while e < 8 {
        let mut i = 0;
        while i < 64 {
            colors[e][i] = emph(PALETTE[i], e);
            i += 1;
        }
        e += 1;
    }
    colors
};

impl Palette {
    // Leave the precomputed pair lookup available to the reference path.
    fn colors(&self) -> Option<Box<[[u32; 64]; 8]>> {
        match self {
            Self::Reference => None,
            Self::Custom(base) => Some(Box::new(std::array::from_fn(|e| {
                base.map(|rgb| emph(rgb, e))
            }))),
            Self::Vivid => Some(Box::new(COLORS.map(|row| row.map(|c| saturate(c, 5))))),
            Self::Soft => Some(Box::new(COLORS.map(|row| row.map(|c| saturate(c, 3))))),
            Self::Grayscale => Some(Box::new(COLORS.map(|row| row.map(|c| saturate(c, 0))))),
        }
    }
}

// Scale chroma in quarters around the luma of each emphasized color.
fn saturate(rgb: u32, quarters: i32) -> u32 {
    let [_, r, g, b] = rgb.to_be_bytes().map(i32::from);
    let luma = (77 * r + 150 * g + 29 * b + 128) >> 8;
    let channel = |c: i32| (luma + (c - luma) * quarters / 4).clamp(0, 255) as u8;
    u32::from_be_bytes([0, channel(r), channel(g), channel(b)])
}

const fn emph(rgb: u32, e: usize) -> u32 {
    let mut out = 0u32;
    let mut c = 0;
    while c < 3 {
        let (m, s) = EMPHASIS[e * 3 + c];
        let v = (rgb >> (16 - 8 * c)) & 255;
        let scaled = (v * m) >> s;
        out |= (if scaled > 255 { 255 } else { scaled }) << (16 - 8 * c);
        c += 1;
    }
    out
}

#[cfg(test)]
mod differential;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Cartridge;
    use crate::rom::parse;

    /// NROM with CHR RAM, so the tests define their own pattern tables.
    pub(super) fn cart() -> Cartridge {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 1;
        v.resize(16 + 16 * 1024, 0);
        let mut cart = Cartridge::new(&parse(&v).unwrap()).unwrap();
        // Blank both pattern tables: tests only fill the tiles they draw.
        for a in 0..0x2000u32 {
            cart.ppu_write(a as u16, 0);
        }
        cart
    }

    /// Make every pixel of tile `t` in pattern table `table` colour `pattern`.
    fn fill_tile(cart: &mut Cartridge, table: u16, t: u16, pattern: u8) {
        let lo = (pattern & 1) * 0xff;
        let hi = (pattern >> 1) * 0xff;
        let base = table * 0x1000 + t * 16;
        for row in 0..8 {
            cart.ppu_write(base + row, lo);
            cart.ppu_write(base + 8 + row, hi);
        }
    }

    /// PPU past its warm-up, at dot 0 of an even frame, with the backdrop and
    /// colour 1 of every palette set to distinct entries.
    fn ready() -> (Ppu, Cartridge) {
        let mut ppu = Ppu::power();
        let mut cart = cart();
        ppu.advance(FRAME_DOTS, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        ppu.pal[0] = 0x0f;
        ppu.pal[1] = 0x16;
        ppu.pal[2] = 0x2a;
        ppu.pal[3] = 0x2a;
        ppu.pal[0x11] = 0x20;
        (ppu, cart)
    }

    fn row(ppu: &Ppu, y: usize) -> &[u32] {
        &ppu.frame[y * WIDTH..y * WIDTH + WIDTH]
    }

    #[test]
    fn a_palette_write_leaves_what_the_line_start_drew() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        ppu.pal[5] = 0x16;
        for table in ppu.vram.chunks_mut(0x400) {
            table[..0x3c0].fill(1);
            table[0x3c0..].fill(0x55);
        }
        ppu.write(1, 0x0a, 0, &mut cart);
        let start = ppu.line_dot(100, ARM_DOT);
        ppu.advance(start - 1, &mut cart);
        // One step runs 32 dots into the line: four tiles, two of them offscreen.
        ppu.advance(start + 32, &mut cart);
        ppu.refresh_addr = 0x3f05 - 4;
        ppu.write(7, 0x2a, start + 32, &mut cart);
        assert_eq!(ppu.pal[5], 0x2a);
        ppu.advance(FRAME_DOTS, &mut cart);
        let line = row(&ppu, 101 - CROP);
        assert!(line[..16].iter().all(|&c| c == COLORS[0][0x16]));
        assert!(line[16..].iter().all(|&c| c == COLORS[0][0x2a]));
    }

    #[test]
    fn reset_clears_the_read_buffer_and_keeps_the_last_emphasis_on_screen() {
        let (mut ppu, mut cart) = ready();
        ppu.write(1, 0xe0, 0, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        ppu.vram_buffer = 9;
        ppu.reset();
        assert_eq!(ppu.read(7, 0, &mut cart), 0);
        ppu.advance(FRAME_DOTS, &mut cart);
        assert!(row(&ppu, 100).iter().all(|&c| c == COLORS[7][0]));
    }

    #[test]
    fn mmc5_extended_attributes_select_chr_and_palette_per_tile() {
        let mut image = vec![0; 16 + 0x8000 + 0x80000];
        image[..7].copy_from_slice(&[b'N', b'E', b'S', 26, 2, 64, 0x50]);
        // Two adjacent copies of tile 0 use different 4 KiB CHR pages.
        image[16 + 0x8000 + 0x42000] = 0xff;
        image[16 + 0x8000 + 0x43000 + 8] = 0xff;
        let mut cart = Cartridge::new(&parse(&image).unwrap()).unwrap();
        cart.cpu_write(0x5105, 0, 0);
        cart.cpu_write(0x5104, 1, 1);
        cart.cpu_write(0x5130, 1, 2);
        cart.cpu_write(0x5c00, 0x42, 3);
        cart.cpu_write(0x5c01, 0x83, 4);
        let mut ppu = Ppu::power();
        ppu.vram.fill(0);
        ppu.ctrl = 0x10;
        ppu.mask = 0x0a;
        ppu.pal[5] = 0x16;
        ppu.pal[10] = 0x2a;
        ppu.render_tiles(0, 4, &mut cart);
        assert_eq!(ppu.raster.bg[..8], [0x16; 8]);
        assert_eq!(ppu.raster.bg[8..16], [0x2a; 8]);
        assert!(!cart.cacheable_nametables());
        cart.cpu_write(0x5104, 0, 5);
        assert!(cart.cacheable_nametables());
    }

    #[test]
    fn background_pattern_table_comes_from_control_bit_4() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        fill_tile(&mut cart, 1, 1, 2);
        ppu.vram[..0x3c0].fill(1);
        ppu.write(0x2001, 0x0e, 0, &mut cart);

        ppu.write(0x2000, 0x00, 0, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        assert!(ppu.frame.iter().all(|&c| c == PALETTE[0x16]));

        ppu.write(0x2000, 0x10, 0, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        assert!(ppu.frame.iter().all(|&c| c == PALETTE[0x2a]));
    }

    #[test]
    fn sprites_draw_only_under_mask_bit_4() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 2, 1);
        // Sprite 0 covers scanlines 0x11..=0x18 (frame rows 9..=16) at x 0x20.
        ppu.oam[..4].copy_from_slice(&[0x10, 2, 0, 0x20]);
        for (mask, shown) in [(0x08u8, false), (0x10, true), (0x18, true), (0x00, false)] {
            ppu.write(0x2001, mask, 0, &mut cart);
            ppu.advance(FRAME_DOTS, &mut cart);
            assert_eq!(
                row(&ppu, 10)[0x20] == PALETTE[0x20],
                shown,
                "mask {mask:#04x}"
            );
            assert_eq!(
                row(&ppu, 10)[0x1f],
                PALETTE[0x0f],
                "no tile 2 in the background"
            );
        }
    }

    #[test]
    fn enabling_nmi_during_vblank_requests_a_delayed_nmi() {
        let (mut ppu, mut cart) = ready();
        ppu.advance(VB_SET, &mut cart);
        ppu.write(0x2000, 0x80, VB_SET + 1, &mut cart);
        assert!(ppu.nmi_delayed);
        assert!(!ppu.nmi_edge, "not the vblank-start edge");
        // Enabling it with no vblank flag pending requests nothing.
        let (mut ppu, mut cart) = ready();
        ppu.write(0x2000, 0x80, 10, &mut cart);
        assert!(!ppu.nmi_delayed && !ppu.nmi_edge);
    }

    #[test]
    fn vblank_flag_and_nmi_fire_at_their_dots() {
        let (mut ppu, mut cart) = ready();
        ppu.write(0x2000, 0x80, 0, &mut cart);
        ppu.advance(VB_SET - 1, &mut cart);
        assert_eq!(ppu.status & 0x80, 0);
        ppu.advance(VB_SET, &mut cart);
        assert_ne!(ppu.status & 0x80, 0);
        assert!(!ppu.nmi_edge);
        ppu.advance(NMI_DOT - 1, &mut cart);
        assert!(!ppu.nmi_edge);
        ppu.advance(NMI_DOT, &mut cart);
        assert!(ppu.nmi_edge);
        ppu.advance(VB_CLEAR - 1, &mut cart);
        assert_ne!(ppu.status & 0x80, 0);
        ppu.advance(VB_CLEAR, &mut cart);
        assert_eq!(ppu.status & 0x80, 0);
    }

    #[test]
    fn odd_frames_after_a_drawn_one_skip_a_dot() {
        let (mut ppu, mut cart) = ready();
        ppu.write(0x2001, 0x18, 0, &mut cart);
        assert!(!ppu.advance(FRAME_DOTS - 1, &mut cart));
        assert!(ppu.advance(FRAME_DOTS, &mut cart));
        assert_eq!(ppu.kook, 1);
        assert!(ppu.advance(FRAME_DOTS - 1, &mut cart));
        assert_eq!(ppu.kook, 0);
        assert!(!ppu.advance(FRAME_DOTS - 1, &mut cart));
        assert!(ppu.advance(FRAME_DOTS, &mut cart));
    }

    #[test]
    fn mid_line_address_write_redirects_the_remaining_fetches() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        fill_tile(&mut cart, 0, 0x20, 3);
        ppu.vram[..0x3c0].fill(1);
        ppu.vram[0x10..0x20].fill(0x20); // row 0, coarse x 16..=31
        ppu.write(0x2000, 0x00, 0, &mut cart);
        ppu.write(0x2001, 0x0e, 0, &mut cart);
        let d = ppu.line_dot(10, 96);
        ppu.advance(d, &mut cart);
        ppu.write(0x2006, 0x20, d, &mut cart);
        ppu.write(0x2006, 0x10, d, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        // Tiles 0..=13 were fetched before the write (pixels 0..=111); the
        // rest start at $2010: sixteen tiles of tile $20, then the coarse-X
        // wrap brings row 0's tile 1 back for the last two.
        assert!(row(&ppu, 2)[..112].iter().all(|&c| c == PALETTE[0x16]));
        assert!(row(&ppu, 2)[112..240].iter().all(|&c| c == PALETTE[0x2a]));
        assert!(row(&ppu, 2)[240..].iter().all(|&c| c == PALETTE[0x16]));
        // The line above was already drawn; the line below starts from coarse
        // X 16, which the write left in the address.
        assert!(row(&ppu, 1).iter().all(|&c| c == PALETTE[0x16]));
        assert!(row(&ppu, 3)[..128].iter().all(|&c| c == PALETTE[0x2a]));
        assert!(row(&ppu, 3)[128..].iter().all(|&c| c == PALETTE[0x16]));
    }

    #[test]
    fn vblank_accesses_do_not_touch_the_pending_tile_data() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        fill_tile(&mut cart, 0, 2, 2);
        ppu.vram[..0x3c0].fill(1);
        ppu.vram[0x400..0x7c0].fill(1);
        // The two tiles fetched past the right edge of scanline 239 (row 29,
        // wrapped into the next nametable) are what a later partial render starts from.
        ppu.vram[0x3a0..0x3a2].fill(2);
        ppu.vram[0x7a0..0x7a2].fill(2);
        ppu.write(0x2001, 0x0e, 0, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        // The background goes off for the vblank and the start of the next frame.
        ppu.write(0x2001, 0x00, 100, &mut cart);
        let on = ppu.line_dot(10, 96);
        ppu.advance(on, &mut cart);
        ppu.write(0x2001, 0x0e, on, &mut cart);
        let later = ppu.line_dot(10, 150);
        ppu.advance(later, &mut cart);
        ppu.write(0x2000, 0x00, later, &mut cart);
        ppu.advance(FRAME_DOTS, &mut cart);
        // The first access drew 14 tiles of backdrop while the background was
        // off (x 0..=111). Tiles 12 and 13 (x 112..=127) emit the data loaded by
        // scanline 239's last fetches, tile 2; the rest is fetched fresh from
        // the address the line ended at, the next nametable's row 0: tile 1.
        assert!(row(&ppu, 2)[96..112].iter().all(|&c| c == PALETTE[0x0f]));
        assert!(row(&ppu, 2)[112..128].iter().all(|&c| c == PALETTE[0x2a]));
        assert!(row(&ppu, 2)[128..150].iter().all(|&c| c == PALETTE[0x16]));
    }

    #[test]
    fn line_end_advances_the_scroll_even_when_nothing_is_left_to_draw() {
        let (mut ppu, mut cart) = ready();
        // Tile 1: rows 0..=6 colour 1, row 7 colour 2, so a missing fine-Y step shows.
        for row in 0..7 {
            cart.ppu_write(0x10 + row, 0xff);
            cart.ppu_write(0x18 + row, 0x00);
        }
        cart.ppu_write(0x17, 0x00);
        cart.ppu_write(0x1f, 0xff);
        fill_tile(&mut cart, 0, 2, 1);
        ppu.vram[..0x3c0].fill(1);
        // Sprite 0 sits at x 248 on scanline 10: a $2002 read near the line's end
        // catches the line up with a tile of hit lookahead, which reaches the end.
        ppu.oam[..4].copy_from_slice(&[0x09, 2, 0, 0xf8]);
        ppu.write(0x2000, 0x00, 0, &mut cart);
        ppu.write(0x2005, 0x00, 0, &mut cart);
        ppu.write(0x2005, 0x04, 0, &mut cart);
        ppu.write(0x2001, 0x1a, 0, &mut cart);
        // The CPU steps onto a sprite 0 line at its start.
        ppu.advance(ppu.line_dot(9, ARM_DOT), &mut cart);
        let d = ppu.line_dot(10, 251);
        ppu.advance(d, &mut cart);
        assert_eq!(ppu.tiles_drawn(), 0, "nothing drawn before the read");
        ppu.read(0x2002, d, &mut cart);
        assert_eq!(ppu.tiles_drawn(), 34, "the read drew the rest of the line");
        ppu.advance(FRAME_DOTS, &mut cart);
        // Scanline 10 shows row 6 of the tile and scanline 11 row 7: the line
        // end still advanced the fine-Y scroll although it had nothing left to draw.
        assert!(row(&ppu, 2)[..248].iter().all(|&c| c == PALETTE[0x16]));
        assert!(row(&ppu, 3)[..248].iter().all(|&c| c == PALETTE[0x2a]));
    }

    #[test]
    fn sprite_zero_hit_sets_once_the_overlap_pixels_are_drawn() {
        let run = |bg_pattern: u8, sprite_x: u8| {
            let (mut ppu, mut cart) = ready();
            fill_tile(&mut cart, 0, 1, bg_pattern);
            fill_tile(&mut cart, 0, 2, 1);
            ppu.vram[..0x3c0].fill(1);
            ppu.oam[..4].copy_from_slice(&[0x0f, 2, 0, sprite_x]);
            ppu.write(0x2001, 0x18, 0, &mut cart);
            let mut hits = Vec::new();
            for off in [31, 32, 33, 34] {
                let d = ppu.line_dot(16, off);
                ppu.advance(d, &mut cart);
                hits.push(ppu.read(0x2002, d, &mut cart) & 0x40 != 0);
            }
            hits
        };
        // Sprite 0 sits at x 0x20 on scanline 0x10. A $2002 read draws the line
        // up to the access plus the sprite-hit lookahead of one tile, so tile
        // 4 (x 0x20) is already emitted by offset 33, where the pixel also lies
        // within the 16-pixel window; offset 32 is just short of both.
        assert_eq!(run(1, 0x20), [false, false, true, true]);
        // A transparent background pixel, or x 255, never hits.
        assert_eq!(run(0, 0x20), [false, false, false, false]);
        assert_eq!(run(1, 0xff), [false, false, false, false]);
    }

    /// Background of colour 1 with sprite 0 on scanline 16 at `x`, showing only
    /// the pixels set in `row`.
    fn sprite_zero(x: u8, row: u8) -> (Ppu, Cartridge) {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        for y in 0..8 {
            cart.ppu_write(0x20 + y, row);
        }
        ppu.vram[..0x3c0].fill(1);
        ppu.oam[..4].copy_from_slice(&[0x0f, 2, 0, x]);
        ppu.write(0x2001, 0x1e, 0, &mut cart);
        (ppu, cart)
    }

    #[test]
    fn sprite_zero_hits_at_the_line_end_after_a_poll_drew_the_last_tile() {
        let (mut ppu, mut cart) = sprite_zero(248, 0x02);
        ppu.advance(ppu.line_dot(15, ARM_DOT), &mut cart);
        let d = ppu.line_dot(16, 249);
        ppu.advance(d, &mut cart);
        assert_eq!(ppu.read(0x2002, d, &mut cart) & 0x40, 0);
        assert_eq!(ppu.tiles_drawn(), 34, "the poll fetched the whole line");
        let end = ppu.line_dot(16, RENDER_DOT);
        ppu.advance(end, &mut cart);
        assert_eq!(ppu.read(0x2002, end, &mut cart) & 0x40, 0x40);
    }

    #[test]
    fn a_step_past_the_line_start_can_delay_the_sprite_zero_hit() {
        // Only x 6 and 7 are opaque, and the poll 29 dots in has passed them.
        let run = |overrun: u32| {
            let (mut ppu, mut cart) = sprite_zero(0, 0x03);
            let start = ppu.line_dot(15, ARM_DOT);
            ppu.advance(start + overrun, &mut cart);
            [29, 50].map(|dot| {
                ppu.advance(start + dot, &mut cart);
                ppu.read(0x2002, start + dot, &mut cart) & 0x40 != 0
            })
        };
        assert_eq!(run(16), [true, true]);
        assert_eq!(
            run(17),
            [false, true],
            "the line start already drew the tile, so no check until the next"
        );
    }

    #[test]
    fn sprites_repeat_less_the_last_when_the_next_fetch_is_blanked() {
        let run = |blanked: usize| {
            let (mut ppu, mut cart) = ready();
            fill_tile(&mut cart, 0, 2, 1);
            ppu.oam[..8].copy_from_slice(&[0x08, 2, 0, 0x20, 0x08, 2, 0, 0x40]);
            ppu.write(0x2001, 0x1e, 0, &mut cart);
            // Rendering is off across dot 256, when sprites are fetched.
            for n in 15..15 + blanked {
                for (dot, mask) in [(200, 0x00), (300, 0x1e)] {
                    let d = ppu.line_dot(n, dot);
                    ppu.advance(d, &mut cart);
                    ppu.write(0x2001, mask, d, &mut cart);
                }
            }
            ppu.advance(FRAME_DOTS, &mut cart);
            let line = row(&ppu, 15 + blanked - 8);
            [0x20, 0x40].map(|x| line[x] == PALETTE[0x20])
        };
        assert_eq!(run(0), [true, true], "row 6 of both sprites");
        assert_eq!(run(1), [true, false], "the first build used up one slot");
        assert_eq!(run(2), [false, false], "none left");
    }

    #[test]
    fn leftmost_pixels_follow_the_mask_clip_bits() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        fill_tile(&mut cart, 0, 2, 1);
        ppu.vram[..0x3c0].fill(1);
        ppu.oam[..4].copy_from_slice(&[0x10, 2, 0, 0x04]); // covers x 4..=11
        // Bit 1 shows the background's leftmost 8 pixels, bit 2 the sprites'.
        for (mask, bg_shown, sprite_shown) in [
            (0x08u8, false, false),
            (0x18, false, false),
            (0x1a, true, false),
            (0x1c, false, true),
            (0x1e, true, true),
        ] {
            ppu.write(0x2001, mask, 0, &mut cart);
            ppu.advance(FRAME_DOTS, &mut cart);
            assert_eq!(
                row(&ppu, 10)[4] == PALETTE[0x20],
                sprite_shown,
                "mask {mask:#04x}"
            );
            assert_eq!(
                row(&ppu, 20)[0] == PALETTE[0x16],
                bg_shown,
                "mask {mask:#04x}"
            );
            let sprites_on = mask & 0x10 != 0;
            let bg_on = mask & 0x08 != 0;
            assert_eq!(
                row(&ppu, 10)[8] == PALETTE[0x20],
                sprites_on,
                "beyond the clip"
            );
            assert_eq!(row(&ppu, 20)[8] == PALETTE[0x16], bg_on, "beyond the clip");
        }
    }

    #[test]
    fn data_access_mid_line_sees_the_address_fetched_up_to() {
        let (mut ppu, mut cart) = ready();
        fill_tile(&mut cart, 0, 1, 1);
        ppu.vram[..0x3c0].fill(1);
        ppu.vram[0x2e] = 0x5a;
        ppu.write(0x2001, 0x0e, 0, &mut cart);
        let d = ppu.line_dot(10, 96);
        ppu.advance(d, &mut cart);
        // Scanline 10 starts at $2020 (fine Y 2, coarse Y 1); the access draws
        // the line up to itself, 14 tiles, leaving the address at $202E. The
        // read returns the buffer, the next read the byte under $202E; each
        // increments fine Y instead of the address during rendering.
        assert_eq!(ppu.read(0x2007, d, &mut cart), 0x00);
        assert_eq!(ppu.read(0x2007, d, &mut cart), 0x5a);
        assert_eq!(ppu.refresh_addr, 0x402e);
    }

    #[test]
    fn data_access_increments_by_the_control_mode_and_buffers_reads() {
        let (mut ppu, mut cart) = ready();
        ppu.write(0x2006, 0x20, 0, &mut cart);
        ppu.write(0x2006, 0x00, 0, &mut cart);
        ppu.write(0x2007, 0x11, 0, &mut cart);
        ppu.write(0x2007, 0x22, 0, &mut cart);
        assert_eq!((ppu.vram[0], ppu.vram[1]), (0x11, 0x22));

        ppu.write(0x2000, 0x04, 0, &mut cart);
        ppu.write(0x2006, 0x20, 0, &mut cart);
        ppu.write(0x2006, 0x00, 0, &mut cart);
        ppu.write(0x2007, 0x33, 0, &mut cart);
        ppu.write(0x2007, 0x44, 0, &mut cart);
        assert_eq!((ppu.vram[0], ppu.vram[32]), (0x33, 0x44));

        ppu.write(0x2006, 0x20, 0, &mut cart);
        ppu.write(0x2006, 0x00, 0, &mut cart);
        // Writes do not fill the read buffer; each read returns the previous
        // address's byte, loaded by the read before it (still stepping by 32).
        assert_eq!(ppu.read(0x2007, 0, &mut cart), 0x00);
        assert_eq!(ppu.read(0x2007, 0, &mut cart), 0x33);
        assert_eq!(ppu.read(0x2007, 0, &mut cart), 0x44);
    }
}
