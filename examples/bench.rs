//! Native SDK throughput, not a hardware correctness test. See tools/bench_compare.py.
use native_retroflux_nes::Core;
use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::{self, Limits},
};

/// NROM with CHR RAM: select rendering, increment zero page.
fn probe(mask: u8) -> Vec<u8> {
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    let code = [
        0x78, // SEI
        0xa9, mask, 0x8d, 0x01, 0x20, // LDA #mask; STA $2001
        0xe6, 0x00, // INC $00
        0x4c, 0x06, 0x80, // JMP $8006
    ];
    rom[16..16 + code.len()].copy_from_slice(&code);
    rom[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn main() -> Result<(), CoreError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        for (name, mask) in [("nrom/render", 0x1e), ("nrom/blank", 0)] {
            let inputs = Inputs::Synthetic {
                warmup: 30,
                frames: 600,
            };
            bench::run::<Core>(name, Content::Bytes(&probe(mask)), inputs)?.print()?;
        }
        return Ok(());
    }
    if args != ["--workload"] {
        return Err("usage: bench [--workload]".into());
    }
    let limits = Limits {
        max_json: 256 * 1024,
        max_file: 64 << 20,
        max_content: 64 << 20,
        max_frames: 500_000,
    };
    let routes = workload::read(std::io::stdin().lock(), env!("CARGO_PKG_NAME"), limits)?;
    for route in routes {
        if route.mode != "ntsc" {
            return Err("expected NTSC workload".into());
        }
        let (rom, frames) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        bench::run::<Core>(&name, Content::Bytes(&rom), Inputs::Replay(&frames))?.print()?;
    }
    Ok(())
}

#[test]
fn synthetic_cases_have_distinct_repeatable_digests() {
    let digest = |mask| {
        bench::run::<Core>(
            "probe",
            Content::Bytes(&probe(mask)),
            Inputs::Synthetic {
                warmup: 1,
                frames: 4,
            },
        )
        .unwrap()
        .digest
    };
    let rendered = digest(0x1e);
    assert_eq!(rendered, digest(0x1e));
    assert_ne!(rendered, digest(0));
}
