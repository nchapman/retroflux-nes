//! Read a complete, private acceptance workload from pinned Lab.

use std::io::{self, Read, Write};

use native_retroflux_nes::{
    Core,
    registers::{self, Rows},
};
use retroflux_recording::Frame;
use retroflux_sdk::{CoreError, Emulator, Step};
use retroflux_test_host::TestHost;
use retroflux_test_host::workload::{self, Route};
use retroflux_trace::registers::{merge, report as rows_json};
use serde_json::{Value, json};

mod compat;
mod diagnostics;
use diagnostics::{LIMITS, PLANS, PROJECT};

const RANGES: [[u32; 2]; 2] = [[0x2000, 0x2007], [0x4000, 0x4017]];

fn workload(input: impl Read) -> Result<Vec<Route>, CoreError> {
    let routes = compat::read(input, LIMITS)?;
    workload::require_complete(&routes, "acceptance", PLANS, LIMITS.max_frames)?;
    Ok(routes)
}

fn replay(row: &Route) -> Result<Rows, CoreError> {
    let (rom, mut movie) = row.open_member(retroflux_libretro::read_archive_member_exact)?;
    let mut player = TestHost::<Core>::load_counting(compat::load(&rom))?;
    let (result, rows) = registers::capture(|| -> Result<(), CoreError> {
        for _ in 0..movie.frames() {
            let mut input = Frame(movie.read_frame()?);
            let (session, mut host) = player.parts_with_input(&mut input);
            if session.step(&mut host)? != Step::Continue {
                return Err("unexpected core shutdown".into());
            }
        }
        Ok(())
    });
    result?;
    Ok(rows)
}

fn report(input: impl Read) -> Result<Value, CoreError> {
    let mut total = Rows::new();
    let mut routes = Vec::new();
    for row in workload(input)? {
        let rows = replay(&row).map_err(|e| format!("{}/{}: {e}", row.suite, row.id))?;
        merge(&mut total, &rows);
        routes.push(json!({
            "suite":row.suite,"id":row.id,"model":row.mode,"frames":row.frames,
            "content_id":row.content_id,"recording_checksum":row.recording_checksum,
            "candidate_options":row.candidate_options,"registers":rows_json(&rows)
        }));
    }
    let defaults: serde_json::Map<_, _> = Core::OPTIONS
        .iter()
        .map(|o| (o.key.into(), json!(o.default)))
        .collect();
    Ok(json!({
        "schema":format!("{PROJECT}.register-coverage.v1"), "source":"candidate-only",
        "project":PROJECT, "group":"acceptance", "defaults":defaults,"routes":routes,
        "io":{"space":"cpu","ranges":RANGES,"registers":rows_json(&total)}
    }))
}

#[cfg(test)]
#[path = "registers/tests.rs"]
mod tests;

fn main() -> Result<(), CoreError> {
    if std::env::args_os().nth(1).is_some() {
        return Err("expected Lab workload JSON on stdin, no arguments".into());
    }
    let report = report(io::stdin().lock())?;
    let mut out = io::stdout().lock();
    writeln!(out, "{report}")?;
    out.flush()?;
    Ok(())
}
