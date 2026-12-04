use std::collections::{BTreeMap, BTreeSet};

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::seal::manifest::{is_safe_member_path, Manifest};
use crate::tar;

use super::report::{check_expected_id, InvalidFinding, VerifyReport};
use super::schema::validate_schemas_bytes;

/// Verify a deterministic pack archive without touching the filesystem.
///
/// The report and its outcome match the directory verifier. This checks the pack's own manifest,
/// member paths, member bytes, pack id, and compiled-in artifact schemas; it deliberately does
/// not load or match any lockfile against an external input.
pub fn verify_tar_bytes(tar_bytes: &[u8]) -> VerifyReport {
    let entries = match tar::decode_entries(tar_bytes) {
        Ok(entries) => entries,
        Err(refusal) => return VerifyReport::refusal(refusal_json(&refusal)),
    };

    let Some(manifest_entry) = entries.iter().find(|entry| entry.path == "manifest.json") else {
        return VerifyReport::refusal(json!({
            "code": "E_BAD_PACK",
            "message": "Archive does not contain manifest.json"
        }));
    };
    let member_bytes: Vec<(&str, &[u8])> = entries
        .iter()
        .filter(|entry| entry.path != "manifest.json")
        .map(|entry| (entry.path.as_str(), entry.bytes.as_slice()))
        .collect();
    verify_manifest_bytes(&manifest_entry.bytes, &member_bytes, None)
}

/// Verify loose manifest JSON and its complete in-memory member set.
///
/// Supply member paths relative to the pack root, excluding manifest.json.
pub fn verify_manifest_bytes(
    manifest_bytes: &[u8],
    member_bytes: &[(&str, &[u8])],
    expected_pack_id: Option<&str>,
) -> VerifyReport {
    let Ok(manifest_text) = std::str::from_utf8(manifest_bytes) else {
        return VerifyReport::refusal(json!({
            "code": "E_BAD_PACK",
            "message": "Cannot read manifest.json: stream did not contain valid UTF-8"
        }));
    };
    let manifest: Manifest = match serde_json::from_str(manifest_text) {
        Ok(manifest) => manifest,
        Err(error) => {
            return VerifyReport::refusal(json!({
                "code": "E_BAD_PACK",
                "message": format!("Invalid manifest.json: {error}")
            }));
        }
    };
    verify_manifest_members_expecting(&manifest, member_bytes, expected_pack_id)
}

/// Verify an already parsed manifest and its complete in-memory member set.
pub fn verify_manifest_members(
    manifest: &Manifest,
    member_bytes: &[(&str, &[u8])],
) -> VerifyReport {
    verify_manifest_members_expecting(manifest, member_bytes, None)
}

/// Verify loose members, optionally requiring the recomputed ID to match a trusted pin.
///
/// A malformed pin yields a refusal. A well-formed pin that differs from the
/// recomputed ID adds an EXPECTED_ID_MISMATCH finding.
pub fn verify_manifest_members_expecting(
    manifest: &Manifest,
    member_bytes: &[(&str, &[u8])],
    expected_pack_id: Option<&str>,
) -> VerifyReport {
    if let Some(expected) = expected_pack_id {
        if let Err(message) = super::validate_pack_id(expected) {
            return VerifyReport::refusal(json!({"code": "E_BAD_PACK", "message": message}));
        }
    }
    if manifest.version != "pack.v0" {
        return VerifyReport::refusal(json!({
            "code": "E_BAD_PACK",
            "message": format!("Unsupported manifest version: {}", manifest.version)
        }));
    }

    let mut checks = super::report::VerifyChecks {
        manifest_parse: true,
        ..Default::default()
    };
    let mut findings = Vec::new();

    checks.member_count = manifest.member_count == manifest.members.len();
    if !checks.member_count {
        findings.push(InvalidFinding {
            code: "MEMBER_COUNT_MISMATCH".to_string(),
            path: None,
            expected: Some(manifest.member_count.to_string()),
            actual: Some(manifest.members.len().to_string()),
        });
    }

    let mut declared_paths = BTreeSet::new();
    let mut paths_ok = true;
    for member in &manifest.members {
        if member.path == "manifest.json" {
            findings.push(InvalidFinding {
                code: "RESERVED_MEMBER_PATH".to_string(),
                path: Some(member.path.clone()),
                expected: None,
                actual: None,
            });
            paths_ok = false;
        }
        if !declared_paths.insert(member.path.as_str()) {
            findings.push(InvalidFinding {
                code: "DUPLICATE_MEMBER_PATH".to_string(),
                path: Some(member.path.clone()),
                expected: None,
                actual: None,
            });
            paths_ok = false;
        }
        if !is_safe_member_path(&member.path) {
            findings.push(InvalidFinding {
                code: "UNSAFE_MEMBER_PATH".to_string(),
                path: Some(member.path.clone()),
                expected: None,
                actual: None,
            });
            paths_ok = false;
        }
    }
    checks.member_paths = paths_ok;

    let mut actual_paths = BTreeMap::new();
    let mut extra_findings = Vec::new();
    for (path, bytes) in member_bytes {
        if actual_paths.contains_key(path) {
            actual_paths.insert(*path, None);
            extra_findings.push(InvalidFinding {
                code: "DUPLICATE_MEMBER_PATH".to_string(),
                path: Some((*path).to_string()),
                expected: None,
                actual: None,
            });
        } else {
            actual_paths.insert(*path, Some(*bytes));
            if !declared_paths.contains(path) {
                extra_findings.push(InvalidFinding {
                    code: "EXTRA_MEMBER".to_string(),
                    path: Some((*path).to_string()),
                    expected: None,
                    actual: None,
                });
            }
        }
    }
    let mut hashes_ok = true;
    for member in &manifest.members {
        if !is_safe_member_path(&member.path) {
            hashes_ok = false;
            continue;
        }
        let Some(bytes) = actual_paths.get(member.path.as_str()) else {
            hashes_ok = false;
            findings.push(InvalidFinding {
                code: "MISSING_MEMBER".to_string(),
                path: Some(member.path.clone()),
                expected: None,
                actual: None,
            });
            continue;
        };
        let Some(bytes) = bytes else {
            hashes_ok = false;
            continue;
        };
        let actual_hash = sha256_bytes(bytes);
        if actual_hash != member.bytes_hash {
            hashes_ok = false;
            findings.push(InvalidFinding {
                code: "HASH_MISMATCH".to_string(),
                path: Some(member.path.clone()),
                expected: Some(member.bytes_hash.clone()),
                actual: Some(actual_hash),
            });
        }
    }
    checks.member_hashes = hashes_ok;
    checks.extra_members = extra_findings.is_empty();
    extra_findings.sort_by(|left, right| (&left.path, &left.code).cmp(&(&right.path, &right.code)));
    findings.extend(extra_findings);

    let recomputed = manifest.recompute_pack_id();
    checks.pack_id = recomputed == manifest.pack_id;
    if !checks.pack_id {
        findings.push(InvalidFinding {
            code: "PACK_ID_MISMATCH".to_string(),
            path: None,
            expected: Some(manifest.pack_id.clone()),
            actual: Some(recomputed.clone()),
        });
    }

    let (schema_outcome, schema_findings) =
        validate_schemas_bytes(&manifest.members, &actual_paths);
    checks.schema_validation = schema_outcome.as_str().to_string();
    findings.extend(schema_findings);
    if let Some(expected) = expected_pack_id {
        check_expected_id(&mut checks, &mut findings, expected, &recomputed);
    }

    if findings.is_empty() {
        VerifyReport::ok(manifest.pack_id.clone(), checks)
    } else {
        VerifyReport::invalid(Some(manifest.pack_id.clone()), checks, findings)
    }
}

fn sha256_bytes(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn refusal_json(refusal: &crate::refusal::RefusalEnvelope) -> serde_json::Value {
    json!({
        "code": refusal.refusal.code,
        "message": refusal.refusal.message,
        "detail": refusal.refusal.detail,
    })
}
