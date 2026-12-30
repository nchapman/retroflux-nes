use super::*;
use diagnostics::{MAX_JSON, fixture};
use retroflux_test_host::workload::Limits;
use std::fs;

#[test]
fn final_input_reaches_each_machine_and_combined_totals_omit_paths() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture(dir.path());
    // Mix legacy and current exports to check the effective options in the report.
    data["cases"][0]["candidate_options"] = json!(["retroflux_nes_audio=reference"]);
    let input = data.to_string();
    let report = report(input.as_bytes()).unwrap();
    assert!(!report.to_string().contains("fixture."));
    let routes = report["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 157);
    assert_eq!(report["defaults"]["retroflux_nes_audio"], "bandlimited");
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
        assert_eq!(
            route["candidate_options"],
            json!(["retroflux_nes_audio=reference"])
        );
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
    assert!(
        workload::read(
            &mut stream,
            PROJECT,
            Limits {
                max_json: 4,
                ..LIMITS
            }
        )
        .is_err()
    );
    assert_eq!(stream, b"678");
    let dir = tempfile::tempdir().unwrap();
    let input = fixture(dir.path()).to_string();
    assert!(
        workload::read(
            input.as_bytes(),
            PROJECT,
            Limits {
                max_json: input.len() as u64,
                ..LIMITS
            }
        )
        .is_ok()
    );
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
        ("frames", json!(LIMITS.max_frames)),
        ("candidate_options", json!(["other=1"])),
        (
            "candidate_options",
            json!(["retroflux_nes_audio=bandlimited"]),
        ),
        (
            "candidate_options",
            json!(["retroflux_nes_audio=reference", "other=1"]),
        ),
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
        let mut bad = data.clone();
        bad["cases"][0][key] = value;
        assert!(
            workload(bad.to_string().as_bytes())
                .and_then(|rows| replay(&rows[0]))
                .is_err(),
            "{key}"
        );
    }
    let rows = workload(data.to_string().as_bytes()).unwrap();
    assert!(replay(&rows[0]).is_ok());
    fs::write(original["content"].as_str().unwrap(), b"replaced").unwrap();
    assert!(replay(&rows[0]).is_err());
}

#[test]
fn replay_requires_the_exported_zstd_member_and_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = fixture(dir.path());
    let rom = fs::read(dir.path().join("fixture.nes")).unwrap();
    let path = dir.path().join("fixture.nes.zst");
    // Single-segment Zstandard frame with one final raw block.
    let size = u32::try_from(rom.len()).unwrap();
    let mut frame = b"\x28\xb5\x2f\xfd\xa0".to_vec();
    frame.extend(size.to_le_bytes());
    frame.extend(&((size << 3) | 1).to_le_bytes()[..3]);
    frame.extend(rom);
    fs::write(&path, &frame).unwrap();
    data["cases"][0]["content"] = json!(path);
    data["cases"][0]["zip_member"] = json!("fixture.nes");
    let rows = workload(data.to_string().as_bytes()).unwrap();
    assert!(replay(&rows[0]).is_ok());
    data["cases"][0]["zip_member"] = json!("Fixture.nes");
    let renamed = workload(data.to_string().as_bytes()).unwrap();
    assert!(replay(&renamed[0]).is_err());
    *frame.last_mut().unwrap() ^= 1;
    fs::write(&path, frame).unwrap();
    assert!(replay(&rows[0]).is_err());
}
