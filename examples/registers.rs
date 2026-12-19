//! Read a complete, private acceptance workload from pinned Lab.

use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Read, Write};
use std::path::PathBuf;

use native_retroflux_nes::{
    Core,
    registers::{self, Access, Rows},
};
use retroflux_core::{Host, Session};
use retroflux_recording::{Frame, Replay, content_id};
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession, Step};
use retroflux_test_host::{AudioCount, LatestAv, VideoCount};
use serde::Deserialize;
use serde_json::{Value, json};

const PROJECT: &str = env!("CARGO_PKG_NAME");
const MODE: &str = "ntsc";
const PLANS: &[(&str, &str)] = &[
    (
        "ntsc",
        include_str!("../suites/gameplay/acceptance/ntsc.json"),
    ),
    (
        "tas",
        include_str!("../suites/gameplay/acceptance/tas.json"),
    ),
];
const RANGES: [[u32; 2]; 2] = [[0x2000, 0x2007], [0x4000, 0x4017]];
const MAX_JSON: u64 = 256 * 1024;
const MAX_FILE: u64 = 64 * 1024 * 1024;

#[derive(Deserialize)]
struct Workload {
    schema: String,
    project: String,
    cases: Vec<Route>,
}

#[derive(Deserialize)]
struct Route {
    suite: String,
    group: String,
    mode: String,
    id: String,
    content: PathBuf,
    zip_member: Option<String>,
    content_id: String,
    recording: PathBuf,
    encoding: String,
    recording_checksum: String,
    frames: u64,
    candidate_options: Vec<String>,
}

// Only Lab authenticates private locks. Independently check the complete
// public roster so a filtered workload cannot stand in for acceptance.
fn roster() -> Result<BTreeSet<(&'static str, String)>, CoreError> {
    #[derive(Deserialize)]
    struct Plan {
        cases: Vec<Case>,
    }
    #[derive(Deserialize)]
    struct Case {
        id: String,
    }
    let mut expected = BTreeSet::new();
    for &(suite, plan) in PLANS {
        for case in serde_json::from_str::<Plan>(plan)?.cases {
            expected.insert((suite, case.id));
        }
    }
    Ok(expected)
}

fn read_bounded(input: impl Read, limit: u64) -> Result<Vec<u8>, CoreError> {
    let mut bytes = Vec::new();
    input.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err("input exceeds size limit".into());
    }
    Ok(bytes)
}

fn workload(input: impl Read) -> Result<Vec<Route>, CoreError> {
    let bytes = read_bounded(input, MAX_JSON)?;
    let data: Workload = serde_json::from_slice(&bytes)?;
    if data.project != PROJECT || data.schema != "retroflux.workload.v1" {
        return Err("unexpected project or workload schema".into());
    }
    let mut expected = roster()?;
    let mut budget = 500_000;
    for row in &data.cases {
        if row.group != "acceptance"
            || row.mode != MODE
            || !row.candidate_options.is_empty()
            || !expected.remove(&(row.suite.as_str(), row.id.clone()))
            || !(1..=budget).contains(&row.frames)
        {
            return Err("invalid, duplicate, unsupported or over-budget acceptance route".into());
        }
        budget -= row.frames;
    }
    if !expected.is_empty() {
        return Err("incomplete acceptance workload".into());
    }
    Ok(data.cases)
}

fn replay(row: &Route) -> Result<Rows, CoreError> {
    for path in [&row.content, &row.recording] {
        let meta = fs::metadata(path)?;
        if !meta.is_file() || meta.len() > MAX_FILE {
            return Err("expected a regular file up to 64 MiB".into());
        }
    }
    let rom = if let Some(member) = &row.zip_member {
        let (name, data) = retroflux_libretro::read_zip_member(&row.content, &[])?;
        if &name != member || data.len() as u64 > MAX_FILE {
            return Err("ZIP member changed or too large".into());
        }
        data
    } else {
        read_bounded(fs::File::open(&row.content)?, MAX_FILE)?
    };
    let mut movie = Replay::open(&row.recording)?;
    let id = content_id(Some(rom.as_slice()))?;
    movie.check_content(id)?;
    if blake3::Hash::from(id).to_string() != row.content_id
        || blake3::Hash::from(movie.checksum).to_string() != row.recording_checksum
        || movie.encoding() != row.encoding
        || movie.frames != row.frames
    {
        return Err("inputs changed since Lab verification".into());
    }

    let mut session = NativeSession::<Core>::load(Content::Bytes(&rom))?;
    let mut video = VideoCount::default();
    let mut audio = AudioCount::default();
    let mut av = LatestAv::default();
    let (result, rows) = registers::capture(|| -> Result<(), CoreError> {
        for _ in 0..movie.frames {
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

fn rows_json(rows: &Rows) -> Vec<Value> {
    let access =
        |a: &Access| json!({"count":a.count,"seen_zero":a.seen_zero,"seen_one":a.seen_one});
    rows.iter()
        .map(|(address, r)| {
            json!({
                "address": address, "reads": access(&r.reads), "writes": access(&r.writes)
            })
        })
        .collect()
}

fn report(input: impl Read) -> Result<Value, CoreError> {
    let mut total = Rows::new();
    let mut routes = Vec::new();
    for row in workload(input)? {
        let rows = replay(&row).map_err(|e| format!("{}/{}: {e}", row.suite, row.id))?;
        for (&address, reg) in &rows {
            let all = total.entry(address).or_default();
            for (dst, src) in [(&mut all.reads, &reg.reads), (&mut all.writes, &reg.writes)] {
                dst.count += src.count;
                dst.seen_zero |= src.seen_zero;
                dst.seen_one |= src.seen_one;
            }
        }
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
