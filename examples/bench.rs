//! Native SDK throughput, not a hardware correctness test. See tools/bench_compare.py.
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::{Duration, Instant};

use native_retroflux_nes::Core;
use retroflux_sdk::{Content, Step, StereoSample};
use retroflux_test_host::TestHost;

const WARMUP: usize = 30;
const FRAMES: usize = 600;

/// NROM with CHR RAM: enable background and sprites, increment zero page.
fn probe() -> Vec<u8> {
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    let code = [
        0x78, // SEI
        0xa9, 0x1e, 0x8d, 0x01, 0x20, // LDA #$1e; STA $2001
        0xe6, 0x00, // INC $00
        0x4c, 0x06, 0x80, // JMP $8006
    ];
    rom[16..16 + code.len()].copy_from_slice(&code);
    rom[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn main() {
    let rom = probe();
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    let mut elapsed = Duration::ZERO;
    let mut checksum = DefaultHasher::new();
    for step in 0..WARMUP + FRAMES {
        let start = host.audio.samples().len();
        let clock = Instant::now();
        let result = host.run_frames(1).unwrap();
        let duration = clock.elapsed();
        assert_eq!(result, Step::Continue);
        if step >= WARMUP {
            elapsed += duration;
        }
        // Include warmup output, but never time the checksum. These probes have
        // one presentation per step, so the recorder retains every image we need.
        assert_eq!(host.video.presentations(), step + 1);
        let frame = host.video.last_frame().unwrap();
        (frame.width, frame.height, frame.pitch).hash(&mut checksum);
        format!("{:?} {:?}", frame.format, host.av.changes().last()).hash(&mut checksum);
        frame.data.hash(&mut checksum);
        StereoSample::as_pairs(&host.audio.samples()[start..]).hash(&mut checksum);
    }
    assert!(!host.audio.samples().is_empty());
    println!("{FRAMES} {} {:016x}", elapsed.as_nanos(), checksum.finish());
}
