//! Replay one trusted Lab route through a one-based step, watching one RAM byte.
mod compat;
mod diagnostics;

use native_retroflux_nes::Core;
use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, InspectMemory, Step};
use retroflux_test_host::TestHost;
use retroflux_trace::watch::Watch;
use serde_json::{Value, json};
use std::io::{self, Read, Write};

fn report(input: impl Read, offset: u64, through: u64) -> Result<Value, CoreError> {
    let routes = compat::read(input, diagnostics::LIMITS)?;
    let [route] = routes.as_slice() else {
        return Err("select exactly one route".into());
    };
    const INVALID_ROUTE: &str = "expected an NTSC acceptance route";
    let (_, _, plan) = diagnostics::PLANS
        .iter()
        .find(|&&(suite, mode, _)| route.suite == suite && route.mode == mode)
        .ok_or(INVALID_ROUTE)?;
    let plan: Value = serde_json::from_str(plan)?;
    if route.group != "acceptance"
        || !plan["cases"]
            .as_array()
            .is_some_and(|cases| cases.iter().any(|case| case["id"] == route.id))
    {
        return Err(INVALID_ROUTE.into());
    }
    if !(1..=route.frames).contains(&through) {
        return Err("through frame outside recording".into());
    }
    let (rom, mut movie) = route.open_member(retroflux_libretro::read_archive_member_exact)?;
    let mut player = TestHost::<Core>::load_counting(compat::load(&rom))?;
    let target = player
        .session()
        .regions()
        .iter()
        .find(|region| region.name == "cpu-ram")
        .and_then(|region| region.location(offset))
        .ok_or("expected physical RAM offset 0..2047")?;
    let mut watch = Watch::new(target);
    for _ in 0..through {
        let mut input = Frame(movie.read_frame()?);
        let (session, mut host) = player.parts_with_input(&mut input);
        if session.step_observed(&mut host, &mut watch)? != Step::Continue {
            return Err("unexpected core shutdown".into());
        }
    }
    Ok(json!({
        "project": diagnostics::PROJECT, "suite":route.suite, "id":route.id, "mode":route.mode,
        "content_id":route.content_id, "recording_checksum":route.recording_checksum,
        "scope":"committed cpu-ram stores at $0000-$1fff", "value":player.session().peek(target), "watch":watch.report()
    }))
}

fn main() -> Result<(), CoreError> {
    const USAGE: &str = "usage: watch OFFSET THROUGH_FRAME < workload.json";
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [offset, through] = args.as_slice() else {
        return Err(USAGE.into());
    };
    let offset = offset.to_str().ok_or(USAGE)?;
    let through = through.to_str().ok_or(USAGE)?;
    let offset = match offset.strip_prefix("0x") {
        Some(hex) => u64::from_str_radix(hex, 16)?,
        None => offset.parse()?,
    };
    let result = report(io::stdin().lock(), offset, through.parse()?)?;
    let mut out = io::stdout().lock();
    writeln!(out, "{result}")?;
    out.flush()?;
    Ok(())
}

#[test]
fn selects_one_route_checks_bounds_and_stops_at_requested_input() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = diagnostics::fixture(dir.path());
    assert!(report(data.to_string().as_bytes(), 0x12, 1).is_err());
    data["cases"].as_array_mut().unwrap().truncate(1);
    let input = data.to_string();
    for (offset, through) in [(0x800, 1), (0, 0), (0, 3)] {
        assert!(report(input.as_bytes(), offset, through).is_err());
    }
    for frame in [1, 2] {
        let result = report(input.as_bytes(), 0x12, frame).unwrap();
        assert_eq!(result["watch"]["frames"], frame);
        assert_eq!(result["watch"]["last_store"]["pc"], 0x800d);
        assert_eq!(result["value"].as_u64().unwrap() & 1, frame - 1);
        assert!(!result.to_string().contains("fixture."));
    }
    data["cases"][0]["candidate_options"] = json!(["other=1"]);
    assert!(report(data.to_string().as_bytes(), 0x12, 1).is_err());
    data["cases"][0]["candidate_options"] = json!(["retroflux_nes_audio=reference"]);
    assert!(report(data.to_string().as_bytes(), 0x12, 1).is_ok());
    data["cases"][0]["recording_checksum"] = json!("0".repeat(64));
    assert!(report(data.to_string().as_bytes(), 0x12, 1).is_err());
}

#[test]
fn repeated_queries_need_the_store_count_before_the_checkpoint() {
    use retroflux_sdk::{Content, Location};
    use retroflux_test_host::seek::{Limits, SeekIndex};

    let dir = tempfile::tempdir().unwrap();
    let mut data = diagnostics::fixture(dir.path());
    data["cases"].as_array_mut().unwrap().truncate(1);
    let input = data.to_string();
    let rom = std::fs::read(dir.path().join("fixture.nes")).unwrap();
    let mut index = SeekIndex::<Core>::build(
        &dir.path().join("fixture.rfr"),
        Content::Bytes(&rom),
        compat::OPTIONS,
        Limits {
            interval: 1,
            ..Limits::default()
        },
    )
    .unwrap();
    let target = Location {
        region: "cpu-ram",
        offset: 0x12,
    };
    for end in [2, 1, 2] {
        let cold = report(input.as_bytes(), target.offset, end as u64).unwrap();
        let mut full = Watch::new(target);
        let hit = index.observe(1, end, &mut full).unwrap();
        assert_eq!(hit.skipped, 0);
        assert_eq!(full.report(), cold["watch"]);
        assert_eq!(hit.diagnostic.system_ram[0x12], cold["value"]);
    }

    // Same final RAM byte, but the store ordinal restarts after restore.
    let mut tail = Watch::new(target);
    let hit = index.observe(2, 2, &mut tail).unwrap();
    assert_eq!(hit.skipped, 1);
    let cold = report(input.as_bytes(), target.offset, 2).unwrap();
    assert_eq!(hit.diagnostic.system_ram[0x12], cold["value"]);
    assert!(
        tail.last_store().unwrap().index < cold["watch"]["last_store"]["index"].as_u64().unwrap()
    );
}

#[test]
fn rejects_an_unlisted_case_even_with_valid_content_and_recording() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = diagnostics::fixture(dir.path());
    data["cases"].as_array_mut().unwrap().truncate(1);
    data["cases"][0]["id"] = json!("unlisted-case");
    let error = report(data.to_string().as_bytes(), 0x12, 1).unwrap_err();
    assert!(error.to_string().contains("acceptance route"));
}
