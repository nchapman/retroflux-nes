//! Shared scope for private native diagnostics.
use retroflux_test_host::workload::Limits;

pub const PROJECT: &str = env!("CARGO_PKG_NAME");
pub const MODE: &str = "ntsc";
pub const PLANS: &[(&str, &str, &str)] = &[
    (
        "ntsc",
        MODE,
        include_str!("../../suites/gameplay/acceptance/ntsc.json"),
    ),
    (
        "tas",
        MODE,
        include_str!("../../suites/gameplay/acceptance/tas.json"),
    ),
    (
        "shared-nes",
        MODE,
        include_str!("../../suites/gameplay/acceptance/shared-nes.json"),
    ),
];
pub const MAX_JSON: u64 = 512 * 1024;
pub const MAX_FILE: u64 = 64 * 1024 * 1024;

pub const LIMITS: Limits = Limits {
    max_json: MAX_JSON,
    max_file: MAX_FILE,
    max_content: MAX_FILE,
    max_frames: 750_000,
};

#[cfg(test)]
pub fn fixture(dir: &std::path::Path) -> serde_json::Value {
    use retroflux_recording::{Frame, Recording, Replay, content_id};
    use serde_json::{Value, json};
    use std::fs;
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    let code = [
        0xa9, 1, 0x8d, 0x16, 0x40, // strobe both pads
        0xa9, 0, 0x8d, 0x16, 0x40, 0xad, 0x17, 0x40, // read A on port two
        0x85, 0x12, // save read result
        0x4c, 0, 0x80,
    ];
    rom[16..16 + code.len()].copy_from_slice(&code);
    rom[16 + 0x3ffc..16 + 0x3ffe].copy_from_slice(&0x8000u16.to_le_bytes());
    let content = dir.join("fixture.nes");
    fs::write(&content, &rom).unwrap();
    let id = content_id(Some(rom.as_slice())).unwrap();
    let recording = dir.join("fixture.rfr");
    let mut writer = Recording::create(&recording, id).unwrap();
    writer.push(Frame::default()).unwrap();
    let mut last = Frame::default();
    last.0[11] = 1; // A on port 2, only on the final step
    writer.push(last).unwrap();
    writer.publish(2, |_| Ok(())).unwrap();
    let movie = Replay::open(&recording).unwrap();
    let mut cases = Vec::new();
    for &(suite, mode, plan) in PLANS {
        let plan: Value = serde_json::from_str(plan).unwrap();
        for case in plan["cases"].as_array().unwrap() {
            cases.push(json!({
                "suite":suite, "group":"acceptance", "mode":mode, "id":case["id"],
                "content":content, "zip_member":null, "content_id":blake3::Hash::from(id).to_string(),
                "recording":recording, "encoding":movie.encoding(),
                "recording_checksum":blake3::Hash::from(movie.checksum()).to_string(),
                "frames":movie.frames(), "candidate_options":[], "reference_options":{}
            }));
        }
    }
    json!({"schema":"retroflux.workload.v1","project":PROJECT,"cases":cases})
}
