//! Numbers in a sealed report are printed exactly, never through a 64-bit float (bd-0ml).
//!
//! Where a test says "released", the expected text or id was OBSERVED from the released macOS
//! x86_64 `pack` 0.8.0 (archive checked against its `SHA256SUMS`), not computed by this code.
//! Everywhere else the expected text is the number as the report wrote it, in the same shape.

use std::{fs, path::Path, process::Command};

use pack::render::{render_in_memory, RenderFormat};
use pack::seal::manifest::Manifest;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const CREATED: &str = "2026-01-15T00:00:00Z";

fn pack(work: &Path, args: &[&str]) -> (Option<i32>, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_pack"))
        .current_dir(work)
        .env("HOME", work)
        .arg("--no-witness")
        .args(args)
        .output()
        .expect("pack runs");
    let text = String::from_utf8(output.stdout).expect("UTF-8")
        + &String::from_utf8(output.stderr).expect("UTF-8");
    (output.status.code(), text)
}

struct Sealed {
    manifest: Value,
    verify: Value,
    markdown: String,
    html: String,
}

/// Seal one report alone, then verify and render the pack.
fn seal(report: &str) -> Sealed {
    seal_as("report.json", report)
}

/// Seal one report under the file name `name` and verify the pack, which stays in the
/// returned directory.
fn sealed_and_verified(name: &str, report: &str) -> (TempDir, Value, Value) {
    let directory = TempDir::new().expect("temporary directory");
    let work = directory.path();
    fs::write(work.join(name), report).expect("report");
    let (code, text) = pack(work, &["seal", name, "--out", "out", "--created", CREATED]);
    assert_eq!(code, Some(0), "{text}");
    let manifest = fs::read_to_string(work.join("out/manifest.json")).expect("manifest");
    let (_, verify) = pack(work, &["verify", "out", "--json"]);
    (
        directory,
        serde_json::from_str(&manifest).expect("manifest JSON"),
        serde_json::from_str(&verify).expect("verify JSON"),
    )
}

/// The same, under the file name `name`: the member path is part of the pack id. The pack
/// must be intact, because it is then rendered.
fn seal_as(name: &str, report: &str) -> Sealed {
    let (work, manifest, verify) = sealed_and_verified(name, report);
    let work = work.path();
    let page = |format: &str| {
        let (code, text) = pack(
            work,
            &["render", "out", "--format", format, "--out", format],
        );
        assert_eq!(code, Some(0), "{text}");
        fs::read_to_string(work.join(format)).expect("rendered dossier")
    };
    Sealed {
        manifest,
        verify,
        markdown: page("md"),
        html: page("html"),
    }
}

/// An `rvl.v0` report whose contributors carry these tokens as contribution and share.
fn rvl(contributors: &[(&str, &str)]) -> String {
    let rows: Vec<String> = contributors
        .iter()
        .map(|(contribution, share)| {
            format!("{{\"contribution\":{contribution},\"share\":{share}}}")
        })
        .collect();
    format!(
        "{{\"version\":\"rvl.v0\",\"outcome\":\"REAL_CHANGE\",\"contributors\":[{}]}}\n",
        rows.join(",")
    )
}

fn between<'a>(text: &'a str, before: &str, after: &str) -> Vec<&'a str> {
    text.split(before)
        .skip(1)
        .map(|rest| rest.split_once(after).expect("closing text").0)
        .collect()
}

/// The numbers a dossier prints for `field`, the same in Markdown and HTML.
fn printed(sealed: &Sealed, field: &str) -> Vec<String> {
    let markdown = between(&sealed.markdown, &format!("{field} `"), "`");
    let html = between(&sealed.html, &format!("{field} <code>"), "</code>");
    assert_eq!(markdown, html, "Markdown and HTML differ for {field}");
    markdown.into_iter().map(str::to_owned).collect()
}

/// The id the released tool would have given this manifest: its own tool version, an empty
/// `pack_id`, keys sorted, no spaces.
fn id_as_released(manifest: &Value) -> String {
    let mut manifest = manifest.clone();
    manifest["tool_version"] = json!("0.8.0");
    manifest["pack_id"] = json!("");
    let bytes = serde_json::to_vec(&manifest).expect("manifest");
    let digest: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{digest}")
}

const FIRST: [&str; 10] = [
    "0", "-0", "0.0", "-0.0", "5", "-5", "5.0", "1.50", "100.0", "1e3",
];
const SECOND: [&str; 9] = [
    "1E-3",
    "0.1",
    "-0.25",
    "123456.789",
    "0.30000000000000004",
    "1e-7",
    "1e21",
    "123456789012345.6",
    "9007199254740991",
];

#[test]
fn ordinary_rvl_numbers_and_pack_ids_are_as_released() {
    let first: Vec<(&str, &str)> = FIRST.iter().map(|token| (*token, *token)).collect();
    let sealed = seal(&rvl(&first));
    let released = ["0", "-0", "0", "-0", "5", "-5", "5", "1.5", "100", "1000"];
    assert_eq!(printed(&sealed, "contribution"), released);
    assert_eq!(printed(&sealed, "share"), released);

    // A number written as a JSON string stays a string: released prints it as unknown.
    let quoted: Vec<String> = SECOND.iter().map(|token| format!("\"{token}\"")).collect();
    let second: Vec<(&str, &str)> = SECOND
        .iter()
        .zip(&quoted)
        .map(|(token, text)| (*token, text.as_str()))
        .collect();
    let report = rvl(&second);
    let sealed = seal(&report);
    assert_eq!(
        printed(&sealed, "contribution"),
        [
            "0.001",
            "0.1",
            "-0.25",
            "123456.789",
            "0.30000000000000004",
            "0.0000001",
            "1000000000000000000000",
            "123456789012345.6",
            "9007199254740991",
        ]
    );
    assert_eq!(printed(&sealed, "share"), ["unknown"; 9]);
}

#[test]
fn ordinary_airlock_numbers_are_as_released() {
    for (tokens, released) in [
        (
            &FIRST[..],
            "0, -0.0, 0.0, -0.0, 5, -5, 5.0, 1.5, 100.0, 1000.0",
        ),
        (
            &SECOND[..],
            "0.001, 0.1, -0.25, 123456.789, 0.30000000000000004, 1e-7, 1e+21, 123456789012345.6, 9007199254740991",
        ),
    ] {
        let sealed = seal(&format!(
            "{{\"manifest_version\":\"airlock.v0\",\"achieved_claim\":\"x\",\"bytes_crossed\":[{}],\"not_crossed\":\"5.0\"}}\n",
            tokens.join(",")
        ));
        assert!(
            sealed
                .markdown
                .contains(&format!("bytes_crossed: `{released}`; not_crossed: `5.0`")),
            "{}",
            sealed.markdown
        );
    }
}

#[test]
fn pack_ids_of_ordinary_reports_are_as_released() {
    let first: Vec<(&str, &str)> = FIRST.iter().map(|token| (*token, *token)).collect();
    let quoted: Vec<String> = SECOND.iter().map(|token| format!("\"{token}\"")).collect();
    let second: Vec<(&str, &str)> = SECOND
        .iter()
        .zip(&quoted)
        .map(|(token, text)| (*token, text.as_str()))
        .collect();
    let airlock = |tokens: &[&str]| {
        format!(
            "{{\"manifest_version\":\"airlock.v0\",\"achieved_claim\":\"x\",\"bytes_crossed\":[{}],\"not_crossed\":\"5.0\"}}\n",
            tokens.join(",")
        )
    };
    // Each id is the one released 0.8.0 gave these exact bytes under this file name.
    for (name, report, released) in [
        (
            "first.json",
            rvl(&first),
            "sha256:9ff6b5d56e8c26bd642e660645de2f80a2bbf0e0dd9a9a2e1e250fa57e6a7667",
        ),
        (
            "second.json",
            rvl(&second),
            "sha256:603361e312a3ce7ab27b39c4f5a7ad8a4d34ed9cdc774f0069443204af9f514c",
        ),
        (
            "air_a.json",
            airlock(&FIRST),
            "sha256:bda8a9a3e4594ce327fa4a8cdf0f45280c280085a8bd5f174f7857de47b1e670",
        ),
        (
            "air_b.json",
            airlock(&SECOND),
            "sha256:812f5ae2a1ee2162cc95e23c42403d18b0c4eb191d83a512aba05ae65e752c30",
        ),
    ] {
        let sealed = seal_as(name, &report);
        assert_eq!(id_as_released(&sealed.manifest), released, "{name}");
    }
}

#[test]
fn rvl_numbers_a_float_cannot_hold_are_printed_exactly() {
    let tiny = format!("-0.{}1", "0".repeat(399));
    let huge = format!("1{}", "0".repeat(400));
    // (as written, as printed)
    let cases = [
        ("9007199254740992.1", "9007199254740992.1"),
        ("9007199254740992.2", "9007199254740992.2"),
        ("9007199254740993", "9007199254740993"),
        ("985085759598861.85", "985085759598861.85"),
        (
            "123456789012345678901234567890",
            "123456789012345678901234567890",
        ),
        ("0.1000000000000000000000001", "0.1000000000000000000000001"),
        ("1.2345678901234567890e+3", "1234.567890123456789"),
        ("-1e-400", tiny.as_str()),
        ("1e400", huge.as_str()),
    ];
    for chunk in cases.chunks(5) {
        let tokens: Vec<(&str, &str)> = chunk.iter().map(|(token, _)| (*token, *token)).collect();
        let sealed = seal(&rvl(&tokens));
        let expected: Vec<&str> = chunk.iter().map(|(_, text)| *text).collect();
        assert_eq!(printed(&sealed, "contribution"), expected);
        assert_eq!(printed(&sealed, "share"), expected);
    }
}

#[test]
fn airlock_numbers_a_float_cannot_hold_are_printed_exactly() {
    let sealed = seal(
        "{\"manifest_version\":\"airlock.v0\",\"achieved_claim\":\"x\",\"bytes_crossed\":18446744073709551617,\"not_crossed\":[9007199254740992.1,\"9007199254740992.10\",1e400]}\n",
    );
    assert!(
        sealed.markdown.contains(
            "bytes_crossed: `1.8446744073709551617e+19`; not_crossed: `9007199254740992.1, 9007199254740992.10, 1e+400`"
        ),
        "{}",
        sealed.markdown
    );
}

#[test]
fn a_number_beyond_the_exact_bound_is_printed_as_written() {
    let sealed = seal(&rvl(&[("1e2000", "5")]));
    assert_eq!(printed(&sealed, "contribution"), ["1e2000"]);
}

#[test]
fn a_report_with_a_number_beyond_float_range_keeps_its_type_and_schema_check() {
    let sealed = seal(&rvl(&[("1e400", "0.5")]));
    let member = &sealed.manifest["members"][0];
    assert_eq!(member["type"], "report", "{member}");
    assert_eq!(member["artifact_version"], "rvl.v0", "{member}");
    assert_eq!(sealed.verify["outcome"], "OK", "{}", sealed.verify);
    assert_eq!(
        sealed.verify["checks"]["schema_validation"], "pass",
        "{}",
        sealed.verify
    );

    // The schema check still runs, and still fails what it failed before.
    let broken = "{\"version\":\"verify.report.v1\",\"extra\":1e400}\n";
    let (_work, manifest, verify) = sealed_and_verified("report.json", broken);
    assert_eq!(
        manifest["members"][0]["artifact_version"],
        "verify.report.v1"
    );
    assert_eq!(verify["outcome"], "INVALID", "{verify}");
    assert_eq!(verify["invalid"][0]["code"], "SCHEMA_VIOLATION");
}

#[test]
fn text_that_is_not_json_is_still_not_a_report() {
    let deep = format!(
        "{{\"version\":\"rvl.v0\",\"n\":1e400,\"deep\":{}{}}}",
        "[".repeat(20_000),
        "]".repeat(20_000)
    );
    for text in [
        "{\"version\":\"rvl.v0\",\"n\":1e400,}",
        "{\"version\":\"rvl.v0\",\"n\":01}",
        "{\"version\":\"rvl.v0\",\"n\":1e400} trailing",
        deep.as_str(),
    ] {
        let (_work, manifest, _) = sealed_and_verified("report.json", text);
        assert_eq!(manifest["members"][0]["type"], "other", "{text:.60}");
    }
}

#[test]
fn the_in_memory_renderer_prints_exact_numbers() {
    let report = rvl(&[("9007199254740993", "0.1000000000000000000000001")]);
    let manifest: Manifest =
        serde_json::from_value(seal(&report).manifest).expect("a sealed manifest");
    let page = render_in_memory(
        &manifest,
        &[("report.json", report.as_bytes())],
        RenderFormat::Md,
    )
    .expect("an intact pack renders");
    let page = String::from_utf8(page).expect("UTF-8");
    assert!(
        page.contains("contribution `9007199254740993`, share `0.1000000000000000000000001`"),
        "{page}"
    );
}
