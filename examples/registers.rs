//! Read a complete, private acceptance workload from pinned Lab.

mod archive;

use std::io::{self, Read, Write};

use native_retroflux_nes::{
    Core,
    registers::{self, Rows},
};
use retroflux_core::{Host, Session};
use retroflux_recording::Frame;
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession, Step};
use retroflux_test_host::workload::{self, Route};
use retroflux_test_host::{AudioCount, LatestAv, VideoCount};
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
    let (rom, mut movie) = row.open(|path| archive::read(path, LIMITS.max_content))?;
    let mut session =
        NativeSession::<Core>::load_with_options(Content::Bytes(&rom), compat::OPTIONS)?;
    let mut video = VideoCount::default();
    let mut audio = AudioCount::default();
    let mut av = LatestAv::default();
    let (result, rows) = registers::capture(|| -> Result<(), CoreError> {
        for _ in 0..movie.frames() {
            let mut input = Frame(movie.read_frame()?);
            let mut host = Host {
                input: &mut input,
                video: &mut video,
                audio: &mut audio,
                av: &mut av,
            };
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
