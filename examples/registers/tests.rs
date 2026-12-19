use super::*;
use retroflux_recording::Recording;
use std::path::Path;

fn fixture(dir: &Path) -> Value {
    let mut rom = vec![0; 16 + 0x4000];
    rom[..5].copy_from_slice(b"NES\x1a\x01");
    let code = [
        0xa9, 1, 0x8d, 0x16, 0x40, // strobe both pads
        0xa9, 0, 0x8d, 0x16, 0x40, 0xad, 0x17, 0x40, // read A on port two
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
    let cases:Vec<_> = roster().unwrap().into_iter().map(|(suite,name)|json!({
        "suite":suite, "group":"acceptance", "mode":MODE, "id":name,
        "content":content, "zip_member":null, "content_id":blake3::Hash::from(id).to_string(),
        "recording":recording,"encoding":movie.encoding(),
        "recording_checksum":blake3::Hash::from(movie.checksum).to_string(),
        "frames":movie.frames, "candidate_options":[]
    })).collect();
    json!({"schema":"retroflux.workload.v1","project":PROJECT,"cases":cases})
}

#[test]
fn final_input_reaches_each_machine_and_combined_totals_omit_paths() {
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path()).to_string();
    let report = report(input.as_bytes()).unwrap();
    assert!(!report.to_string().contains("fixture."));
    let routes = report["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 57);
    let reads = |entry: &Value| {
        entry["registers"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["address"] == 0x4017)
            .unwrap()["reads"]
            .clone()
    };
    let mut sum = 0;
    for route in routes {
        let r = reads(route);
        for mask in ["seen_zero", "seen_one"] {
            assert_eq!(r[mask].as_u64().unwrap() & 1, 1);
        }
        sum += r["count"].as_u64().unwrap();
    }
    assert_eq!(reads(&report["io"])["count"], sum);
}

#[test]
fn bounded_reads_reject_growth_past_the_limit() {
    let mut stream = &b"12345678"[..];
    assert!(read_bounded(&mut stream, 4).is_err());
    assert_eq!(stream, b"678");
    assert_eq!(read_bounded(stream, 3).unwrap(), b"678");
}

#[test]
fn rejects_partial_duplicate_and_unsupported_workloads() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture(dir.path());
    assert!(workload(&vec![b' '; MAX_JSON as usize + 1][..]).is_err());
    for (key, value) in [
        ("group", json!("diagnostics")),
        ("mode", json!("unknown")),
        ("frames", json!(0)),
        ("frames", json!(500_000)),
        ("candidate_options", json!(["other=1"])),
    ] {
        let mut bad = data.clone();
        bad["cases"][0][key] = value;
        assert!(workload(bad.to_string().as_bytes()).is_err(), "{key}");
    }
    let last = data["cases"].as_array_mut().unwrap().pop().unwrap();
    assert!(workload(data.to_string().as_bytes()).is_err());
    data["cases"][0] = last.clone();
    data["cases"].as_array_mut().unwrap().push(last);
    assert!(workload(data.to_string().as_bytes()).is_err());
}

#[test]
fn rechecks_open_files_against_exported_identities() {
    let dir = tempfile::tempdir().unwrap();
    let data = fixture(dir.path());
    let original = &data["cases"][0];
    for (key, value) in [
        ("content_id", json!("0".repeat(64))),
        ("recording_checksum", json!("0".repeat(64))),
        ("frames", json!(1)),
        ("encoding", json!("raw")),
        ("zip_member", json!("absent")),
    ] {
        let mut bad = original.clone();
        bad[key] = value;
        assert!(
            replay(&serde_json::from_value(bad).unwrap()).is_err(),
            "{key}"
        );
    }
    let row: Route = serde_json::from_value(original.clone()).unwrap();
    fs::write(&row.content, b"replaced").unwrap();
    assert!(replay(&row).is_err());
}
