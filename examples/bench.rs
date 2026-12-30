//! Native SDK throughput, not a hardware correctness test. See `mise run bench:compare`.
#[path = "compat/bench.rs"]
mod benchmark;
mod compat;
use benchmark::Reference;
use retroflux_sdk::{Content, CoreError};
use retroflux_test_host::{
    bench::{self, Inputs},
    workload::Limits,
};

/// NROM with CHR RAM and reset at $8000.
fn nrom(code: &[u8]) -> Vec<u8> {
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    rom[16..16 + code.len()].copy_from_slice(code);
    rom[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    rom
}

fn probe(mask: u8) -> Vec<u8> {
    nrom(&[
        0x78, // SEI
        0xa9, mask, 0x8d, 0x01, 0x20, // LDA #mask; STA $2001
        0xe6, 0x00, // INC $00
        0x4c, 0x06, 0x80, // JMP $8006
    ])
}

fn cpu_probe() -> Vec<u8> {
    nrom(&[
        0x78, // SEI
        0xa2, 0x00, // LDX #0
        0xfe, 0x00, 0x02, // $8003: INC $0200,X
        0xbd, 0x00, 0x02, // LDA $0200,X
        0x49, 0x5a, // EOR #$5A
        0x9d, 0x00, 0x03, // STA $0300,X
        0xe8, // INX
        0xd0, 0xf2, // BNE $8003
        0x4c, 0x03, 0x80, // JMP $8003 on wrap
    ])
}

fn main() -> Result<(), CoreError> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        for (name, rom) in [
            ("nrom/render", probe(0x1e)),
            ("nrom/blank", probe(0)),
            ("nrom/cpu-indexed", cpu_probe()),
        ] {
            let inputs = Inputs::Synthetic {
                warmup: 30,
                frames: 600,
            };
            bench::run::<Reference>(name, Content::Bytes(&rom), inputs)?.print()?;
        }
        return Ok(());
    }
    if args != ["--workload"] {
        return Err("usage: bench [--workload]".into());
    }
    let limits = Limits {
        max_json: 512 * 1024,
        max_file: 64 << 20,
        max_content: 64 << 20,
        max_frames: 750_000,
    };
    let routes = compat::read(std::io::stdin().lock(), limits)?;
    for route in routes {
        if route.mode != "ntsc" {
            return Err("expected NTSC workload".into());
        }
        let (rom, frames) =
            route.load(|path| retroflux_libretro::read_archive_member(path, &[]))?;
        let name = format!("{}/{}", route.suite, route.id);
        bench::run::<Reference>(&name, Content::Bytes(&rom), Inputs::Replay(&frames))?.print()?;
    }
    Ok(())
}

#[test]
fn synthetic_cases_have_distinct_repeatable_digests() {
    let digest = |mask| {
        bench::run::<Reference>(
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

#[test]
fn benchmark_uses_reference_state_and_battery() {
    use native_retroflux_nes::Core;
    use retroflux_test_host::TestHost;

    let mut rom = probe(0x1e);
    rom[6] = 2; // Battery-backed PRG RAM.
    let content = Content::Bytes(&rom);
    let mut bench = TestHost::<Reference>::load(content).unwrap();
    let mut configured =
        TestHost::<Core>::load_with_options(content, &[("retroflux_nes_audio", "reference")])
            .unwrap();
    assert_eq!(bench.session().battery().len(), 8192);
    bench.run_frames(4).unwrap();
    configured.run_frames(4).unwrap();
    assert_eq!(
        bench.capture_state().unwrap(),
        configured.capture_state().unwrap()
    );
}

#[test]
fn indexed_loop_keeps_updating_both_pages() {
    use native_retroflux_nes::Core;
    use retroflux_test_host::TestHost;

    let mut host = TestHost::<Core>::load(Content::Bytes(&cpu_probe())).unwrap();
    host.run_frames(2).unwrap();
    let before = host.session().system_ram()[0x200..0x300].to_vec();
    host.run_frames(1).unwrap();
    let ram = host.session().system_ram();
    let counters = &ram[0x200..0x300];
    assert!(counters.iter().zip(before).all(|(&now, old)| now != old));
    // A frame can end between the INC and STA for one index.
    let pending = counters
        .iter()
        .zip(&ram[0x300..0x400])
        .filter(|(a, b)| **a ^ 0x5a != **b)
        .count();
    assert!(pending <= 1);
}
