//! Capture one release timing or counter pass over a verified Lab workload.

use std::io::{self, Write};
use std::ops::Range;
#[cfg(not(feature = "profile"))]
use std::time::Instant;

use native_retroflux_nes::Core;
use retroflux_core::{Host, Session};
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, NativeSession, Step};
use retroflux_test_host::{
    AudioCount, LatestAv, VideoCount,
    bench::{self, Inputs},
    workload::{self, Limits},
};
use serde_json::{Value, json};

const LIMITS: Limits = Limits {
    max_json: 256 * 1024,
    max_file: 64 << 20,
    max_content: 64 << 20,
    max_frames: 500_000,
};

fn window(total: usize, first: usize, frames: Option<usize>) -> Result<Range<usize>, CoreError> {
    let start = first.checked_sub(1).ok_or("first frame must be positive")?;
    let end = match frames {
        Some(count) => start.checked_add(count).ok_or("frame window overflow")?,
        None => total,
    };
    if start >= end || end > total {
        return Err("profile window outside recording".into());
    }
    Ok(start..end)
}

fn observe(
    content: Content<'_>,
    script: &[Frame],
    range: Range<usize>,
) -> Result<Value, CoreError> {
    #[cfg(feature = "profile")]
    use native_retroflux_nes::profile;

    let mut session = NativeSession::<Core>::load(content)?;
    let mut video = VideoCount::default();
    let mut audio = AudioCount::default();
    let mut av = LatestAv::default();
    #[cfg(not(feature = "profile"))]
    let mut ns = Vec::with_capacity(range.len());
    #[cfg(feature = "profile")]
    let mut counters: std::collections::BTreeMap<_, Vec<u64>> = profile::take()
        .map(|(name, _)| (name, Vec::with_capacity(range.len())))
        .collect();
    for (i, mut input) in script[..range.end].iter().copied().enumerate() {
        let mut host = std::hint::black_box(Host {
            input: &mut input,
            video: &mut video,
            audio: &mut audio,
            av: &mut av,
        });
        #[cfg(not(feature = "profile"))]
        let start = range.contains(&i).then(Instant::now);
        #[cfg(feature = "profile")]
        if i == range.start {
            let _ = profile::take(); // Discard pre-roll.
        }
        let step = session.step(&mut host)?;
        #[cfg(not(feature = "profile"))]
        if let Some(start) = start {
            ns.push(start.elapsed().as_nanos().max(1));
        }
        if step != Step::Continue {
            return Err(format!("unexpected shutdown at frame {}", i + 1).into());
        }
        #[cfg(feature = "profile")]
        if range.contains(&i) {
            for (name, count) in profile::take() {
                counters.get_mut(name).ok_or("unknown counter")?.push(count);
            }
        }
    }
    #[cfg(not(feature = "profile"))]
    return Ok(json!({"ns": ns}));
    #[cfg(feature = "profile")]
    return Ok(json!({"counters": counters}));
}

fn main() -> Result<(), CoreError> {
    let mut args = std::env::args().skip(1);
    let first: usize = args
        .next()
        .ok_or("usage: profile FIRST [FRAMES]")?
        .parse()?;
    let frames = args.next().map(|n| n.parse()).transpose()?;
    if args.next().is_some() {
        return Err("usage: profile FIRST [FRAMES]".into());
    }
    let routes = workload::read(io::stdin().lock(), env!("CARGO_PKG_NAME"), LIMITS)?;
    let mut out = io::stdout().lock();
    for route in routes {
        if route.mode != "ntsc" || route.group != "acceptance" {
            return Err("expected NTSC acceptance workload".into());
        }
        let range = window(route.frames.try_into()?, first, frames)?;
        let (rom, script) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        let content = Content::Bytes(&rom);
        let mut row = observe(content, &script, range)?;
        // The pinned SDK exposes verification via bench::run only. Discard
        // its timing summary, especially in the instrumented binary.
        let digest = bench::run::<Core>(&name, content, Inputs::Replay(&script))?.digest;
        row["digest"] = digest.into();
        row["name"] = name.into();
        row["content_id"] = route.content_id.into();
        row["recording_checksum"] = route.recording_checksum.into();
        row["first"] = first.into();
        serde_json::to_writer(&mut out, &row)?;
        writeln!(out)?;
    }
    Ok(())
}

#[test]
fn windows_use_absolute_one_based_frames() {
    assert_eq!(window(10, 1, None).unwrap(), 0..10);
    assert_eq!(window(10, 3, Some(4)).unwrap(), 2..6);
    assert_eq!(window(10, 10, None).unwrap(), 9..10);
    for (first, frames) in [
        (0, None),
        (11, None),
        (9, Some(3)),
        (1, Some(0)),
        (2, Some(usize::MAX)),
    ] {
        assert!(window(10, first, frames).is_err());
    }
}

#[cfg(test)]
fn nrom_probe(program: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    rom[16..16 + program.len()].copy_from_slice(program);
    rom[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

#[test]
fn observes_only_the_selected_frames() {
    // Original NROM probe: turn on rendering, DMA one RAM page, then self-jump.
    let program = [
        0x78, // SEI
        0xa9, 0x1e, 0x8d, 0x01, 0x20, // Enable rendering.
        0x8d, 0x00, 0x02, // Put one sprite at Y=30 (the rest are off screen).
        0xa9, 0x02, 0x8d, 0x14, 0x40, // DMA from page 2.
        0x4c, 0x0e, 0x80, // Self-jump.
    ];
    let rom = nrom_probe(&program);
    let content = Content::Bytes(&rom);
    let script = [Frame::default(); 6];
    let selected = observe(content, &script, 3..6).unwrap();
    #[cfg(not(feature = "profile"))]
    {
        let ns = selected["ns"].as_array().unwrap();
        assert_eq!(ns.len(), 3);
        assert!(ns.iter().all(|n| n.as_u64().unwrap() > 0));
        assert!(selected.get("counters").is_none());
    }
    #[cfg(feature = "profile")]
    {
        let full = observe(content, &script, 0..6).unwrap();
        let full = full["counters"].as_object().unwrap();
        let counts = selected["counters"].as_object().unwrap();
        assert!(selected.get("ns").is_none());
        assert_eq!(full.len(), counts.len());
        for (name, series) in counts {
            assert_eq!(
                series.as_array().unwrap(),
                &full[name].as_array().unwrap()[3..]
            );
        }
        assert_eq!(full["dma.oam_transfers"], json!([1, 0, 0, 0, 0, 0]));
        assert_eq!(full["dma.oam_bulk_transfers"], full["dma.oam_transfers"]);
        assert_eq!(counts["dma.dmc_bytes"], json!([0, 0, 0]));
        assert_eq!(counts["dist.cpu.opcode_fetch.bus"], json!([0, 0, 0]));
        assert_eq!(counts["ppu.progressive_tiles"], json!([0, 0, 0]));
        // Two warm-up frames, then a full cropped conversion; static rows are reused.
        assert_eq!(full["ppu.rgb_converted_rows"], json!([0, 0, 224, 0, 0, 0]));
        for i in 0..3 {
            let n = |name: &str| counts[name][i].as_u64().unwrap();
            assert!(n("dist.cpu.opcode_fetch.window") > 0);
            assert!(n("cpu.idle_batches") > 0);
            assert!(n("cpu.idle_cycles") > 0);
            assert!(n("cpu.idle_cycles") < n("scheduler.cpu_cycles"));
            assert!(n("dist.ppu.background_row.reuse") > 0);
            assert_eq!(
                n("dist.ppu.background_row.reuse")
                    + n("dist.ppu.background_row.build")
                    + n("dist.ppu.background_row.fallback"),
                240
            );
            assert!(n("ppu.sprite_pattern_rows") > 0);
            assert!(n("apu.hooks") > 0);
            assert!(n("apu.mix_runs") > 0);
            assert!((3..=5).contains(&n("apu.sequencer_steps")));
            assert!((790..=810).contains(&n("apu.stereo_samples")));
        }
    }
}

#[cfg(feature = "profile")]
#[test]
fn counts_dmc_dma_bus_fetches_and_progressive_tiles() {
    let rom = nrom_probe(&[
        0x78, // SEI
        0xa9, 0x10, 0x8d, 0x01, 0x20, // Sprites only: no background row cache.
        0xa9, 0x00, 0x8d, 0x10, 0x40, // DMC: no loop or IRQ.
        0x8d, 0x12, 0x40, 0x8d, 0x13, 0x40, // Play one byte from $C000.
        0xa9, 0x10, 0x8d, 0x15, 0x40, // Start DMC.
        0xa9, 0x4c, 0x85, 0x00, // Install JMP $0000 in CPU RAM.
        0xa9, 0x00, 0x85, 0x01, 0x85, 0x02, 0x4c, 0x00, 0x00, // Execute from RAM.
    ]);
    let row = observe(Content::Bytes(&rom), &[Frame::default(); 4], 0..4).unwrap();
    let counts = &row["counters"];
    assert_eq!(counts["dma.dmc_bytes"], json!([1, 0, 0, 0]));
    assert!(counts["dist.cpu.opcode_fetch.bus"][3].as_u64().unwrap() > 0);
    assert_eq!(counts["dist.cpu.opcode_fetch.window"][3], 0);
    assert!(counts["ppu.progressive_tiles"][3].as_u64().unwrap() > 0);
    assert_eq!(counts["dist.ppu.background_row.fallback"][3], 240);
}
