use std::{fs, process::Command};

use pack::archive::execute_archive_export;
use pack::render::{render_in_memory, RenderFormat};
use pack::seal::command::execute_seal;
use pack::seal::manifest::Manifest;
use pack::seal::seal_to_tar_bytes;
use pack::verify::{
    execute_verify, verify_manifest_bytes, verify_manifest_members,
    verify_manifest_members_expecting, verify_tar_bytes, VerifyOutcome,
};
use serde_json::{json, Value};

fn members() -> Vec<(&'static str, &'static [u8])> {
    vec![
        ("nov.lock.json", br#"{"version":"lock.v0","rows":5}"#),
        (
            "rvl.report.json",
            br#"{"version":"rvl.v0","outcome":"NO_REAL_CHANGE","counts":{"rows_old":1,"rows_new":1,"rows_aligned":1},"contributors":[]}"#,
        ),
    ]
}

#[derive(Clone, Debug)]
struct TestTarEntry {
    path: String,
    bytes: Vec<u8>,
}

fn base_tar_entries() -> Vec<TestTarEntry> {
    tar_entries(&seal_to_tar_bytes(&members(), "2026-01-15T10:30:00Z", None).unwrap())
}

fn tar_entries(tar: &[u8]) -> Vec<TestTarEntry> {
    const BLOCK: usize = 512;
    let mut offset = 0;
    let mut entries = Vec::new();
    loop {
        let header = &tar[offset..offset + BLOCK];
        offset += BLOCK;
        if header.iter().all(|byte| *byte == 0) {
            assert!(tar[offset..offset + BLOCK].iter().all(|byte| *byte == 0));
            break;
        }
        let name_end = header[..100]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(100);
        let prefix_end = header[345..500]
            .iter()
            .position(|byte| *byte == 0)
            .unwrap_or(155);
        let name = std::str::from_utf8(&header[..name_end]).unwrap();
        let prefix = std::str::from_utf8(&header[345..345 + prefix_end]).unwrap();
        let path = if prefix.is_empty() {
            name.to_owned()
        } else {
            format!("{prefix}/{name}")
        };
        let size_end = header[124..136]
            .iter()
            .position(|byte| *byte == 0 || *byte == b' ')
            .unwrap_or(12);
        let size = usize::from_str_radix(
            std::str::from_utf8(&header[124..124 + size_end])
                .unwrap()
                .trim(),
            8,
        )
        .unwrap();
        entries.push(TestTarEntry {
            path,
            bytes: tar[offset..offset + size].to_vec(),
        });
        offset += size;
        offset += (BLOCK - (size % BLOCK)) % BLOCK;
    }
    entries
}

/// A small deterministic ustar writer for malformed-archive fixtures. It intentionally mirrors
/// only the fixed-size format accepted by pack's decoder; production archive code is not reused so
/// these tests can plant duplicate and unsafe paths that the public seal API refuses to create.
fn encode_test_tar(entries: &[TestTarEntry]) -> Vec<u8> {
    const BLOCK: usize = 512;
    let mut output = Vec::new();
    for entry in entries {
        assert!(
            entry.path.len() <= 100,
            "test path must fit ustar name field"
        );
        let mut header = [0u8; BLOCK];
        header[..entry.path.len()].copy_from_slice(entry.path.as_bytes());
        header[100..108].copy_from_slice(b"0000644\0");
        header[108..116].copy_from_slice(b"0000000\0");
        header[116..124].copy_from_slice(b"0000000\0");
        let size = format!("{:011o}\0", entry.bytes.len());
        header[124..136].copy_from_slice(size.as_bytes());
        header[136..148].copy_from_slice(b"00000000000\0");
        header[148..156].fill(b' ');
        header[156] = b'0';
        header[257..263].copy_from_slice(b"ustar\0");
        header[263..265].copy_from_slice(b"00");
        let checksum = header.iter().map(|byte| u64::from(*byte)).sum::<u64>();
        let checksum = format!("{:06o}\0 ", checksum);
        header[148..156].copy_from_slice(checksum.as_bytes());
        output.extend_from_slice(&header);
        output.extend_from_slice(&entry.bytes);
        output.resize(
            output.len() + (BLOCK - (entry.bytes.len() % BLOCK)) % BLOCK,
            0,
        );
    }
    output.extend_from_slice(&[0; BLOCK * 2]);
    output
}

fn write_pack_dir(entries: &[TestTarEntry]) -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for entry in entries {
        assert!(
            !entry.path.starts_with('/') && !entry.path.split('/').any(|part| part == ".."),
            "native directory fixtures must use representable paths"
        );
        let path = root.path().join(&entry.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, &entry.bytes).unwrap();
    }
    root
}

fn native_verify(entries: &[TestTarEntry]) -> (Value, i32) {
    let root = write_pack_dir(entries);
    let output = Command::new(env!("CARGO_BIN_EXE_pack"))
        .args([
            "verify",
            root.path().to_str().unwrap(),
            "--json",
            "--no-witness",
        ])
        .output()
        .unwrap();
    let report = match serde_json::from_slice(&output.stdout) {
        Ok(report) => report,
        Err(error) => {
            return (
                json!({
                    "__native_verify_parse_error": format!(
                        "{error}: {}",
                        String::from_utf8_lossy(&output.stdout)
                    )
                }),
                output.status.code().unwrap_or(2),
            );
        }
    };
    (report, output.status.code().unwrap())
}

fn memory_verify(tar: &[u8]) -> (Value, i32) {
    let report = verify_tar_bytes(tar);
    let code = match report.outcome {
        VerifyOutcome::OK => 0,
        VerifyOutcome::INVALID => 1,
        VerifyOutcome::REFUSAL => 2,
    };
    (serde_json::from_str(&report.to_json()).unwrap(), code)
}

fn assert_verify_parity(name: &str, tar: &[u8], native_entries: &[TestTarEntry]) {
    let (memory, memory_code) = memory_verify(tar);
    let (native, native_code) = native_verify(native_entries);
    assert_eq!(memory_code, native_code, "{name}: exit code differs");
    assert_eq!(
        memory["outcome"], native["outcome"],
        "{name}: outcome differs"
    );
    assert_eq!(
        memory["invalid"], native["invalid"],
        "{name}: findings differ"
    );
    assert_eq!(
        memory["refusal"], native["refusal"],
        "{name}: refusal differs"
    );
    assert_eq!(memory, native, "{name}: verify report JSON differs");
}

fn replace_entry(entries: &mut [TestTarEntry], path: &str, bytes: Vec<u8>) {
    let entry = entries.iter_mut().find(|entry| entry.path == path).unwrap();
    entry.bytes = bytes;
}

fn manifest_bytes(entries: &[TestTarEntry]) -> Value {
    let manifest = entries
        .iter()
        .find(|entry| entry.path == "manifest.json")
        .unwrap();
    serde_json::from_slice(&manifest.bytes).unwrap()
}

fn set_manifest(entries: &mut [TestTarEntry], manifest: Value) {
    replace_entry(
        entries,
        "manifest.json",
        serde_json::to_vec(&manifest).unwrap(),
    );
}

#[test]
fn loose_manifest_bytes_match_cli_with_and_without_pins() {
    let base = base_tar_entries();
    let pack_id = manifest_bytes(&base)["pack_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let other_id = format!("sha256:{}", "0".repeat(64));
    for (case, pin, outcome) in [
        ("valid", None, "OK"),
        ("valid", Some(pack_id.as_str()), "OK"),
        ("valid", Some(other_id.as_str()), "INVALID"),
        ("tamper", None, "INVALID"),
        ("extra", None, "INVALID"),
        ("missing", None, "INVALID"),
        ("malformed", None, "REFUSAL"),
        ("invalid UTF-8", None, "REFUSAL"),
    ] {
        let mut entries = base.clone();
        match case {
            "tamper" => replace_entry(&mut entries, "nov.lock.json", b"tampered".to_vec()),
            "extra" => entries.push(TestTarEntry {
                path: "extra.txt".into(),
                bytes: Vec::new(),
            }),
            "missing" => entries.retain(|entry| entry.path != "nov.lock.json"),
            "malformed" => replace_entry(&mut entries, "manifest.json", b"{".to_vec()),
            "invalid UTF-8" => replace_entry(&mut entries, "manifest.json", vec![0xff]),
            _ => {}
        }
        let manifest = &entries
            .iter()
            .find(|entry| entry.path == "manifest.json")
            .unwrap()
            .bytes;
        let members: Vec<_> = entries
            .iter()
            .filter(|entry| entry.path != "manifest.json")
            .map(|entry| (entry.path.as_str(), entry.bytes.as_slice()))
            .collect();
        let report = verify_manifest_bytes(manifest, &members, pin);
        assert_eq!(report.outcome.to_string(), outcome);
        let dir = write_pack_dir(&entries);
        let mut cli = Command::new(env!("CARGO_BIN_EXE_pack"));
        cli.arg("verify")
            .arg(dir.path())
            .args(["--json", "--no-witness"]);
        if let Some(pin) = pin {
            cli.args(["--expect-id", pin]);
        }
        let output = cli.output().unwrap();
        assert_eq!(
            output.status.code(),
            Some(match outcome {
                "OK" => 0,
                "INVALID" => 1,
                _ => 2,
            })
        );
        assert_eq!(
            std::str::from_utf8(&output.stdout).unwrap().trim_end(),
            report.to_json()
        );
        if let Ok(parsed) = serde_json::from_slice::<Manifest>(manifest) {
            assert_eq!(
                report.to_json(),
                verify_manifest_members_expecting(&parsed, &members, pin).to_json()
            );
            if pin.is_none() {
                assert_eq!(
                    report.to_json(),
                    verify_manifest_members(&parsed, &members).to_json()
                );
            }
            assert_eq!(
                verify_manifest_members_expecting(&parsed, &members, Some("broken")).outcome,
                VerifyOutcome::REFUSAL
            );
        }
    }
}

#[test]
fn duplicate_loose_member_findings_do_not_depend_on_input_order() {
    let entries = base_tar_entries();
    let manifest = &entries
        .iter()
        .find(|entry| entry.path == "manifest.json")
        .unwrap()
        .bytes;
    let mut members = members();
    members.extend([
        ("nov.lock.json", b"substituted".as_slice()),
        ("z", b"".as_slice()),
        ("a", b"".as_slice()),
    ]);
    let report = verify_manifest_bytes(manifest, &members, None);
    members.reverse();
    assert_eq!(
        report.to_json(),
        verify_manifest_bytes(manifest, &members, None).to_json()
    );
    assert_eq!(report.outcome, VerifyOutcome::INVALID);
    assert!(report
        .invalid
        .iter()
        .any(|finding| finding.code == "DUPLICATE_MEMBER_PATH"));
}

#[test]
fn seal_bytes_match_native_archive_and_verify_report() {
    let source = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    let archive_output = tempfile::tempdir().unwrap();
    let lock = source.path().join("nov.lock.json");
    let report = source.path().join("rvl.report.json");
    fs::write(&lock, members()[0].1).unwrap();
    fs::write(&report, members()[1].1).unwrap();
    let pack_dir = output.path().join("pack");

    let sealed = execute_seal(
        &[lock.clone(), report.clone()],
        Some(&pack_dir),
        None,
        Some("2026-01-15T10:30:00Z"),
        None,
    )
    .unwrap();
    let native_archive = archive_output.path().join("pack.tar");
    execute_archive_export(&pack_dir, &native_archive).unwrap();
    let native_tar = fs::read(&native_archive).unwrap();

    let memory_tar = seal_to_tar_bytes(&members(), "2026-01-15T10:30:00Z", None).unwrap();
    assert_eq!(memory_tar, native_tar);

    let (native_report, native_code) = execute_verify(&pack_dir, true);
    let memory_report = verify_tar_bytes(&memory_tar);
    assert_eq!(native_code, 0);
    assert_eq!(memory_report.outcome, VerifyOutcome::OK);
    assert_eq!(memory_report.to_json(), native_report);
    assert_eq!(
        memory_report.pack_id.as_deref(),
        Some(sealed.pack_id.as_str())
    );
}

#[test]
fn render_bytes_match_native_render_for_md_and_html() {
    let source = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    let lock = source.path().join("nov.lock.json");
    let report = source.path().join("rvl.report.json");
    fs::write(&lock, members()[0].1).unwrap();
    fs::write(&report, members()[1].1).unwrap();
    let pack_dir = output.path().join("pack");
    execute_seal(
        &[lock.clone(), report.clone()],
        Some(&pack_dir),
        Some("memory parity".to_string()),
        Some("2026-01-15T10:30:00Z"),
        None,
    )
    .unwrap();

    let manifest: Manifest =
        serde_json::from_slice(&fs::read(pack_dir.join("manifest.json")).unwrap()).unwrap();
    let lock_bytes = fs::read(pack_dir.join("nov.lock.json")).unwrap();
    let report_bytes = fs::read(pack_dir.join("rvl.report.json")).unwrap();
    let member_bytes = vec![
        ("nov.lock.json", lock_bytes.as_slice()),
        ("rvl.report.json", report_bytes.as_slice()),
    ];

    for (format, suffix) in [(RenderFormat::Md, "md"), (RenderFormat::Html, "html")] {
        let native_path = output.path().join(format!("native.{suffix}"));
        pack::render::execute_render(
            &pack_dir,
            match format {
                RenderFormat::Md => pack::cli::RenderFormat::Md,
                RenderFormat::Html => pack::cli::RenderFormat::Html,
            },
            &native_path,
        )
        .unwrap();
        let native = fs::read(&native_path).unwrap();
        let memory = render_in_memory(&manifest, &member_bytes, format).unwrap();
        assert_eq!(memory, native, "{suffix} output differs");
    }
}

#[test]
fn invalid_pack_verify_parity_matches_native_cli_reports() {
    let mut changed_member = base_tar_entries();
    replace_entry(
        &mut changed_member,
        "rvl.report.json",
        b"changed member".to_vec(),
    );
    assert_verify_parity(
        "changed member bytes",
        &encode_test_tar(&changed_member),
        &changed_member,
    );

    let mut wrong_pack_id = base_tar_entries();
    let mut manifest = manifest_bytes(&wrong_pack_id);
    manifest["pack_id"] = Value::String(format!("sha256:{}", "0".repeat(64)));
    set_manifest(&mut wrong_pack_id, manifest);
    assert_verify_parity(
        "altered pack id",
        &encode_test_tar(&wrong_pack_id),
        &wrong_pack_id,
    );

    let mut edited_manifest = base_tar_entries();
    let mut manifest = manifest_bytes(&edited_manifest);
    manifest["note"] = json!("edited after sealing");
    set_manifest(&mut edited_manifest, manifest);
    assert_verify_parity(
        "manifest edited after sealing",
        &encode_test_tar(&edited_manifest),
        &edited_manifest,
    );

    let mut missing_member = base_tar_entries();
    missing_member.retain(|entry| entry.path != "rvl.report.json");
    assert_verify_parity(
        "missing member",
        &encode_test_tar(&missing_member),
        &missing_member,
    );

    let mut extra_member = base_tar_entries();
    extra_member.push(TestTarEntry {
        path: "undeclared.txt".to_string(),
        bytes: b"extra".to_vec(),
    });
    assert_verify_parity(
        "extra undeclared file",
        &encode_test_tar(&extra_member),
        &extra_member,
    );

    let invalid_report = br#"{"version":"verify.report.v1"}"#;
    let schema_tar = seal_to_tar_bytes(
        &[
            ("nov.lock.json", members()[0].1),
            ("bad.verify.report.json", invalid_report),
        ],
        "2026-01-15T10:30:00Z",
        None,
    )
    .unwrap();
    let schema_entries = tar_entries(&schema_tar);
    assert_verify_parity("schema-violating report", &schema_tar, &schema_entries);

    let broken_manifest = vec![TestTarEntry {
        path: "manifest.json".to_string(),
        bytes: b"not json".to_vec(),
    }];
    let broken_tar = encode_test_tar(&broken_manifest);
    assert_verify_parity("broken manifest", &broken_tar, &broken_manifest);
}

#[test]
fn missing_manifest_has_the_same_typed_refusal_but_source_specific_detail() {
    let entries = vec![TestTarEntry {
        path: "rvl.report.json".to_string(),
        bytes: members()[1].1.to_vec(),
    }];
    let tar = encode_test_tar(&entries);
    let (memory, memory_code) = memory_verify(&tar);
    let (native, native_code) = native_verify(&entries);

    assert_eq!(memory_code, 2);
    assert_eq!(native_code, 2);
    assert_eq!(memory["outcome"], "REFUSAL");
    assert_eq!(native["outcome"], "REFUSAL");
    assert_eq!(memory["refusal"]["code"], "E_BAD_PACK");
    assert_eq!(native["refusal"]["code"], "E_BAD_PACK");
    assert_ne!(
        memory["refusal"]["message"], native["refusal"]["message"],
        "archive and directory sources necessarily describe the missing manifest differently"
    );
}

#[test]
fn duplicate_tar_entry_is_explicitly_not_representable_by_native_verify() {
    let mut duplicate_tar_entries = base_tar_entries();
    duplicate_tar_entries.push(
        duplicate_tar_entries
            .iter()
            .find(|entry| entry.path == "rvl.report.json")
            .unwrap()
            .clone(),
    );
    let tar = encode_test_tar(&duplicate_tar_entries);
    let (memory, memory_code) = memory_verify(&tar);
    let (native, native_code) = native_verify(&base_tar_entries());

    // Archive decoding must refuse duplicate paths. Directory extraction collapses them to one
    // file, so native verify sees the valid collapsed pack; this is the documented source-shape
    // difference, not an in-memory OK for a directory pack the CLI rejects.
    assert_eq!(memory_code, 2);
    assert_eq!(memory["outcome"], "REFUSAL");
    assert_eq!(memory["refusal"]["code"], "E_BAD_PACK");
    assert_eq!(native_code, 0);
    assert_eq!(native["outcome"], "OK");
}

#[test]
fn unsafe_tar_paths_are_refused_and_directory_manifest_paths_are_invalid() {
    for unsafe_path in ["../escape.txt", "/absolute.txt"] {
        let mut archive_entries = base_tar_entries();
        archive_entries.push(TestTarEntry {
            path: unsafe_path.to_string(),
            bytes: b"outside".to_vec(),
        });
        let (memory, memory_code) = memory_verify(&encode_test_tar(&archive_entries));
        assert_eq!(memory_code, 2, "{unsafe_path}: archive exit code");
        assert_eq!(memory["outcome"], "REFUSAL");
        assert_eq!(memory["refusal"]["code"], "E_BAD_PACK");

        let mut directory_entries = base_tar_entries();
        let mut manifest = manifest_bytes(&directory_entries);
        let members = manifest["members"].as_array_mut().unwrap();
        members.push(json!({
            "path": unsafe_path,
            "bytes_hash": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
            "type": "other"
        }));
        manifest["member_count"] = json!(members.len());
        set_manifest(&mut directory_entries, manifest);
        let (native, native_code) = native_verify(&directory_entries);
        assert_eq!(native_code, 1, "{unsafe_path}: directory exit code");
        assert_eq!(native["outcome"], "INVALID");
        assert!(native["invalid"]
            .as_array()
            .unwrap()
            .iter()
            .any(|finding| finding["code"] == "UNSAFE_MEMBER_PATH"));
    }
}

#[test]
fn invalid_pack_render_refuses_on_both_surfaces_without_writing_output() {
    let mut entries = base_tar_entries();
    replace_entry(&mut entries, "rvl.report.json", b"changed member".to_vec());
    let native_root = write_pack_dir(&entries);
    let output_root = tempfile::tempdir().unwrap();
    let output_path = output_root.path().join("invalid.md");
    let native = Command::new(env!("CARGO_BIN_EXE_pack"))
        .args([
            "--no-witness",
            "render",
            native_root.path().to_str().unwrap(),
            "--format",
            "md",
            "--out",
            output_path.to_str().unwrap(),
        ])
        .output()
        .unwrap();
    let native_refusal: Value = serde_json::from_slice(&native.stdout).unwrap();
    assert_eq!(native.status.code(), Some(2));
    assert_eq!(native_refusal["refusal"]["code"], "E_BAD_PACK");
    assert!(!output_path.exists());

    let manifest: Manifest = serde_json::from_slice(
        &entries
            .iter()
            .find(|entry| entry.path == "manifest.json")
            .unwrap()
            .bytes,
    )
    .unwrap();
    let member_refs = entries
        .iter()
        .filter(|entry| entry.path != "manifest.json")
        .map(|entry| (entry.path.as_str(), entry.bytes.as_slice()))
        .collect::<Vec<_>>();
    let memory_refusal = render_in_memory(&manifest, &member_refs, RenderFormat::Md).unwrap_err();
    assert_eq!(memory_refusal.refusal.code, "E_BAD_PACK");
}

#[test]
fn malformed_tar_is_a_typed_refusal_without_filesystem_access() {
    let tar = seal_to_tar_bytes(&members(), "2026-01-15T10:30:00Z", None).unwrap();
    let report = verify_tar_bytes(&tar[..tar.len() - 1]);
    assert_eq!(report.outcome, VerifyOutcome::REFUSAL);
    assert_eq!(report.refusal.as_ref().unwrap()["code"], "E_BAD_PACK");
    assert!(report.invalid.is_empty());
}

#[test]
fn seal_rejects_empty_duplicate_and_unsafe_members() {
    assert_eq!(
        seal_to_tar_bytes(&[], "2026-01-15T10:30:00Z", None)
            .unwrap_err()
            .refusal
            .code,
        "E_EMPTY"
    );

    let duplicate = [("same.txt", b"a".as_slice()), ("same.txt", b"b".as_slice())];
    assert_eq!(
        seal_to_tar_bytes(&duplicate, "2026-01-15T10:30:00Z", None)
            .unwrap_err()
            .refusal
            .code,
        "E_DUPLICATE"
    );

    let unsafe_member = [("../outside.txt", b"a".as_slice())];
    assert_eq!(
        seal_to_tar_bytes(&unsafe_member, "2026-01-15T10:30:00Z", None)
            .unwrap_err()
            .refusal
            .code,
        "E_BAD_PACK"
    );
}
