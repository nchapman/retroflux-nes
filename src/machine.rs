//! The NES machine: one clock driving the CPU, PPU and APU over a shared bus.
//!
//! The CPU offers one bus operation at a time; the PPU and APU advance to the
//! CPU timestamp at each instruction boundary, and register accesses carry the
//! current timestamp so the progressive raster can draw up to the right pixel.
//! The frame boundary is at vblank, matching the reference, and the APU emits
//! the actual 48 kHz sample count for the frame.

use crate::apu::Apu;
use crate::board::Cartridge;
use crate::cpu::{Bus, Cpu};
use crate::ppu::Ppu;
#[cfg(feature = "profile")]
use crate::profile::{Counter, add};
use crate::ram::{Chip, Ram, SIZE};
use crate::rom::{self, Mirroring, Rom};
use retroflux_sdk::{
    Button, Joypad, MemoryDescriptor, MemoryFlags, MemoryLayout, MemorySource, StereoSample,
};
#[cfg(feature = "watch")]
use retroflux_trace::watch::Watch;

pub use crate::ppu::{HEIGHT, WIDTH};
use crate::snapshot::{Pack, Reader, SnapshotError, Writer, snapshot_record};

/// NTSC frame rate measured on the pinned core.
pub const FPS: f64 = 1_008_307_711.0 / 16_777_215.0;
/// Audio sample rate.
pub const SAMPLE_RATE: usize = 48_000;
/// Dots in a full frame (one less on odd frames).
const FRAME_DOTS: u64 = 89_342;

/// Snapshot header: the magic, a format version, the mode and the content identity.
const SNAPSHOT_MAGIC: [u8; 6] = *b"RFXNES";
const SNAPSHOT_MODE_NTSC: u8 = 1;
const SNAPSHOT_MODE_NTSC_BANDLIMITED: u8 = 2;
const SNAPSHOT_HEADER: usize = 17;

/// FNV-1a over the ROM images and the header facts that shape the machine, so
/// a snapshot is only restored into the content it was made from.
fn content_identity(rom: &Rom) -> u64 {
    const BASIS: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = BASIS;
    let mut fold = |bytes: &[u8]| {
        for &b in bytes {
            hash = (hash ^ u64::from(b)).wrapping_mul(PRIME);
        }
    };
    fold(&rom.mapper.to_le_bytes());
    fold(&[rom.submapper, u8::from(rom.battery), u8::from(rom.nes2)]);
    fold(&[match rom.mirroring {
        Mirroring::Horizontal => 0,
        Mirroring::Vertical => 1,
        Mirroring::FourScreen => 2,
        Mirroring::SingleScreen0 => 3,
        Mirroring::SingleScreen1 => 4,
    }]);
    for size in [rom.prg_ram, rom.prg_ram_save, rom.chr_ram] {
        fold(&(size as u64).to_le_bytes());
    }
    // v1 concatenates the two ROMs. With CHR ROM present there is only
    // one power-of-two split with PRG >= CHR. Preserve that identity and
    // disambiguate smaller PRG images. CHR RAM has a different record size.
    // Sunsoft-4 also accepts a non-power-of-two ninth PRG bank.
    if rom.chr.len() > rom.prg.len() || !rom.prg.len().is_power_of_two() {
        fold(&(rom.prg.len() as u64).to_le_bytes());
    }
    if let Some(trainer) = &rom.trainer {
        fold(trainer.as_slice());
    }
    fold(&rom.prg);
    fold(&rom.chr);
    hash
}

/// Both controller ports behind `$4016`/`$4017`, sharing one strobe.
///
/// The reference does not latch a shifting register: each read indexes the live
/// pad byte by a per-port counter that only a strobe falling edge restarts, so a
/// pad sampled after the strobe write is still seen by the following reads.
#[derive(Clone, Debug, Default)]
struct Ports {
    /// Last value written to `$4016` bit 0.
    strobe: bool,
    /// Reads since the strobe's last falling edge, per port (wrapping like the
    /// reference's `uint8_t` counters).
    readbit: [u8; 2],
    /// A Four Score sits between the pads and the console. Fixed by the ROM.
    four_score: bool,
}

snapshot_record!(Ports { strobe, readbit } skip { four_score });

impl Ports {
    /// Handle a `$4016` write: a 1→0 strobe edge restarts both ports' counters.
    fn write(&mut self, value: u8) {
        let on = value & 1 != 0;
        if self.strobe && !on {
            self.readbit = [0; 2];
        }
        self.strobe = on;
    }

    /// Read one controller bit from `port`: the live pad's bits 0-7 in serial
    /// order, then 1s, with the open-bus top bits. A Four Score follows the pad
    /// with player 3 or 4 (not connected here), then its signature: a single 1
    /// at read 19 on `$4016` and read 18 on `$4017`.
    fn read(&mut self, port: usize, pad: u8, open_bus: u8) -> u8 {
        let n = self.readbit[port];
        let bit = match n {
            0..8 => (pad >> n) & 1,
            _ if self.four_score => u8::from(usize::from(n) == 19 - port),
            _ => 1,
        };
        self.readbit[port] = n.wrapping_add(1);
        bit | (open_bus & 0xc0)
    }
}

/// A loaded, runnable machine.
#[derive(Clone, Debug)]
pub struct Machine {
    /// Hash of the loaded content and its header facts; snapshots carry it.
    identity: u64,
    cpu: Cpu,
    apu: Apu,
    ppu: Ppu<Chip>,
    cart: Cartridge,
    ram: Chip,
    ports: Ports,
    /// CPU data-bus latch: the last byte read (the reference's open bus).
    open_bus: u8,
    pad: [u8; 2],
    /// Dots completed before the current frame: every PPU event at cumulative dot `d`
    /// fires once the CPU reaches `ceil(d / 3)`.
    total_dots: u64,
    /// CPU timestamp at the end of the previous frame (the audio frame origin).
    frame_end_ts: u64,
    oam_dma: Option<u8>,
    apu_dma: u32,
    frame_done: bool,
}

snapshot_record!(Machine {
    cpu,
    apu,
    ppu,
    cart,
    ram,
    ports,
    open_bus,
    pad,
    total_dots,
    frame_end_ts,
    oam_dma,
    apu_dma,
    frame_done,
} skip { identity });

impl Machine {
    /// Build a machine from a parsed ROM.
    pub fn new(rom: &Rom) -> Result<Self, rom::RomError> {
        let cart = Cartridge::new(rom)?;
        Ok(Self {
            identity: content_identity(rom),
            cpu: Cpu::power(),
            apu: Apu::power(),
            ppu: Ppu::with_vram(Chip::new(0)),
            cart,
            ram: Chip::new(0xff),
            ports: Ports {
                four_score: crate::four_score::connected(&rom.prg, &rom.chr),
                ..Ports::default()
            },
            open_bus: 0,
            pad: [0, 0],
            total_dots: 0,
            frame_end_ts: 0,
            oam_dma: None,
            apu_dma: 0,
            frame_done: false,
        })
    }

    pub fn memory_layout(&self) -> MemoryLayout {
        let system = self.ram.live();
        let video = self.ppu.vram.live();
        MemoryLayout {
            system: Some(system.clone()),
            video: Some(video.clone()),
            descriptors: vec![
                MemoryDescriptor {
                    source: MemorySource::Live(system.clone()),
                    flags: MemoryFlags {
                        system_ram: true,
                        ..Default::default()
                    },
                    select: 0x1e000,
                    disconnect: 0x1800,
                    len: SIZE,
                    ..Default::default()
                },
                // Physical offsets only: the board can switch PPU pages at runtime.
                MemoryDescriptor {
                    source: MemorySource::Live(video.clone()),
                    flags: MemoryFlags {
                        video_ram: true,
                        ..Default::default()
                    },
                    // RetroArch's numeric memdesc_find ignores space names.
                    // Give CIRAM a non-overlapping range above the CPU bus.
                    space: "CIRAM",
                    start: 0x10000,
                    len: SIZE,
                    ..Default::default()
                },
            ],
            ..Default::default()
        }
    }

    #[cfg(feature = "watch")]
    pub fn peek_ram(&self, index: usize) -> Option<u8> {
        self.ram.live().cells().get(index).map(std::cell::Cell::get)
    }

    pub(crate) fn set_patches(&mut self, patches: Option<Box<crate::cheats::Patches>>) {
        self.cart.set_patches(patches);
    }

    pub(crate) fn write_ram(&mut self, offset: usize, value: u8) {
        self.ram.store(offset, value);
    }

    /// Cartridge save storage, including serial EEPROM where present.
    pub fn save_ram(&self) -> &[u8] {
        self.cart.save_ram()
    }

    /// The same window, writable: the SDK keeps it in step with the host's save.
    pub(crate) fn save_ram_mut(&mut self) -> &mut [u8] {
        self.cart.save_ram_mut()
    }

    pub(crate) fn enable_bandlimited(&mut self) {
        self.apu.bandlimited = true;
    }

    fn snapshot_version(&self) -> u16 {
        // TxSROM v1 omitted the last PPU page. It cannot be recovered from
        // the MMC3 registers or inferred from the destination machine.
        match self.cart.mapper() {
            118 => 2,
            _ => 1,
        }
    }

    fn snapshot_mode(&self) -> u8 {
        if self.apu.bandlimited {
            SNAPSHOT_MODE_NTSC_BANDLIMITED
        } else {
            SNAPSHOT_MODE_NTSC
        }
    }

    pub fn snapshot_size(&self) -> usize {
        SNAPSHOT_HEADER + self.size() + self.cart.snapshot_padding()
    }

    pub fn encode(&self, bytes: &mut [u8]) -> Result<(), SnapshotError> {
        let mut w = Writer::new(bytes);
        w.bytes(&SNAPSHOT_MAGIC)?;
        w.version(self.snapshot_version())?;
        w.write(&self.snapshot_mode())?;
        w.write(&self.identity)?;
        self.put(&mut w)?;
        // Keep the v1 field order and SDK size even when MMC5 unmaps RAM.
        for _ in 0..self.cart.snapshot_padding() {
            w.write(&0u8)?;
        }
        Ok(w.finish()?)
    }

    #[cfg(test)]
    pub fn snapshot(&self) -> Vec<u8> {
        let mut bytes = vec![0; self.snapshot_size()];
        self.encode(&mut bytes).unwrap();
        bytes
    }

    /// Read a snapshot record for the loaded cartridge. Nothing
    /// changes unless every field decodes and the device states are safe to
    /// resume at a frame boundary.
    ///
    /// # Errors
    ///
    /// Returns [`SnapshotError::Format`] for a foreign record,
    /// [`SnapshotError::Content`] when it was made for other content or mode,
    /// and [`SnapshotError::Length`] or [`SnapshotError::Value`] when a field
    /// does not decode.
    pub fn restore(&mut self, bytes: &[u8]) -> Result<(), SnapshotError> {
        let header = bytes.get(..SNAPSHOT_HEADER).ok_or(SnapshotError::Format)?;
        if header[..6] != SNAPSHOT_MAGIC || header[6..8] != self.snapshot_version().to_le_bytes() {
            return Err(SnapshotError::Format);
        }
        let identity = u64::from_le_bytes(
            header[9..17]
                .try_into()
                .map_err(|_| SnapshotError::Format)?,
        );
        if header[8] != self.snapshot_mode() || identity != self.identity {
            return Err(SnapshotError::Content);
        }
        // Decode into a copy so that a record failing late leaves this machine untouched.
        let mut r = Reader::new(&bytes[SNAPSHOT_HEADER..]);
        let mut decoded = self.clone();
        Pack::get(&mut decoded, &mut r)?;
        for _ in 0..decoded.cart.snapshot_padding() {
            if r.read::<u8>()? != 0 {
                return Err(SnapshotError::Value("padding"));
            }
        }
        r.finish()?;
        decoded.validate_snapshot()?;
        decoded.ppu.invalidate_caches();
        self.ram.commit(&mut decoded.ram);
        self.ppu.vram.commit(&mut decoded.ppu.vram);
        *self = decoded;
        Ok(())
    }

    // Host checkpoints are taken between frames. The CPU can have run
    // past the last PPU dot by one instruction and DMA; the sound hook can
    // lag by those same cycles. Bound both before any timestamp arithmetic.
    fn validate_snapshot(&self) -> crate::snapshot::Result<()> {
        const MAX_LAG: u64 = 1024; // includes a 512-cycle OAM transfer
        const MAX_DOT_LAG: u64 = 3 * MAX_LAG;
        let lag = self
            .cpu
            .ts
            .checked_mul(3)
            .and_then(|dots| dots.checked_sub(self.total_dots));
        if self.cpu.ts != self.frame_end_ts
            || self.cpu.ts > u64::MAX / 4
            || !matches!(self.cpu.ts.checked_sub(self.cpu.hook_ts), Some(0..=MAX_LAG))
            || !matches!(lag, Some(0..=MAX_DOT_LAG))
            || !matches!(self.apu_dma, 0 | 4)
        {
            return Err(SnapshotError::Value("frame clock"));
        }
        self.apu.validate_snapshot(self.cart.mapper())?;
        self.ppu.validate_snapshot()
    }

    /// Soft reset between frames: register files restart, memory contents persist.
    pub fn reset(&mut self) {
        self.cpu.reset();
        self.apu.reset();
        self.ppu.reset();
        self.cart.reset();
        self.oam_dma = None;
        self.frame_done = false;
    }

    /// Latch the sampled joypad state for both ports.
    pub fn set_input(&mut self, pads: [Joypad; 2]) {
        for (i, pad) in pads.iter().enumerate() {
            self.pad[i] = nes_pad(*pad);
        }
    }

    pub(crate) fn configure_video(&mut self, settings: &crate::options::Settings) {
        self.ppu.configure_video(
            settings.display.height(),
            &settings.palette,
            settings.unlimited,
        );
    }

    /// The XRGB8888 image from the most recent frame.
    pub fn ppu_frame(&self) -> &[u32] {
        &self.ppu.frame
    }

    /// Samples from the most recent frame, borrowed until the next step.
    pub fn samples(&self) -> &[StereoSample] {
        &self.apu.samples
    }

    #[cfg(test)]
    /// Dots the CPU has covered within the current frame at timestamp `ts`.
    fn dots(&self, ts: u64) -> u32 {
        (ts * 3).saturating_sub(self.total_dots) as u32
    }

    #[cfg(test)]
    fn advance_ppu(&mut self, ts: u64) {
        if self.ppu.advance(self.dots(ts), &mut self.cart) {
            self.frame_done = true;
        }
    }

    /// Run one frame, producing video and audio.
    pub fn run_frame(&mut self) {
        self.run::<true>();
    }

    fn run<const FAST: bool>(&mut self) {
        self.execute_frame::<FAST>(
            #[cfg(feature = "watch")]
            None,
        );
    }

    #[cfg(feature = "watch")]
    pub fn run_observed(&mut self, watch: &mut Watch) {
        // No folded instruction loops or bulk DMA during diagnostic steps.
        self.execute_frame::<false>(Some(watch));
    }

    fn execute_frame<const FAST: bool>(
        &mut self,
        #[cfg(feature = "watch")] watch: Option<&mut Watch>,
    ) {
        let frame_dots = FRAME_DOTS - u64::from(self.ppu.kook);
        let mut cpu = std::mem::take(&mut self.cpu);
        let mut bus = self.bus();
        #[cfg(feature = "watch")]
        {
            bus.watch = watch;
        }
        self.frame_done = bus.execute::<FAST>(&mut cpu);
        self.cpu = cpu;
        // The reference rebases the CPU timestamp to zero right after each frame's
        // flush, so the audio sees the cycles run since the previous frame's end.
        let ran = (self.cpu.ts - self.frame_end_ts) as u32;
        // A DMC DMA at the boundary extends the reference's timestamp; the PPU
        // does not run those cycles, so the dot origin follows the CPU.
        let dma = self
            .apu
            .cartridge_frame_end(ran, &mut self.cart, &mut self.open_bus);
        self.cpu.ts += u64::from(dma);
        self.cpu.hook_ts += u64::from(dma);
        #[cfg(feature = "profile")]
        add(Counter::CpuCycles, self.cpu.ts - self.frame_end_ts);
        self.frame_end_ts = self.cpu.ts;
        self.total_dots += frame_dots + u64::from(dma) * 3;
    }

    /// Borrowed bus view over every device the CPU can reach, for callers
    /// that drive the bus themselves.
    fn bus(&mut self) -> BusView<'_> {
        BusView {
            ram: &mut self.ram,
            ppu: &mut self.ppu,
            apu: &mut self.apu,
            cart: &mut self.cart,
            ports: &mut self.ports,
            open_bus: &mut self.open_bus,
            pad: &self.pad,
            oam_dma: &mut self.oam_dma,
            apu_dma: &mut self.apu_dma,
            total_dots: self.total_dots,
            frame_end_ts: self.frame_end_ts,
            poll_devices: true,
            ppu_event: u32::MAX,
            completed_ts: 0,
            operands: None,
            #[cfg(feature = "watch")]
            watch: None,
            #[cfg(feature = "watch")]
            instruction_pc: None,
        }
    }
}

/// Map the SDK joypad bitmask to the NES serial order (A,B,Select,Start,U,D,L,R).
fn nes_pad(pad: Joypad) -> u8 {
    let mut v = 0u8;
    let order = [
        Button::A,
        Button::B,
        Button::Select,
        Button::Start,
        Button::Up,
        Button::Down,
        Button::Left,
        Button::Right,
    ];
    for (i, b) in order.iter().enumerate() {
        if pad.pressed(*b) {
            v |= 1 << i;
        }
    }
    v
}

#[cfg(feature = "registers")]
fn register_address(addr: u16) -> Option<u32> {
    match addr {
        0x2000..=0x3fff => Some(u32::from(0x2000 | (addr & 7))),
        0x4000..=0x4017 => Some(u32::from(addr)),
        _ => None,
    }
}

/// Split-borrow bus view handed to the CPU.
struct BusView<'a> {
    ram: &'a mut Chip,
    ppu: &'a mut Ppu<Chip>,
    apu: &'a mut Apu,
    cart: &'a mut Cartridge,
    ports: &'a mut Ports,
    open_bus: &'a mut u8,
    pad: &'a [u8; 2],
    oam_dma: &'a mut Option<u8>,
    /// DMC DMA stall cycles owed to the CPU after a `$4015`/`$4017` write.
    apu_dma: &'a mut u32,
    total_dots: u64,
    frame_end_ts: u64,
    // Only I/O and device events can change the external interrupt lines.
    poll_devices: bool,
    // First unprocessed PPU dot and timestamp of the last completed step.
    // Both are local to this frame's execution, not snapshot state.
    ppu_event: u32,
    completed_ts: u64,
    // At most one operand fetch can use the bytes following an opcode.
    // JSR reads its high byte separately after pushing the return address.
    operands: Option<[u8; 2]>,
    #[cfg(feature = "watch")]
    watch: Option<&'a mut Watch>,
    #[cfg(feature = "watch")]
    instruction_pc: Option<u16>,
}

impl BusView<'_> {
    // Advance the raster at CPU-visible deadlines and before device access.
    // The single-step test path instead advances after every instruction.
    fn execute<const FAST: bool>(&mut self, cpu: &mut Cpu) -> bool {
        self.ppu_event = self.ppu.deadline();
        let mut event = self.wake();
        let mut line_start = self.cycle(self.ppu.line_start_after(0));
        let mut next = event.min(line_start);
        for _ in 0..200_000 {
            if !FAST || self.poll_devices {
                cpu.nmi_pending |= std::mem::take(&mut self.ppu.nmi_edge);
                cpu.nmi_delayed |= std::mem::take(&mut self.ppu.nmi_delayed);
                cpu.irq_line = self.apu.irq() | self.cart.irq_level();
                // A saved pending DMA still belongs to the first boundary.
                self.poll_devices = self.oam_dma.is_some() || *self.apu_dma != 0;
            }
            let pc = cpu.pc;
            cpu.step(self);
            if !FAST || self.poll_devices {
                cpu.ts += u64::from(std::mem::take(self.apu_dma));
                if let Some(page) = self.oam_dma.take() {
                    self.run_oam_dma::<FAST>(page, cpu.ts);
                    cpu.ts += 512;
                }
                // Device access can bring the next stop forward.
                event = self.wake();
                next = event.min(line_start);
            }
            // Apart from self-jumps, foldable loops end in a relative branch.
            // The displacement from PC + 2 is still on the bus. A match is
            // only a hint: idle() checks the actual code and device state.
            let back = pc.wrapping_sub(cpu.pc);
            if FAST
                && back <= 5
                && cpu.ts < next
                && (back == 0 || *self.open_bus == 0xfe - back as u8)
            {
                self.idle(cpu, next);
            }
            if !FAST || cpu.ts >= next {
                if FAST && cpu.ts >= line_start {
                    // Only the position matters: the raster catches up later.
                    let dots = self.dots(cpu.ts);
                    self.ppu.cross_line_start(dots);
                    line_start = self.cycle(self.ppu.line_start_after(dots));
                }
                if !FAST || cpu.ts >= event {
                    let Some(upcoming) =
                        self.ppu
                            .advance_from(self.ppu_event, self.dots(cpu.ts), self.cart)
                    else {
                        return true;
                    };
                    self.poll_devices = true;
                    self.ppu_event = upcoming;
                    event = self.wake();
                }
                next = event.min(line_start);
            }
            // No completed step before the first fetch, even if DMA carried
            // the CPU timestamp into this frame.
            if FAST {
                self.completed_ts = cpu.ts;
            }
        }
        false
    }

    fn wake(&self) -> u64 {
        self.cycle(self.ppu.cpu_deadline(self.cart))
    }

    /// First CPU cycle at or past frame dot `dots`.
    fn cycle(&self, dots: u32) -> u64 {
        (self.total_dots + u64::from(dots)).div_ceil(3)
    }

    // The reference runs all bus operations of a CPU step before it
    // processes that step's PPU events, including DMA and page penalties.
    fn catch_up(&mut self) {
        let dots = self.dots(self.completed_ts);
        if dots >= self.ppu_event {
            self.ppu_event = self
                .ppu
                .advance_from(self.ppu_event, dots, self.cart)
                .unwrap_or(u32::MAX);
        }
    }

    fn idle(&mut self, cpu: &mut Cpu, next: u64) {
        // Folding across an active cartridge timer could skip an IRQ edge.
        if self.cart.timer_running()
            || !cpu.can_idle()
            || self.ppu.nmi_delayed
            || (self.apu.irq() | self.cart.irq_level()) != cpu.irq_line
        {
            return;
        }
        let code = self.cart.code_window(cpu.pc);
        let status = match *code {
            [0xad | 0x2c, 2, 0x20, ..] => {
                // Even side-effect-free status polls are individual bus reads.
                #[cfg(feature = "registers")]
                if crate::registers::active() {
                    return;
                }
                self.ppu.stable_status(self.cart)
            }
            _ => None,
        };
        let wake = if status.is_some() {
            self.cycle(self.ppu_event)
        } else if Cpu::counts_down(code) {
            // Ends by itself, on any line.
            next
        } else {
            let limit = self.dots(cpu.hook_ts + u64::from(self.apu.until_hook()));
            let event = self.ppu.idle_deadline(self.cart, self.dots(cpu.ts), limit);
            self.cycle(event)
        };
        let hook = cpu.hook_ts;
        let deadline = wake.min(hook + u64::from(self.apu.until_hook()));
        #[cfg(feature = "profile")]
        let before = cpu.ts;
        if cpu.skip_idle(code, self.ram, self.open_bus, deadline, status) {
            #[cfg(feature = "profile")]
            {
                add(Counter::IdleBatches, 1);
                add(Counter::IdleCycles, cpu.ts - before);
            }
            self.sound_tick((cpu.hook_ts - hook) as u32, cpu.hook_ts);
        }
    }

    /// OAM DMA: 256 alternating read/write cycles through $2004.
    fn run_oam_dma<const FAST: bool>(&mut self, page: u8, start: u64) {
        let bulk = FAST && page < 0x20;
        #[cfg(feature = "registers")]
        let bulk = bulk && !crate::registers::active();
        #[cfg(feature = "profile")]
        add(Counter::OamTransfers, 1);
        if bulk {
            #[cfg(feature = "profile")]
            add(Counter::OamBulk, 1);
            self.catch_up();
            let base = usize::from(page & 7) << 8;
            let bytes = self.ram.block(base);
            self.ppu.transfer_oam(&bytes);
            *self.open_bus = bytes[255];
            return;
        }
        let base = (page as u16) << 8;
        for i in 0..256u16 {
            let ts = start + 1 + u64::from(i) * 2;
            let v = self.read(base.wrapping_add(i), ts);
            self.write(0x2004, v, ts + 1);
        }
    }

    fn dots(&self, ts: u64) -> u32 {
        (ts * 3).saturating_sub(self.total_dots) as u32
    }
    #[inline(never)]
    fn read_device(&mut self, addr: u16, ts: u64) -> u8 {
        self.poll_devices = true;
        self.catch_up();
        match addr {
            0x2000..=0x3fff => self.ppu.read(addr, self.dots(ts), self.cart),
            0x4016 | 0x4017 => {
                let port = (addr & 1) as usize;
                self.ports.read(port, self.pad[port], *self.open_bus)
            }
            0x4015 => self.apu.status(),
            0x4000..=0x4017 => *self.open_bus,
            0x4020..=0x5fff => self.cart.register_read(addr).unwrap_or(*self.open_bus),
            0x6000..=0x7fff if matches!(self.cart.mapper(), 16 | 157 | 159) => {
                self.cart.serial_read(*self.open_bus)
            }
            _ if self.cart.cpu_mapped(addr) => self.cart.cpu_read(addr),
            _ => *self.open_bus,
        }
    }

    // Instruction bytes use the same bus and side effects, but aren't data reads.
    #[inline(always)]
    fn read_bus(&mut self, addr: u16, ts: u64) -> u8 {
        let v = if addr >= 0x8000 {
            self.cart
                .read_prg(addr)
                .unwrap_or_else(|| self.read_device(addr, ts))
        } else if addr < 0x2000 {
            self.ram.load((addr & 0x7ff) as usize)
        } else {
            self.read_device(addr, ts)
        };
        *self.open_bus = v;
        v
    }
}

impl Bus for BusView<'_> {
    #[cfg(feature = "watch")]
    fn instruction_pc(&mut self, pc: Option<u16>) {
        self.instruction_pc = pc;
    }

    #[inline(always)]
    fn read(&mut self, addr: u16, ts: u64) -> u8 {
        let value = self.read_bus(addr, ts);
        #[cfg(feature = "registers")]
        if let Some(address) = register_address(addr) {
            crate::registers::read(address, value);
        }
        value
    }

    #[inline(always)]
    fn opcode(&mut self, pc: u16, ts: u64) -> u8 {
        // Only look ahead within immutable PRG. At a bank edge or in RAM
        // the ordinary bus reads must see the mapping at each access.
        if let [op, lo, hi, ..] = *self.cart.code_window(pc) {
            #[cfg(feature = "profile")]
            add(Counter::OpcodeWindow, 1);
            *self.open_bus = op;
            self.operands = Some([lo, hi]);
            op
        } else {
            #[cfg(feature = "profile")]
            add(Counter::OpcodeBus, 1);
            self.operands = None;
            self.read_bus(pc, ts)
        }
    }

    #[inline(always)]
    fn operand_byte(&mut self, pc: u16, ts: u64) -> u8 {
        if let Some([lo, _]) = self.operands.take() {
            *self.open_bus = lo;
            lo
        } else {
            self.read_byte_slow(pc, ts)
        }
    }

    #[inline(always)]
    fn operand_word(&mut self, pc: u16, ts: u64) -> u16 {
        if let Some([lo, hi]) = self.operands.take() {
            *self.open_bus = hi;
            u16::from_le_bytes([lo, hi])
        } else {
            self.read_word_slow(pc, ts)
        }
    }

    #[inline(always)]
    fn write(&mut self, addr: u16, value: u8, ts: u64) {
        if addr < 0x2000 {
            let offset = usize::from(addr & 0x7ff);
            #[cfg(feature = "watch")]
            let before = self.ram.load(offset);
            self.ram.store(offset, value);
            #[cfg(feature = "watch")]
            if let Some(watch) = &mut self.watch {
                let location = retroflux_sdk::Location {
                    region: crate::watch::RAM.name,
                    offset: offset as u64,
                };
                watch.store(
                    location,
                    addr.into(),
                    self.instruction_pc.map(u64::from),
                    before,
                    self.ram.load(offset),
                );
            }
        } else {
            self.write_device(addr, value, ts);
        }
    }

    fn sound_tick(&mut self, cycles: u32, ts: u64) -> u32 {
        if self.cart.clock_cpu(cycles) {
            self.poll_devices = true;
        }
        if !self.apu.accumulate(cycles) {
            return 0;
        }
        self.poll_devices = true;
        let per_ts = (ts - self.frame_end_ts) as u32;
        self.apu
            .sync(per_ts, &mut |a| self.cart.dmc_read(a, self.open_bus))
    }
}

impl BusView<'_> {
    #[inline(never)]
    fn read_byte_slow(&mut self, pc: u16, ts: u64) -> u8 {
        self.read_bus(pc, ts)
    }

    #[inline(never)]
    fn read_word_slow(&mut self, pc: u16, ts: u64) -> u16 {
        u16::from_le_bytes([self.read_bus(pc, ts), self.read_bus(pc.wrapping_add(1), ts)])
    }

    #[inline(never)]
    fn write_device(&mut self, addr: u16, value: u8, ts: u64) {
        self.poll_devices = true;
        self.catch_up();
        #[cfg(feature = "registers")]
        if let Some(address) = register_address(addr) {
            crate::registers::write(address, value);
        }
        match addr {
            0x2000..=0x3fff => self.ppu.write(addr, value, self.dots(ts), self.cart),
            0x4014 => *self.oam_dma = Some(value),
            0x4016 => self.ports.write(value),
            0x4000..=0x4013 | 0x4015 | 0x4017 => {
                let per_ts = (ts - self.frame_end_ts) as u32;
                self.apu.write(addr, value, per_ts);
            }
            0x5000..=0x5015 if self.cart.mapper() == 5 => {
                let per_ts = (ts - self.frame_end_ts) as u32;
                self.apu.mmc5_write((addr & 0x1f) as u8, value, per_ts);
            }
            _ => {
                self.ppu.settle_line_start(self.cart);
                if self.cart.write_catches_up(addr, value, ts) {
                    self.cart.switch_nametable_early(addr, value);
                    let dots = self.dots(ts);
                    self.ppu.line_update(dots, self.cart);
                }
                let per_ts = (ts - self.frame_end_ts) as u32;
                if self.cart.mapper() != 26 {
                    self.cart.flush_audio(self.apu, per_ts, Some(addr));
                }
                self.cart.cpu_write(addr, value, ts);
                if self.cart.mapper() == 26 {
                    self.cart.flush_audio(self.apu, per_ts, Some(addr));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rom::{Rom, parse};
    use crate::tables::PALETTE;

    const A: u8 = 0x01;

    /// CNROM image whose two CHR banks draw tile 1 in colours 1 and 2.
    fn cnrom_rom() -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = 2;
        v[6] = 3 << 4;
        let prg = 2 * 16 * 1024;
        v.resize(16 + prg + 2 * 8 * 1024, 0);
        for (bank, (lo, hi)) in [(0xffu8, 0x00u8), (0x00, 0xff)].into_iter().enumerate() {
            let tile = 16 + prg + bank * 8 * 1024 + 16;
            v[tile..tile + 8].fill(lo);
            v[tile + 8..tile + 16].fill(hi);
        }
        parse(&v).unwrap()
    }

    /// MMC1 image whose two 8 KiB CHR banks draw tile 1 in colours 1 and 2.
    fn mmc1_rom() -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = 2;
        v[6] = 0x10;
        let prg = 2 * 16 * 1024;
        v.resize(16 + prg + 4 * 4 * 1024, 0);
        for bank in 0..4 {
            let tile = 16 + prg + bank * 4 * 1024 + 16;
            let (lo, hi) = if bank < 2 { (0xff, 0x00) } else { (0x00, 0xff) };
            v[tile..tile + 8].fill(lo);
            v[tile + 8..tile + 16].fill(hi);
        }
        parse(&v).unwrap()
    }

    /// MMC3 image with CHR ROM (mapper 4, horizontal mirroring).
    fn mmc3_rom() -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = 2;
        v[6] = 0x40;
        v.resize(16 + 2 * 16 * 1024 + 2 * 8 * 1024, 0);
        parse(&v).unwrap()
    }

    /// MMC3 image with CHR ROM whose fixed last bank holds a program that
    /// enables the scanline counter and rendering with control register `ctrl`
    /// (the pattern table bits gate the hook), then idles with interrupts
    /// enabled; the IRQ handler counts into `$00`.
    fn mmc3_irq_rom(ctrl: u8) -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = 2;
        v[6] = 0x40;
        v.resize(16 + 2 * 16 * 1024 + 2 * 8 * 1024, 0);
        let last = 16 + 2 * 16 * 1024 - 0x2000;
        let code = [
            0x78, 0xd8, 0xa2, 0x40, 0x8e, 0x17, 0x40, // SEI CLD LDX #$40 STX $4017
            0xa9, 0x00, 0x85, 0x00, 0x8d, 0x00, 0xc0, 0x8d, 0x01,
            0xe0, // LDA #0 STA $00 STA $C000 STA $E001
            0xa9, ctrl, 0x8d, 0x00, 0x20, // LDA #ctrl STA $2000
            0xa9, 0x18, 0x8d, 0x01, 0x20, // LDA #$18 STA $2001
            0x58, // CLI
            0x4c, 0x1c, 0xe0, // loop: JMP loop
            0xe6, 0x00, 0x40, // irq: INC $00 RTI
            0x40, // nmi: RTI
        ];
        v[last..last + code.len()].copy_from_slice(&code);
        v[last + 0x1ffa..last + 0x1ffc].copy_from_slice(&[0x22, 0xe0]);
        v[last + 0x1ffc..last + 0x1ffe].copy_from_slice(&[0x00, 0xe0]);
        v[last + 0x1ffe..last + 0x2000].copy_from_slice(&[0x1f, 0xe0]);
        parse(&v).unwrap()
    }

    /// AxROM image with CHR RAM.
    fn axrom_rom() -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 4;
        v[6] = 7 << 4;
        v.resize(16 + 4 * 16 * 1024, 0);
        parse(&v).unwrap()
    }

    /// Machine past its warm-up with the backdrop and colours 1 and 2 set and
    /// the background on, run to visible line 10 dot 104.
    fn mid_line(m: &mut Machine) {
        while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
        m.ppu.pal[0] = 0x0f;
        m.ppu.pal[1] = 0x16;
        m.ppu.pal[2] = 0x2a;
        m.bus().write(0x2001, 0x0a, 0);
        // Reach the line start in a step short enough to draw nothing there.
        m.advance_ppu(3632);
        m.advance_ppu(3672);
        assert_eq!(m.ppu.dot_in_line(), 104);
    }

    fn line_10(m: &Machine) -> &[u32] {
        &m.ppu.frame[2 * 256..3 * 256]
    }

    #[test]
    fn cnrom_bank_write_keeps_the_reached_tiles_on_the_old_bank() {
        let mut m = Machine::new(&cnrom_rom()).unwrap();
        m.ppu.vram.fill(0..0x3c0, 1);
        mid_line(&mut m);
        // Tiles 0..=14 are reached: they keep bank 0, the rest switch to bank 1.
        m.bus().write(0x8000, 1, 3672);
        m.bus().write(0x6000, 0, 3672);
        m.advance_ppu(FRAME_DOTS / 3 + 1);
        let row = line_10(&m);
        assert!(
            row[..120].iter().all(|&c| c == PALETTE[0x16]),
            "tiles reached before the switch keep the old bank"
        );
        assert!(
            row[120..].iter().all(|&c| c == PALETTE[0x2a]),
            "a work RAM write neither latches nor flushes"
        );
    }

    /// Mapper 118 or 95 image whose nametable follows a CHR register. Tile 1 is
    /// colour 1 and tile 2 colour 2, exchanged in the 1 KiB CHR pages from 2 on.
    fn page_nametable_rom(mapper: u8) -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 2;
        v[5] = 2;
        v[6] = mapper << 4;
        v[7] = mapper & 0xf0;
        let prg = 2 * 16 * 1024;
        v.resize(16 + prg + 2 * 8 * 1024, 0);
        for (page, chr) in v[16 + prg..]
            .as_chunks_mut::<1024>()
            .0
            .iter_mut()
            .enumerate()
        {
            let (a, b) = if page < 2 { (16, 40) } else { (24, 32) };
            chr[a..a + 8].fill(0xff);
            chr[b..b + 8].fill(0xff);
        }
        parse(&v).unwrap()
    }

    /// Write registers once from the fixed $E000 bank, then idle.
    fn write_then_idle(image: &mut Rom, registers: &[(u16, u8)]) {
        let mut program = Vec::new();
        for &(addr, value) in registers {
            program.extend([0xa9, value, 0x8d, addr as u8, (addr >> 8) as u8]);
        }
        program.extend([0x4c, program.len() as u8, 0xe0]);
        image.prg[0x6000..0x6000 + program.len()].copy_from_slice(&program);
        image.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0xe0]);
    }

    #[test]
    fn txsrom_checkpoint_preserves_the_table_for_the_first_ppudata_write() {
        let mut image = page_nametable_rom(118);
        // CHR page 2 selects the second table; $2800 observes that page.
        write_then_idle(
            &mut image,
            &[(0x8000, 1), (0x8001, 0x80), (0x2006, 0x28), (0x2006, 0)],
        );
        for bandlimited in [false, true] {
            let mut fresh = Machine::new(&image).unwrap();
            if bandlimited {
                fresh.enable_bandlimited();
            }
            let mut source = fresh.clone();
            for offset in 0..3 {
                source.run_frame();
                let checkpoint = source.snapshot();
                let ts = source.frame_end_ts;
                let mut used = source.clone();
                used.bus().write(0x2006, 0x24, ts);
                used.bus().write(0x2006, 0, ts);
                // The write uses the current table *before* observing the next address.
                source.bus().write(0x2007, 99, ts);
                assert_eq!(source.ppu.vram.load(0x400 + offset), 99);
                for mut target in [fresh.clone(), used] {
                    target.restore(&checkpoint).unwrap();
                    assert!(target.snapshot() == checkpoint);
                    target.bus().write(0x2007, 99, ts);
                    assert_eq!(target.ppu.vram.load(0x400 + offset), 99);
                    assert!(target.snapshot() == source.snapshot());
                }
            }
        }
    }

    #[test]
    fn txsrom_checkpoint_rejects_missing_or_invalid_fetch_pages_atomically() {
        let mut m = Machine::new(&page_nametable_rom(118)).unwrap();
        m.cart.observe_ppu(0x1c00);
        let clean = m.snapshot();
        assert_eq!(&clean[6..8], &2u16.to_le_bytes());
        // v2 adds the last observed page at the end of the cartridge record.
        let page = SNAPSHOT_HEADER + m.cpu.size() + m.apu.size() + m.ppu.size() + m.cart.size() - 1;
        assert_eq!(clean[page], 7);
        let mut bad = clean.clone();
        bad[page] = 8;
        assert!(matches!(m.restore(&bad), Err(SnapshotError::Value(_))));
        bad.remove(page);
        assert!(m.restore(&bad).is_err());
        bad[6] = 1;
        assert_eq!(m.restore(&bad), Err(SnapshotError::Format));
        assert!(m.snapshot() == clean);
    }

    #[test]
    fn chr_page_nametables_switch_before_the_reached_tiles_are_drawn() {
        for (mapper, bank) in [(118, 0x82), (95, 0x22)] {
            let mut m = Machine::new(&page_nametable_rom(mapper)).unwrap();
            m.ppu.vram.fill(0..0x3c0, 1);
            m.ppu.vram.fill(0x400..0x7c0, 2);
            mid_line(&mut m);
            m.bus().write(0x8000, 0, 3672);
            m.bus().write(0x8001, bank, 3672);
            m.advance_ppu(FRAME_DOTS / 3 + 1);
            let row = line_10(&m);
            assert!(
                row[8..120].iter().all(|&c| c == PALETTE[0x2a]),
                "mapper {mapper}: reached tiles use the new table and old bank"
            );
            assert!(
                row[120..].iter().all(|&c| c == PALETTE[0x16]),
                "mapper {mapper}: the rest use the new bank too"
            );
        }
    }

    #[test]
    fn mmc1_fifth_bit_catches_the_line_up() {
        let mut m = Machine::new(&mmc1_rom()).unwrap();
        m.ppu.vram.fill(0..0x3c0, 1);
        mid_line(&mut m);
        for _ in 0..4 {
            m.bus().write(0xa000, 1, 3672);
        }
        assert_eq!(m.ppu.tiles_drawn(), 0, "shifting bits in does not flush");
        // The fifth bit commits CHR bank 0 = 15, masked to 8 KiB bank 1.
        m.bus().write(0xa000, 0, 3672);
        assert_eq!(m.ppu.tiles_drawn(), 15, "the commit flushes the line");
        m.advance_ppu(FRAME_DOTS / 3 + 1);
        let row = line_10(&m);
        assert!(row[..120].iter().all(|&c| c == PALETTE[0x16]));
        assert!(row[120..].iter().all(|&c| c == PALETTE[0x2a]));
    }

    #[test]
    fn mmc1_reset_write_catches_the_line_up_and_guards_the_next_two_cycles() {
        let mut m = Machine::new(&mmc1_rom()).unwrap();
        m.ppu.vram.fill(0..0x3c0, 1);
        mid_line(&mut m);
        m.bus().write(0x8000, 0x80, 3672);
        assert_eq!(m.ppu.tiles_drawn(), 15, "the reset write flushes the line");
        m.bus().write(0xa000, 1, 3673);
        m.bus().write(0xa000, 1, 3674);
        assert_eq!(m.ppu.tiles_drawn(), 15, "ignored writes do not flush");
        m.bus().write(0xa000, 1, 3675);
        assert_eq!(
            m.ppu.tiles_drawn(),
            15,
            "nor does a bit that is not the fifth"
        );
    }

    #[test]
    fn mmc3_clocks_its_counter_at_the_reference_hooks() {
        let mut m = Machine::new(&mmc3_rom()).unwrap();
        while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
        m.bus().write(0xc000, 2, 0);
        m.bus().write(0xe001, 0, 0);
        m.bus().write(0x2001, 0x18, 0);
        // Pre-render line, 256 dots after the status clear: dot 7417.
        m.advance_ppu(7416 / 3);
        assert!(!m.cart.irq_level());
        m.advance_ppu(2473);
        assert!(!m.cart.irq_level(), "the first hook only reloads: 2");
        // Visible line 0: dot 7502 + 266.
        m.advance_ppu(2589);
        assert!(!m.cart.irq_level(), "one dot short of the hook");
        m.advance_ppu(2590);
        assert!(!m.cart.irq_level(), "1");
        // Line 1: dot 8109 exactly.
        m.advance_ppu(2703);
        assert!(m.cart.irq_level(), "the third hook reaches 0");
    }

    #[test]
    fn mmc3_hooks_need_rendering_and_distinct_pattern_tables() {
        let mut m = Machine::new(&mmc3_rom()).unwrap();
        while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
        m.bus().write(0xc000, 0, 0);
        m.bus().write(0xe001, 0, 0);
        // Rendering off: nothing clocks (through line 1, dot 7998).
        m.advance_ppu(2666);
        assert!(!m.cart.irq_level());
        // Both pattern tables from $1000: still nothing past line 2's hook at 8444.
        m.bus().write(0x2000, 0x18, 2666);
        m.bus().write(0x2001, 0x18, 2666);
        m.advance_ppu(2820);
        assert!(!m.cart.irq_level());
        // Line 2 is checked again when line 3 starts, at dot 8509. The tables
        // differ by then.
        m.bus().write(0x2000, 0x08, 2820);
        m.advance_ppu(2836);
        assert!(!m.cart.irq_level(), "one dot short");
        m.advance_ppu(2837);
        assert!(m.cart.irq_level());
    }

    #[test]
    fn mmc3_hook_gate_compares_bits_3_to_5_with_0x18_like_the_reference() {
        // The reference suppresses the hook only when $2000 bits 3-5 equal $18:
        // both pattern tables at $1000 with 8x8 sprites. 8x16 sprites read
        // from both tables, so they keep the hook (and the hardware's A12 edge).
        for (ctrl, fires) in [(0x08, true), (0x18, false), (0x38, true), (0x10, true)] {
            let mut m = Machine::new(&mmc3_rom()).unwrap();
            while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
            m.bus().write(0xc000, 0, 0);
            m.bus().write(0xe001, 0, 0);
            m.bus().write(0x2000, ctrl, 0);
            m.bus().write(0x2001, 0x18, 0);
            m.advance_ppu(2473);
            assert_eq!(m.cart.irq_level(), fires, "ctrl {ctrl:02x}");
        }
    }

    #[test]
    fn mmc3_irq_reaches_the_cpu_only_while_its_hook_fires() {
        let mut m = Machine::new(&mmc3_irq_rom(0x08)).unwrap();
        for _ in 0..4 {
            m.run_frame();
        }
        assert!(m.ram.load(0) > 0, "the handler ran");
        let mut m = Machine::new(&mmc3_irq_rom(0x18)).unwrap();
        for _ in 0..4 {
            m.run_frame();
        }
        assert_eq!(
            m.ram.load(0),
            0,
            "both pattern tables at $1000 suppress the hook"
        );
    }

    #[test]
    fn axrom_mirror_write_keeps_the_reached_tiles_on_the_old_nametable() {
        let mut m = Machine::new(&axrom_rom()).unwrap();
        for a in 0..0x2000 {
            m.cart.ppu_write(a, 0);
        }
        for row in 0..8 {
            m.cart.ppu_write(0x10 + row, 0xff);
            m.cart.ppu_write(0x28 + row, 0xff);
        }
        m.ppu.vram.fill(0..0x3c0, 1);
        m.ppu.vram.fill(0x400..0x7c0, 2);
        mid_line(&mut m);
        // AxROM latches from `$4020`: bit 4 picks single-screen nametable 1.
        m.bus().write(0x6000, 0x10, 3672);
        m.advance_ppu(FRAME_DOTS / 3 + 1);
        let row = line_10(&m);
        assert!(
            row[..120].iter().all(|&c| c == PALETTE[0x16]),
            "tiles reached before the switch keep the old nametable"
        );
        assert!(
            row[120..].iter().all(|&c| c == PALETTE[0x2a]),
            "the rest come from the newly selected nametable"
        );
    }

    #[test]
    fn reads_see_the_pad_sampled_after_the_strobe_fell() {
        let mut ports = Ports::default();
        ports.write(1);
        ports.write(0);
        // The host samples input at the frame start, after that strobe write.
        assert_eq!(ports.read(0, A, 0x40), 0x41);
        assert_eq!(ports.read(0, A, 0x40), 0x40);
    }

    #[test]
    fn strobe_falling_edge_restarts_both_counters() {
        let mut ports = Ports::default();
        for _ in 0..3 {
            ports.read(0, 0, 0);
        }
        ports.read(1, 0, 0);
        // Rewriting 0 while already off leaves the counters alone.
        ports.write(0);
        assert_eq!(ports.read(0, A, 0), 0, "still past bit 0");
        ports.write(1);
        ports.write(0);
        assert_eq!(ports.read(0, A, 0), 1, "port 1 restarts at bit 0");
        assert_eq!(ports.read(1, A, 0), 1, "port 2 restarts too");
    }

    #[test]
    fn reads_past_eight_report_1() {
        let mut ports = Ports::default();
        for _ in 0..8 {
            ports.read(0, 0, 0);
        }
        assert_eq!(ports.read(0, 0, 0x40), 0x41);
        assert_eq!(ports.read(0, 0, 0x40), 0x41);
    }

    #[test]
    fn four_score_reports_an_absent_pad_then_its_signature() {
        for (port, signature) in [(0, 0x10), (1, 0x20)] {
            let mut ports = Ports {
                four_score: true,
                ..Ports::default()
            };
            let bytes: [u8; 4] = std::array::from_fn(|_| {
                (0..8).fold(0, |byte, i| byte | (ports.read(port, 0xa5, 0) << i))
            });
            assert_eq!(bytes[..2], [0xa5, 0]);
            // The signature is the third byte, sent high bit first.
            assert_eq!(bytes[2].reverse_bits(), signature);
            assert_eq!(bytes[3], 0);
        }
    }

    /// MMC5 image with CHR ROM (mapper 5, vertical mirroring).
    fn mmc5_rom() -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 8;
        v[5] = 16;
        v[6] = 0x50;
        v.resize(16 + 16 * 8 * 1024 + 16 * 8 * 1024, 0);
        parse(&v).unwrap()
    }

    /// MMC5 image whose fixed last bank holds a program that arms the scanline
    /// IRQ for line 2 with `$5204` = `enable`, turns rendering on with NMI off,
    /// then idles with interrupts enabled; the IRQ handler counts into `$00`
    /// and acknowledges through `$5204`.
    fn mmc5_irq_rom(enable: u8) -> Rom {
        let mut v = vec![0u8; 16];
        v[..4].copy_from_slice(b"NES\x1a");
        v[4] = 8;
        v[5] = 16;
        v[6] = 0x50;
        v.resize(16 + 16 * 8 * 1024 + 16 * 8 * 1024, 0);
        let last = 16 + 16 * 8 * 1024 - 0x2000;
        let code = [
            0x78, 0xd8, 0xa2, 0x40, 0x8e, 0x17, 0x40, // SEI CLD LDX #$40 STX $4017
            0xa9, 0x00, 0x85, 0x00, // LDA #0 STA $00
            0xa9, 0x02, 0x8d, 0x03, 0x52, // LDA #2 STA $5203
            0xa9, enable, 0x8d, 0x04, 0x52, // LDA #enable STA $5204
            0xa9, 0x00, 0x8d, 0x00, 0x20, // LDA #0 STA $2000
            0xa9, 0x18, 0x8d, 0x01, 0x20, // LDA #$18 STA $2001
            0x58, // CLI
            0x4c, 0x20, 0xe0, // loop: JMP loop
            0xe6, 0x00, 0xad, 0x04, 0x52, 0x40, // irq: INC $00 LDA $5204 RTI
            0x40, // nmi: RTI
        ];
        v[last..last + code.len()].copy_from_slice(&code);
        v[last + 0x1ffa..last + 0x1ffc].copy_from_slice(&[0x29, 0xe0]);
        v[last + 0x1ffc..last + 0x1ffe].copy_from_slice(&[0x00, 0xe0]);
        v[last + 0x1ffe..last + 0x2000].copy_from_slice(&[0x23, 0xe0]);
        parse(&v).unwrap()
    }

    #[test]
    fn mmc5_scanline_irq_fires_at_the_start_of_the_line_after_the_target() {
        let mut m = Machine::new(&mmc5_rom()).unwrap();
        while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
        m.bus().write(0x5203, 2, 0);
        m.bus().write(0x5204, 0x80, 0);
        m.bus().write(0x2001, 0x18, 0);
        // Visible line 0 starts at dot 7502; the hook at the start of line 2
        // is at 7502 + 2 * 341 = 8184.
        m.advance_ppu(8183 / 3);
        assert!(!m.cart.irq_level(), "three dots short");
        m.advance_ppu(8184 / 3);
        assert!(m.cart.irq_level(), "the start of line 2 raises it");
        // Reading $5204 acknowledges and reports the line.
        assert_eq!(m.bus().read(0x5204, 8184 / 3), 0xc0);
        assert!(!m.cart.irq_level());
        m.advance_ppu((7502 + 3 * 341) / 3 + 1);
        assert!(!m.cart.irq_level(), "line 3's hook does not raise it again");
        // The status keeps only the in-frame flag until the frame ends.
        assert_eq!(m.bus().read(0x5204, 9000 / 3), 0x40);
        m.advance_ppu(FRAME_DOTS / 3 + 1);
        assert!(m.frame_done);
        assert_eq!(m.bus().read(0x5204, FRAME_DOTS / 3 + 1), 0x00);
    }

    #[test]
    fn mmc5_scanline_irq_needs_rendering() {
        let mut m = Machine::new(&mmc5_rom()).unwrap();
        while m.ppu.advance(u32::MAX, &mut m.cart) && m.ppu.ppudead != 0 {}
        m.bus().write(0x5203, 2, 0);
        m.bus().write(0x5204, 0x80, 0);
        m.advance_ppu(8184 / 3 + 1);
        assert!(!m.cart.irq_level());
        assert_eq!(m.bus().read(0x5204, 8187 / 3), 0x00, "never in frame");
    }

    #[test]
    fn mmc5_scanline_irq_reaches_the_cpu_once_per_frame_only_when_enabled() {
        let mut m = Machine::new(&mmc5_irq_rom(0x80)).unwrap();
        for _ in 0..4 {
            m.run_frame();
        }
        // The first two frames are the PPU's warm-up; after that one
        // acknowledged IRQ per frame (an unacknowledged line would re-enter).
        assert_eq!(m.ram.load(0), 2, "one acknowledged IRQ per drawn frame");
        let mut m = Machine::new(&mmc5_irq_rom(0x00)).unwrap();
        for _ in 0..4 {
            m.run_frame();
        }
        assert_eq!(m.ram.load(0), 0, "disabled");
    }

    /// Pads that change every frame so the ports stay in motion.
    fn pads(frame: usize) -> [Joypad; 2] {
        let bits = |seed: usize| {
            Joypad(
                ((seed * 0x9e37 + 0x1234) & 0xff) as u16
                    | (((seed.wrapping_mul(31) >> 3) & 0xff) as u16) << 8,
            )
        };
        [bits(frame), bits(frame + 7)]
    }

    #[test]
    fn sunsoft_checkpoint_resumes_a_maximum_period_tone_in_both_mixers() {
        let mut image = cnrom_rom();
        image.mapper = 69;
        write_then_idle(
            &mut image,
            &[
                (0xc000, 0),
                (0xe000, 255),
                (0xc000, 1),
                (0xe000, 15),
                (0xc000, 8),
                (0xe000, 15),
            ],
        );
        for bandlimited in [false, true] {
            let mut fresh = Machine::new(&image).unwrap();
            if bandlimited {
                fresh.enable_bandlimited();
            }
            let mut source = fresh.clone();
            source.run_frame();
            for _ in 0..4 {
                let checkpoint = source.snapshot();
                source.run_frame();
                for mut target in [fresh.clone(), source.clone()] {
                    target.restore(&checkpoint).unwrap();
                    assert!(target.snapshot() == checkpoint);
                    target.run_frame();
                    assert_eq!(
                        StereoSample::as_pairs(target.samples()),
                        StereoSample::as_pairs(source.samples())
                    );
                    assert!(target.snapshot() == source.snapshot());
                }
            }
        }
    }

    #[test]
    fn expansion_sound_resumes_at_the_same_phase_in_both_mixers() {
        for (mapper, registers) in [
            (
                19,
                &[
                    (0xf800, 0x80),
                    (0x4800, 0x0f),
                    (0xf800, 0xf8),
                    (0x4800, 0x40),
                    (0x4800, 0),
                    (0x4800, 0x60),
                    (0x4800, 0),
                    (0x4800, 0xfc),
                    (0x4800, 0),
                    (0x4800, 0),
                    (0x4800, 15),
                ][..],
            ),
            (
                26,
                &[
                    (0x9000, 0x3f),
                    (0x9002, 120),
                    (0x9001, 128),
                    (0xb000, 27),
                    (0xb002, 90),
                    (0xb001, 128),
                ],
            ),
            (69, &[(0xc000, 0), (0xe000, 21), (0xc000, 8), (0xe000, 15)]),
            (
                85,
                &[
                    (0x9010, 0x30),
                    (0x9030, 0x10),
                    (0x9010, 0x10),
                    (0x9030, 100),
                    (0x9010, 0x20),
                    (0x9030, 0x17),
                ],
            ),
        ] {
            let mut image = cnrom_rom();
            image.mapper = mapper;
            write_then_idle(&mut image, registers);
            for bandlimited in [false, true] {
                let mut m = Machine::new(&image).unwrap();
                if bandlimited {
                    m.enable_bandlimited();
                }
                for _ in 0..8 {
                    m.run_frame();
                }
                let checkpoint = m.snapshot();
                m.run_frame();
                let audio = m.samples().to_vec();
                assert!(
                    audio.windows(2).filter(|w| w[0].left != w[1].left).count() > 100,
                    "mapper {mapper}"
                );
                m.restore(&checkpoint).unwrap();
                m.run_frame();
                assert_eq!(
                    StereoSample::as_pairs(&audio),
                    StereoSample::as_pairs(m.samples())
                );
            }
        }
    }

    #[test]
    fn namco_timer_interrupts_a_self_jump() {
        let mut image = cnrom_rom();
        image.mapper = 19;
        let code = [
            0x78, 0xa9, 0, 0x85, 0, // SEI; clear $00
            0x8d, 0, 0x50, 0xa9, 0xff, 0x8d, 0, 0x58, // count from $7f00
            0x58, 0x4c, 0x0e, 0xe0, // CLI; JMP to itself
            0xe6, 0, 0xa9, 0, 0x8d, 0, 0x58, 0x40, // count IRQ, acknowledge and return
        ];
        image.prg[0x6000..0x6000 + code.len()].copy_from_slice(&code);
        image.prg[0x7ffc..].copy_from_slice(&[0, 0xe0, 0x11, 0xe0]);
        let mut fast = Machine::new(&image).unwrap();
        let mut exact = fast.clone();
        fast.run_frame();
        exact.run::<false>();
        assert_eq!(fast.ram.load(0), 1);
        assert!(fast.snapshot() == exact.snapshot());
    }

    #[test]
    fn vram_writes_after_a_loop_match_single_steps_at_every_line_phase() {
        let mut rom = cnrom_rom();
        let code = [
            0xa9, 0x0a, 0x8d, 1, 0x20, // render the background
            0xe6, 0x10, 0xa5, 0x10, 0x8d, 7, 0x20, // replace the next tile to fetch
            0xa2, 20, 0xca, 0xd0, 0xfd, // count down for most of a line
            0x4c, 0x05, 0x80,
        ];
        rom.prg[..code.len()].copy_from_slice(&code);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        for (tile, rows) in rom.chr[..0x1000].chunks_mut(16).enumerate() {
            rows[..8].fill(tile as u8);
        }
        let mut fast = Machine::new(&rom).unwrap();
        fast.ppu.vram.fill(0..SIZE, 0);
        let mut slow = fast.clone();
        for frame in 0..8 {
            fast.run_frame();
            slow.run::<false>();
            assert!(fast.snapshot() == slow.snapshot(), "frame {frame}");
            assert_eq!(fast.ppu_frame(), slow.ppu_frame(), "frame {frame}");
        }
    }

    #[test]
    fn scheduled_execution_matches_single_steps_across_dma_nmi_irq_and_reset() {
        let mut rom = cnrom_rom();
        let code = [
            0xa9, 0x80, 0x8d, 0, 0x20, // enable vblank NMI
            0xa9, 0x18, 0x8d, 1, 0x20, // render both layers
            0xa9, 0x4f, 0x8d, 0x10, 0x40, // looping DMC, shortest period
            0xa9, 1, 0x8d, 0x13, 0x40, // 17 bytes
            0xa9, 0x10, 0x8d, 0x15, 0x40, 0xa5, 0x10, 0xd0,
            0xfc, // poll RAM while the DMC fetches
            0x4c, 0x1d, 0x80, // then wait on a self jump
            0xa9, 2, 0x8d, 0x14, 0x40, // NMI: OAM DMA
            0xe6, 0x10, 0x40, // INC $10; RTI
        ];
        rom.prg[..code.len()].copy_from_slice(&code);
        rom.prg[0x7ffa..].copy_from_slice(&[0x20, 0x80, 0, 0x80, 0x20, 0x80]);
        // TC0690: the same program, with the counter enabled at $C002.
        let mut taito = mmc3_irq_rom(0x08);
        taito.mapper = 48;
        taito.prg[0x600f..0x6011].copy_from_slice(&[0x02, 0xc0]);
        for image in [rom, mmc3_irq_rom(0x08), taito, mmc5_irq_rom(0x80)] {
            let mut fast = Machine::new(&image).unwrap();
            let mut slow = fast.clone();
            for frame in 0..12 {
                if frame == 7 {
                    fast.reset();
                    slow.reset();
                }
                fast.run_frame();
                slow.run::<false>();
                let a = fast.snapshot();
                let b = slow.snapshot();
                assert_eq!(a.len(), b.len());
                assert_eq!(
                    a.iter().zip(b).position(|(x, y)| *x != y),
                    None,
                    "mapper {} frame {frame}: first differing state byte",
                    image.mapper
                );
                assert_eq!(fast.ppu_frame(), slow.ppu_frame());
                assert_eq!(
                    StereoSample::as_pairs(fast.samples()),
                    StereoSample::as_pairs(slow.samples())
                );
                if frame == 4 {
                    // Keep the scalar run continuous while discarding all
                    // derived pages and raster caches on the fast side.
                    fast.restore(&a).unwrap();
                }
            }
        }
    }

    #[test]
    fn sprite_zero_polls_match_single_steps_at_every_line_phase() {
        let mut rom = cnrom_rom();
        let code = [
            0xa9, 0x08, 0x8d, 0, 0x20, // sprites from the second pattern table
            0xa9, 1, 0x85, 0x10, // count hits from 1
            0xa9, 0x1e, 0x8d, 1, 0x20, // enable rendering
            0xa9, 0x4f, 0x8d, 0x10, 0x40, // looping DMC, shortest period
            0xa9, 0x10, 0x8d, 0x15, 0x40, // start it
            0x2c, 2, 0x20, 0x10, 0xfb, // wait for vblank
            0x2c, 2, 0x20, 0x70, 0xfb, // wait for the hit flag to clear
            0xa9, 0, 0x8d, 3, 0x20, // after the NMI dot, move sprite 0
            0xa5, 0x10, 0x29, 0x0f, 0x0a, 0x0a, 0x0a, // eight lines down
            0x8d, 4, 0x20, //
            0x2c, 2, 0x20, 0xfe, 0, 2, 0x50, 0xf8, // wait for the hit, INC $0200,X between
            0xe6, 0x10, 0x4c, 0x18, 0x80, // count it and repeat
        ];
        rom.prg[..code.len()].copy_from_slice(&code);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        // Tile 0 is opaque in the background; its sprite shows only x 6 and 7.
        rom.chr[..8].fill(0xff);
        rom.chr[0x1000..0x1008].fill(3);
        let mut fast = Machine::new(&rom).unwrap();
        fast.ppu.vram.fill(0..SIZE, 0);
        let mut slow = fast.clone();
        for frame in 0..60 {
            fast.run_frame();
            slow.run::<false>();
            assert!(fast.snapshot() == slow.snapshot(), "frame {frame}");
        }
        assert!(
            (50..62).contains(&fast.ram.load(0x10)),
            "sprite 0 hits each frame"
        );
    }

    #[test]
    fn deferred_raster_matches_per_instruction_io_and_chr_switches() {
        let mut rom = cnrom_rom();
        let code = [
            0xa9, 0x1e, 0x8d, 1, 0x20, // enable rendering
            0xa2, 0x0b, 0xca, 0xd0, 0xfd, // delay across raster events
            0xad, 2, 0x20, 0x85, 0x10, // save status and clear the scroll latch
            0xc8, 0x8c, 5, 0x20, // vary fine/coarse X
            0x8c, 0, 0x80, // switch CHR banks mid-line
            0x4c, 5, 0x80,
        ];
        rom.prg[..code.len()].copy_from_slice(&code);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        let mut fast = Machine::new(&rom).unwrap();
        fast.ppu.vram.fill(0..SIZE, 1);
        fast.ppu.pal = std::array::from_fn(|i| i as u8);
        let mut slow = fast.clone();
        for _ in 0..6 {
            fast.run_frame();
            slow.run::<false>();
            assert_eq!(fast.ppu_frame(), slow.ppu_frame());
            assert!(fast.snapshot() == slow.snapshot());
        }
    }

    #[cfg(feature = "registers")]
    #[test]
    fn registers_include_dummy_reads_and_both_rmw_writes() {
        let mut rom = cnrom_rom();
        let code = [
            0xa9, 0xa5, // LDA #$a5
            0x8d, 0xff, 0x3f, // STA $3fff (PPUDATA)
            0xa2, 1, // LDX #1
            0xbd, 0xff, 0x3e, // LDA $3eff,X (dummy $3e00, then $3f00)
            0xee, 0, 0x40, // INC $4000 (open bus $40, then writes $40 and $41)
            0x4c, 13, 0x80, // JMP $800d
        ];
        rom.prg[..code.len()].copy_from_slice(&code);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        let mut machine = Machine::new(&rom).unwrap();
        let (_, rows) = crate::registers::capture(|| machine.run_frame());
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[&0x2007].writes.seen_one, 0xa5);
        assert_eq!(rows[&0x2000].reads.count, 2);
        assert_eq!(rows[&0x2000].reads.seen_one, 0xa5);
        let apu = &rows[&0x4000];
        assert_eq!(apu.reads.count, 1);
        assert_eq!(apu.reads.seen_one, 0x40);
        assert_eq!(apu.writes.count, 2);
        assert_eq!(apu.writes.seen_one, 0x41);
        assert_eq!(apu.writes.seen_zero, !0x40);
    }

    #[cfg(feature = "registers")]
    #[test]
    fn registers_exclude_instruction_bytes_and_non_device_addresses() {
        let mut machine = Machine::new(&cnrom_rom()).unwrap();
        let (_, rows) = crate::registers::capture(|| {
            let mut bus = machine.bus();
            bus.opcode(0x2000, 0);
            bus.operand_byte(0x2001, 0);
            bus.operand_word(0x4016, 0);
            for addr in [0x1fff, 0x4018, 0x5000, 0x8000] {
                bus.read(addr, 0);
                bus.write(addr, 0, 0);
            }
            bus.write(0x4017, 0x40, 0);
            bus.read(0x4017, 0);
        });
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[&0x4017].writes.count, 1);
        assert_eq!(rows[&0x4017].reads.count, 1);
        assert_eq!(machine.ports.readbit, [1, 2]); // Fetch side effects still happen.
    }

    #[cfg(feature = "registers")]
    #[test]
    fn registers_count_oam_dma_from_ram_and_device_pages() {
        let mut machine = Machine::new(&cnrom_rom()).unwrap();
        machine.ram.fill(0..256, 0x55);
        machine.ram.store(255, 0xaa);
        let mut normal = machine.clone();
        normal.bus().run_oam_dma::<true>(0, 0);
        let (_, rows) = crate::registers::capture(|| machine.bus().run_oam_dma::<true>(0, 0));
        assert!(machine.snapshot() == normal.snapshot());
        assert_eq!(rows.len(), 1);
        let writes = &rows[&0x2004].writes;
        assert_eq!(writes.count, 256);
        assert_eq!((writes.seen_zero, writes.seen_one), (0xff, 0xff));

        let (_, rows) = crate::registers::capture(|| machine.bus().run_oam_dma::<true>(0x40, 512));
        assert_eq!(rows.len(), 25);
        assert_eq!(rows[&0x2004].writes.count, 256);
        for addr in 0x4000..=0x4017 {
            assert_eq!(rows[&addr].reads.count, 1);
        }
    }

    #[cfg(feature = "registers")]
    #[test]
    fn registers_count_every_status_poll_like_single_steps() {
        let mut rom = cnrom_rom();
        rom.prg[..5].copy_from_slice(&[0x2c, 2, 0x20, 0x10, 0xfb]); // BIT $2002; BPL
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        let mut machine = Machine::new(&rom).unwrap();
        let mut slow = machine.clone();
        let mut normal = machine.clone();
        normal.run_frame();
        let (_, rows) = crate::registers::capture(|| machine.run_frame());
        let (_, expected) = crate::registers::capture(|| slow.run::<false>());
        assert!(machine.snapshot() == normal.snapshot());
        assert!(expected[&0x2002].reads.count > 1000);
        assert_eq!(rows[&0x2002].reads.count, expected[&0x2002].reads.count);
    }

    #[test]
    fn ram_dma_matches_bus_transfers_including_mirrors_wrap_and_latches() {
        let mut fast = Machine::new(&cnrom_rom()).unwrap();
        for i in 0..SIZE {
            fast.ram.store(i, (i ^ (i >> 8)) as u8);
        }
        for (page, addr) in [(0, 0), (0x1f, 0), (9, 2), (0x12, 0xfd), (7, 8)] {
            fast.bus().write(0x2003, addr, 0);
            let mut slow = fast.clone();
            fast.bus().run_oam_dma::<true>(page, 0);
            slow.bus().run_oam_dma::<false>(page, 0);
            assert!(
                fast.snapshot() == slow.snapshot(),
                "page {page}, OAM {addr}"
            );
        }
    }

    #[test]
    fn dma_outside_internal_ram_preserves_device_read_side_effects() {
        let mut fast = Machine::new(&mmc5_rom()).unwrap();
        fast.pad = [0x55, 0xaa];
        for page in [0x20, 0x40, 0x52, 0x60, 0xff] {
            fast.ppu.status = 0x80;
            let mut slow = fast.clone();
            fast.bus().run_oam_dma::<true>(page, 0);
            slow.bus().run_oam_dma::<false>(page, 0);
            assert!(fast.snapshot() == slow.snapshot(), "page {page:02x}");
            if page == 0x20 {
                assert_eq!(fast.ppu.status & 0x80, 0);
            }
        }
        assert_eq!(fast.ports.readbit, [1, 1]);
    }

    #[test]
    fn first_read_precedes_ppu_catch_up_after_dma_overran_the_frame() {
        let mut rom = cnrom_rom();
        rom.prg[..8].copy_from_slice(&[0xad, 2, 0x20, 0x85, 0x10, 0x4c, 5, 0x80]);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        let mut m = Machine::new(&rom).unwrap();
        m.run_frame();
        m.run_frame();
        // An OAM transfer finishing 140 cycles into the next frame leaves
        // the CPU past vblank set, but the PPU still at frame dot zero.
        m.cpu.pc = 0x8000;
        m.cpu.ts += 140;
        m.frame_end_ts = m.cpu.ts;
        m.run_frame();
        assert_eq!(m.ram.load(0x10) & 0x80, 0);
    }

    #[test]
    fn pending_dma_runs_after_the_first_step_even_without_device_io() {
        let mut rom = cnrom_rom();
        rom.prg[..5].copy_from_slice(&[0xe6, 0x10, 0x4c, 2, 0x80]);
        rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
        let mut fast = Machine::new(&rom).unwrap();
        // The pending transfer must see RAM before INC runs after reset.
        fast.bus().write(0x4014, 0, 0);
        fast.apu_dma = 4;
        let mut slow = fast.clone();
        fast.run_frame();
        slow.run::<false>();
        assert!(fast.snapshot() == slow.snapshot());
    }

    #[test]
    fn short_jumps_back_to_ram_updates_match_single_steps() {
        // JMP leaves its target high byte on the bus. At $fc00 this also
        // looks like the displacement of a branch from $fc02 to $fc00.
        for page in [0x80, 0xfc] {
            let mut rom = cnrom_rom();
            let start = usize::from(page - 0x80) << 8;
            rom.prg[start..start + 5].copy_from_slice(&[0xe6, 0x10, 0x4c, 0, page]);
            rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, page]);
            let mut fast = Machine::new(&rom).unwrap();
            let mut slow = fast.clone();
            fast.run_frame();
            slow.run::<false>();
            assert!(fast.snapshot() == slow.snapshot(), "page ${page:02x}");
        }
    }

    #[test]
    fn status_polling_matches_latch_and_vblank_side_effects() {
        for poll in [
            &[0x2c, 2, 0x20, 0x10, 0xfb][..],         // BIT; BPL
            &[0xad, 2, 0x20, 0x10, 0xfb],             // LDA; BPL
            &[0xad, 2, 0x20, 0x29, 0x80, 0xf0, 0xf9], // LDA; AND; BEQ
        ] {
            let mut rom = cnrom_rom();
            rom.prg[..poll.len()].copy_from_slice(poll);
            rom.prg[poll.len()..][..5].copy_from_slice(&[0xe6, 0x10, 0x4c, 0, 0x80]);
            rom.prg[0x7ffc..0x7ffe].copy_from_slice(&[0, 0x80]);
            let mut fast = Machine::new(&rom).unwrap();
            fast.bus().write(0x2005, 0x1b, 0);
            let mut slow = fast.clone();
            for _ in 0..6 {
                fast.run_frame();
                slow.run::<false>();
                assert!(fast.snapshot() == slow.snapshot());
            }
            assert_eq!(fast.ram.load(0x10), 3); // $ff + four live vblanks
        }
    }

    #[test]
    fn operand_words_follow_bank_boundaries_and_drive_the_bus_in_order() {
        let mut rom = cnrom_rom();
        rom.prg[0x1ffd..=0x2000].copy_from_slice(&[0xad, 1, 2, 3]);
        rom.prg[0x7fff] = 4;
        let mut machine = Machine::new(&rom).unwrap();
        let mut bus = machine.bus();
        for (pc, word) in [(0x9ffe, 0x0201), (0x9fff, 0x0302), (0xffff, 0xff04)] {
            let op = bus.opcode(pc - 1, 0);
            assert_eq!(bus.read(0x4018, 0), op);
            assert_eq!(bus.operand_word(pc, 0), word);
            assert_eq!(bus.read(0x4018, 0), (word >> 8) as u8);
        }
    }

    #[test]
    fn opcode_lookahead_does_not_replace_later_bus_reads() {
        let mut rom = cnrom_rom();
        rom.prg[..3].copy_from_slice(&[0x20, 0x34, 0x92]);
        let mut machine = Machine::new(&rom).unwrap();
        let mut cpu = Cpu::power();
        let mut bus = machine.bus();
        cpu.step(&mut bus);
        cpu.pc = 0x8000;
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x9234);
        assert_eq!(bus.read(0x4018, 0), 0x92);
        // In RAM, a JSR can overwrite its own high operand via the stack.
        for (i, b) in [0x20, 0x78, 0xff].into_iter().enumerate() {
            bus.ram.store(0x1fb + i, b);
        }
        cpu.pc = 0x1fb;
        cpu.s = 0xfd;
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x0178);
    }

    #[test]
    fn snapshot_restores_every_byte_of_state_and_the_machine_continues_identically() {
        let roms = [
            cnrom_rom(),
            mmc1_rom(),
            mmc3_irq_rom(0x18),
            axrom_rom(),
            mmc5_irq_rom(0x80),
        ];
        for rom in roms {
            let mut m = Machine::new(&rom).unwrap();
            for f in 0..200 {
                m.set_input(pads(f));
                m.run_frame();
            }
            let snap = m.snapshot();
            let mut fresh = Machine::new(&rom).unwrap();
            fresh.restore(&snap).unwrap();
            assert_eq!(fresh.snapshot(), snap, "restoring reproduces the record");
            let mut original = m.clone();
            original.ppu.frame = fresh.ppu.frame.clone();
            original.ppu.invalidate_caches();
            original.apu.samples = fresh.apu.samples.clone();
            assert_eq!(
                format!("{original:?}"),
                format!("{fresh:?}"),
                "mapper {}: every field restored",
                rom.mapper
            );
            for f in 200..260 {
                for m in [&mut original, &mut fresh] {
                    m.set_input(pads(f));
                    m.run_frame();
                }
                assert_eq!(original.ppu_frame(), fresh.ppu_frame());
                assert_eq!(
                    StereoSample::as_pairs(original.samples()),
                    StereoSample::as_pairs(fresh.samples())
                );
                assert_eq!(original.ram.live().snapshot(), fresh.ram.live().snapshot());
            }
        }
    }

    #[test]
    fn snapshot_rejects_foreign_short_long_and_other_content_records_untouched() {
        let rom = mmc3_irq_rom(0x18);
        let mut m = Machine::new(&rom).unwrap();
        for f in 0..30 {
            m.set_input(pads(f));
            m.run_frame();
        }
        let snap = m.snapshot();
        let fresh_image = || format!("{:?}", Machine::new(&rom).unwrap());

        let mut other = Machine::new(&mmc1_rom()).unwrap();
        assert_eq!(other.restore(&snap), Err(SnapshotError::Content));
        assert_eq!(
            format!("{other:?}"),
            format!("{:?}", Machine::new(&mmc1_rom()).unwrap())
        );
        // The same program with one ROM byte changed is other content too.
        let mut changed = rom.clone();
        changed.prg[0x100] ^= 0xff;
        let mut other = Machine::new(&changed).unwrap();
        assert_eq!(other.restore(&snap), Err(SnapshotError::Content));

        let mut target = Machine::new(&rom).unwrap();
        for bad in [
            Vec::new(),
            snap[1..].to_vec(),
            snap[..SNAPSHOT_HEADER - 1].to_vec(),
        ] {
            assert_eq!(target.restore(&bad), Err(SnapshotError::Format));
        }
        let mut bad_version = snap.clone();
        bad_version[6] = 2;
        assert_eq!(target.restore(&bad_version), Err(SnapshotError::Format));
        let mut bad_mode = snap.clone();
        bad_mode[8] = 2;
        assert_eq!(target.restore(&bad_mode), Err(SnapshotError::Content));
        let mut trailing = snap.clone();
        trailing.push(0);
        assert_eq!(target.restore(&trailing), Err(SnapshotError::Length));
        for short in [&snap[..snap.len() - 1], &snap[..SNAPSHOT_HEADER]] {
            assert_eq!(target.restore(short), Err(SnapshotError::Length));
        }
        assert_eq!(
            format!("{target:?}"),
            fresh_image(),
            "no failed restore changes the machine"
        );
        target.restore(&snap).unwrap();
        assert_ne!(format!("{target:?}"), fresh_image());
    }

    #[test]
    fn sunsoft_extra_bank_is_part_of_the_state_identity() {
        let mut rom = cnrom_rom();
        rom.mapper = 68;
        rom.prg.resize(9 * 16384, 0);
        rom.chr.resize(8192, 0);
        let mut other = rom.clone();
        other.chr.splice(..0, other.prg.drain(8 * 16384..));
        let mut target = Machine::new(&rom).unwrap();
        target.restore(&target.snapshot()).unwrap();
        let wrong = Machine::new(&other).unwrap().snapshot();
        assert_eq!(target.restore(&wrong), Err(SnapshotError::Content));
    }

    #[test]
    fn same_payload_with_a_different_prg_chr_split_is_other_content() {
        let rom = cnrom_rom();
        let mut other = rom.clone();
        other.chr.splice(..0, other.prg.drain(0x4000..));
        let mut target = Machine::new(&rom).unwrap();
        let wrong = Machine::new(&other).unwrap().snapshot();
        assert_eq!(target.restore(&wrong), Err(SnapshotError::Content));
    }

    #[test]
    fn impossible_frame_boundaries_are_refused_before_running_the_next_frame() {
        let mut live = Machine::new(&mmc1_rom()).unwrap();
        live.run_frame();
        let before = live.snapshot();
        let mut refuse = |bad: Machine| {
            assert!(matches!(
                live.restore(&bad.snapshot()),
                Err(SnapshotError::Value(_))
            ));
            assert!(before == live.snapshot());
        };
        let clean = Machine::new(&mmc1_rom()).unwrap();
        let mut bad = clean.clone();
        bad.frame_end_ts = 99;
        refuse(bad);
        let mut bad = clean.clone();
        bad.cpu.ts = u64::MAX;
        bad.frame_end_ts = bad.cpu.ts;
        refuse(bad);
        let mut bad = clean.clone();
        bad.total_dots = u64::MAX;
        refuse(bad);
        let mut bad = clean.clone();
        bad.apu_dma = u32::MAX;
        refuse(bad);
        let mut bad = clean.clone();
        bad.ppu.kook = 2;
        refuse(bad);
        let mut bad = clean;
        bad.ppu.dots = u32::MAX;
        refuse(bad);
    }

    #[test]
    fn v1_snapshot_wire_bytes() {
        // Captured with the original v1 append-only encoder.
        for (image, len, digest) in [
            (
                cnrom_rom(),
                109083,
                "e6e2539434f723773877328d85b306adb536b118c536fe61bc0cf278fc8bf239",
            ),
            (
                mmc5_irq_rom(0x80),
                166427,
                "a3dc759f1255bef8c55189930b16741fcaa905e252642f7af18e6af833212e22",
            ),
        ] {
            let mut m = Machine::new(&image).unwrap();
            for _ in 0..4 {
                m.run_frame();
            }
            let bytes = m.snapshot();
            assert_eq!(bytes.len(), len);
            assert_eq!(blake3::hash(&bytes).to_string(), digest);
        }
    }

    #[test]
    fn malformed_device_counters_do_not_reach_the_mixer_or_renderer() {
        let mut target = Machine::new(&cnrom_rom()).unwrap();
        let apu = SNAPSHOT_HEADER + target.cpu.size();
        let ppu = apu + target.apu.size();
        let end = ppu + target.ppu.size();
        let clean = target.snapshot();
        // v1: wave[4096], pulse cursor, timers, duty and duty mode. The
        // PPU record ends with numsprites, two flags, X and hit mask.
        let pulse = apu + 4096 * 8;
        for i in [apu + 7, pulse + 19, pulse + 22, ppu + 6, end - 8] {
            let mut bad = clean.clone();
            bad[i] = 0xff;
            assert!(
                matches!(target.restore(&bad), Err(SnapshotError::Value(_))),
                "byte {i}"
            );
            assert!(target.snapshot() == clean);
        }
    }
}
