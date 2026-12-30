//! Capture one release timing or counter pass over a verified Lab workload.

use std::io::{self, BufRead, Read, Write};
use std::ops::Range;
#[cfg(not(feature = "profile"))]
use std::time::Instant;

#[path = "compat/bench.rs"]
mod benchmark;
mod compat;
use benchmark::Reference;
use native_retroflux_nes::Core;
use retroflux_core::{Host, Session};
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, NativeSession, Step};
use retroflux_test_host::{AudioCount, LatestAv, VideoCount, bench, workload::Limits};
use serde_json::{Value, json};

const LIMITS: Limits = Limits {
    max_json: 512 * 1024,
    max_file: 64 << 20,
    max_content: 64 << 20,
    max_frames: 750_000,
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

    let mut session = NativeSession::<Core>::load_with_options(content, compat::OPTIONS)?;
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

// Lab uses positional windows for ordinary passes and a two-line handshake for sampling.
fn arguments(args: &[&str]) -> Result<(usize, Option<usize>, Option<usize>), CoreError> {
    match args {
        [first] => Ok((first.parse()?, None, None)),
        [first, frames] => Ok((first.parse()?, Some(frames.parse()?), None)),
        [
            "--mode",
            "sample",
            "--first",
            first,
            "--repeat",
            repeat,
            rest @ ..,
        ] if !cfg!(feature = "profile") => {
            let frames = match rest {
                [] => None,
                ["--frames", n] => Some(n.parse()?),
                _ => return Err("expected optional --frames N".into()),
            };
            let repeat = repeat.parse()?;
            if !(1..=1000).contains(&repeat) {
                return Err("expected 1-1000 sample repetitions".into());
            }
            Ok((first.parse()?, frames, Some(repeat)))
        }
        _ => Err("expected FIRST [FRAMES] or Lab sample arguments".into()),
    }
}

#[test]
fn sample_arguments_match_lab_protocol() {
    let mut args = vec!["--mode", "sample", "--first", "2", "--repeat", "3"];
    if cfg!(feature = "profile") {
        assert!(arguments(&args).is_err());
    } else {
        assert_eq!(arguments(&args).unwrap(), (2, None, Some(3)));
        args.extend(["--frames", "4"]);
        assert_eq!(arguments(&args).unwrap(), (2, Some(4), Some(3)));
    }
    args[5] = "0";
    assert!(arguments(&args).is_err());
}

struct Player {
    session: NativeSession<Core>,
    video: VideoCount,
    audio: AudioCount,
    av: LatestAv,
}

impl Player {
    fn step(&mut self, mut input: Frame) -> Result<(), CoreError> {
        let mut host = std::hint::black_box(Host {
            input: &mut input,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        });
        if self.session.step(&mut host)? != Step::Continue {
            return Err("unexpected shutdown during sampling".into());
        }
        Ok(())
    }
}

// Lab recognizes this non-generic symbol even without a Rust demangler.
#[inline(never)]
fn profile_window(player: &mut Player, frames: &[Frame]) -> Result<(), CoreError> {
    for &frame in frames {
        player.step(frame)?;
    }
    Ok(())
}

fn sample(
    stdin: &mut impl BufRead,
    content: Content<'_>,
    frames: &[Frame],
    skip: usize,
    repeat: usize,
) -> Result<(), CoreError> {
    let mut stdout = io::stdout().lock();
    writeln!(stdout, "READY")?;
    stdout.flush()?;
    if stdin.fill_buf()?.first() != Some(&b'\n') {
        return Err("missing sampler acknowledgement".into());
    }
    for _ in 0..repeat {
        let mut player = Player {
            session: NativeSession::<Core>::load_with_options(content, compat::OPTIONS)?,
            video: VideoCount::default(),
            audio: AudioCount::default(),
            av: LatestAv::default(),
        };
        for &frame in &frames[..skip] {
            player.step(frame)?;
        }
        profile_window(&mut player, &frames[skip..])?;
    }
    writeln!(stdout, "DONE")?;
    stdout.flush()?;
    Ok(())
}

fn main() -> Result<(), CoreError> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let (first, frames, repeat) = arguments(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
    let mut stdin = io::stdin().lock();
    let routes = if repeat.is_some() {
        // Leave the sampler's acknowledgement on stdin for the READY handshake.
        let mut line = Vec::new();
        stdin
            .by_ref()
            .take(LIMITS.max_json + 1)
            .read_until(b'\n', &mut line)?;
        if line.last() != Some(&b'\n') {
            return Err("missing sample workload line".into());
        }
        let routes = compat::read(&line[..], LIMITS)?;
        if routes.len() != 1 {
            return Err("sample requires one route".into());
        }
        routes
    } else {
        compat::read(&mut stdin, LIMITS)?
    };
    for route in routes {
        if route.mode != "ntsc" || route.group != "acceptance" {
            return Err("expected NTSC acceptance workload".into());
        }
        let range = window(route.frames.try_into()?, first, frames)?;
        let (rom, script) =
            route.load(|path| retroflux_libretro::read_archive_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        let content = Content::Bytes(&rom);
        if let Some(repeat) = repeat {
            return sample(
                &mut stdin,
                content,
                &script[..range.end],
                range.start,
                repeat,
            );
        }
        let mut row = observe(content, &script, range)?;
        let digest = bench::replay_digest::<Reference>(&name, content, &script)?;
        row["digest"] = digest.into();
        row["name"] = name.into();
        row["content_id"] = route.content_id.into();
        row["recording_checksum"] = route.recording_checksum.into();
        row["first"] = first.into();
        let mut out = io::stdout().lock();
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
