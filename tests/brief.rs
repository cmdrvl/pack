use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use pack::brief::{brief_in_memory, brief_report_in_memory, BriefMode, BriefOptions};
use pack::seal::manifest::Manifest;
use serde_json::{json, Value};

fn pack() -> Command {
    Command::new(env!("CARGO_BIN_EXE_pack"))
}

fn seal(members: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf, Manifest) {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("inputs");
    fs::create_dir(&source).unwrap();
    let mut paths = Vec::new();
    for (name, text) in members {
        let path = source.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        paths.push(path);
    }
    let directory = temp.path().join("sealed");
    let output = pack()
        .args(["seal", "--no-witness", "--created", "2026-12-03T22:20:00Z"])
        .args(paths)
        .arg("--out")
        .arg(&directory)
        .output()
        .unwrap();
    assert_success(&output);
    let manifest =
        serde_json::from_slice(&fs::read(directory.join("manifest.json")).unwrap()).unwrap();
    (temp, directory, manifest)
}

fn brief(directory: &Path, args: &[&str]) -> Output {
    pack()
        .arg("brief")
        .arg(directory)
        .args(args)
        .output()
        .unwrap()
}

fn assert_success(output: &Output) {
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn read_report(output: &Output) -> Value {
    assert_success(output);
    serde_json::from_slice(&output.stdout).unwrap()
}

const CPI_SUMMARY: &str = r#"{
    "schema_version":"cmdrvl.stats_summary.v1","title":"Consumer Price Index — All Urban Consumers",
    "question":"What was the latest level?","headline_value":337.50000000000001,
    "headline_period":"October 2026","previous_value":"336.9","previous_date":"2026-09",
    "units":"index points","pack_mode":"pass_along_dataset","provider_name":"BLS",
    "official_source_url":"https://www.bls.gov/cpi/","revision_note":"Revised annually."
}"#;
const LINEAGE: &str = r#"{
    "schema_version":"cmdrvl.stats_lineage.v2","hops":[
        {"step":1,"stage":"BLS","detail":"Source series, archived → verified.","entity_key":"s3://raw/bls"},
        {"step":2,"stage":"Replay","detail":"Replayed from /private/tmp/input.csv in snowflake://warehouse/staging.","entity_key":"aws_s3://raw/bls"}],
    "admissibility":{"confidence":"parsed_lineage","determinism":"deterministic"}
}"#;
const CHART: &str = r#"{
    "version":"chart.report.v0","outcome":"PASS",
    "policy_signals":{"admissibility_band":"PRODUCTION","grounding_tier":"COMPILED_EXACT","geometry_band":"PROPORTIONAL"},
    "audit":{"max_geometry_residual_px":0,"findings":[]},"inputs":{"data":{"lock_verified":true}}
}"#;

#[test]
fn coverage_020_report_is_a_typed_member_and_verdict() {
    // Captured from the checksum-verified Coverage v0.2.0 release using its
    // observed_notes.csv and pari_passu_whole_loan.coverage.yaml fixtures,
    // with --declared-total 450000000 --no-witness --json.
    let name = "coverage.report.v0.json";
    let content = include_str!("fixtures/released/coverage.report.v0.json");
    let (_temp, directory, manifest) = seal(&[(name, content)]);
    assert_eq!(manifest.members.len(), 1);
    assert_eq!(manifest.members[0].member_type, "report");
    assert_eq!(
        manifest.members[0].artifact_version.as_deref(),
        Some("coverage.report.v0")
    );

    let run = |command: &str| {
        pack()
            .arg(command)
            .arg(&directory)
            .arg("--json")
            .output()
            .unwrap()
    };
    let verified = read_report(&run("verify"));
    assert_eq!(verified["outcome"], "OK");
    assert_eq!(verified["pack_id"], manifest.pack_id);
    let inspected = read_report(&run("inspect"));
    let inspected_member = &inspected["largest_members"][0];
    assert_eq!(inspected_member["type"], "report");
    assert_eq!(inspected_member["artifact_version"], "coverage.report.v0");
    let brief = read_report(&run("brief"));
    assert_eq!(brief["drill_down"][0]["kind"], "report");
    assert_eq!(
        brief["drill_down"][0]["artifact_version"],
        "coverage.report.v0"
    );
    assert_eq!(brief["verdicts"][0]["kind"], "coverage");
    assert_eq!(brief["verdicts"][0]["outcome"], "PARTIAL");
}

#[test]
fn curated_context_is_explicit_bounded_and_matches_the_library() {
    let context = "---\r\ntitle: Private selection metadata\r\n---\r\n**Domain scope**\r\n";
    let oversized = "é".repeat(4_001);
    let (_temp, directory, manifest) = seal(&[
        ("context.md", context),
        ("extra.md", &oversized),
        ("README.md", "Other Markdown"),
        ("dossier.md", "# Pack audit dossier\nInternal receipts"),
        ("notes.txt", "Not Markdown"),
    ]);
    for flags in [&[][..], &["--training"][..]] {
        let flags = [&["--json"][..], flags].concat();
        let report = read_report(&brief(&directory, &flags));
        assert!(report.get("context_members").is_none());
        assert!(!report["markdown"]
            .as_str()
            .unwrap()
            .contains("Domain Context"));
    }
    let flags = [
        "--json",
        "--include-context",
        "extra.md",
        "--include-context",
        "context.md",
    ];
    let report = read_report(&brief(&directory, &flags));
    assert_eq!(report["context_members"], json!(["context.md", "extra.md"]));
    let markdown = report["markdown"].as_str().unwrap();
    assert!(markdown.contains("## Domain Context\n\n**Domain scope**\r\n"));
    assert!(markdown.contains("[context truncated]"));
    assert_eq!(markdown.matches('é').count(), 4_000);
    assert!(!markdown.contains("Private selection metadata"));
    assert!(!markdown.contains("Other Markdown"));
    for flags in [
        &["--include-context", "missing.md"][..],
        &["--include-context", "dossier.md"][..],
        &["--include-context", "notes.txt"][..],
        &["--training", "--include-context", "context.md"][..],
    ] {
        let refused = brief(&directory, flags);
        assert_eq!(refused.status.code(), Some(2));
        let report: Value = serde_json::from_slice(&refused.stdout).unwrap();
        assert_eq!(report["outcome"], "REFUSAL");
        assert!(report.get("markdown").is_none());
    }

    let report = read_report(&brief(
        &directory,
        &[
            "--json",
            "--training",
            "--include-context",
            "context.md",
            "--allow-context-in-training",
        ],
    ));
    let markdown = report["markdown"].as_str().unwrap();
    assert!(markdown.contains("**Domain scope**"));
    assert!(!markdown.contains("context.md"));
    let members = [
        ("context.md", context.as_bytes()),
        ("extra.md", oversized.as_bytes()),
        ("README.md", b"Other Markdown".as_slice()),
        (
            "dossier.md",
            b"# Pack audit dossier\nInternal receipts".as_slice(),
        ),
        ("notes.txt", b"Not Markdown".as_slice()),
    ];
    let mut options = BriefOptions {
        mode: BriefMode::Training,
        include_context: vec!["context.md".into()],
        ..BriefOptions::default()
    };
    assert!(brief_in_memory(&manifest, &members, &options).is_err());
    options.allow_context_in_training = true;
    assert_eq!(
        brief_in_memory(&manifest, &members, &options)
            .unwrap()
            .markdown,
        markdown
    );
}

#[test]
fn macro_pack_briefs_exact_values_and_bounds_the_series() {
    let mut series = String::from("period,value\n");
    for month in 0..957 {
        series.push_str(&format!(
            "{:04}-{:02},{}.25\n",
            1947 + month / 12,
            month % 12 + 1,
            month
        ));
    }
    let (_temp, directory, _) = seal(&[
        ("summary.json", CPI_SUMMARY),
        ("lineage.json", LINEAGE),
        ("chart.report.json", CHART),
        ("series.csv", &series),
        ("chart-data.csv", "x,y\n1,9999\n"),
        ("query.sql", "select * from cpi"),
        (
            "dataset.lock.json",
            r#"{"version":"lock.v0","members":[{"path":"series.csv"}],"member_count":1}"#,
        ),
        (
            "evidence-receipt.json",
            r#"{"schema_version":"cmdrvl.evidence_receipt.v1","provider":"BLS","receipts":[{}]}"#,
        ),
    ]);
    let json = read_report(&brief(&directory, &["--max-rows", "3", "--json"]));
    let markdown = json["markdown"].as_str().unwrap();
    for expected in [
        "337.50000000000001",
        "957 rows × 2 columns",
        "1947-01 → 2026-09",
        "955.25",
        "956.25",
        "954 rows omitted",
        "COMPILED_EXACT",
        "max_geometry_residual_px: 0",
        "lock_verified: true",
        "source receipts",
        "1 locked input (series.csv)",
        "query.sql — sql",
    ] {
        assert!(
            markdown.contains(expected),
            "{expected:?} missing from {markdown}"
        );
    }
    assert!(!markdown.contains("No assess"));
    assert!(!markdown.contains("9999"));
    assert_eq!(markdown.matches("| 20").count(), 2);
    let off = read_report(&brief(&directory, &["--max-rows", "0", "--json"]));
    assert!(off["tables"]
        .as_array()
        .unwrap()
        .iter()
        .all(|table| table["inlined"] == false));
    assert!(off["markdown"].as_str().unwrap().contains("period, value"));
}

#[test]
fn computed_pack_receipts_tables_training_and_memory_agree() {
    let hash = format!("sha256:{}", "b".repeat(64));
    let receipts = json!({
        "schema_version":"cmdrvl.evidence_receipt.v1","provider":"SEC","seal_scope":"EDGAR reproducible",
        "hash_rule":2,"captured_at":"2026-12-03","receipts":vec![json!({"published_sha256":hash}); 92]
    }).to_string();
    let summary = CPI_SUMMARY.replace("Revised annually.", &format!("Revised annually. {hash}"));
    let csv = "week,value\n1,0001539497-26-003116\n2,74.30\n3,7.1\n4,92\n";
    let filings = format!(
        "date_filed,accession\n{}",
        "2026-11-01,FILING-ROW\n".repeat(92)
    );
    let (temp, directory, manifest) = seal(&[
        ("summary.json", &summary),
        ("lineage.json", LINEAGE),
        ("evidence-receipt.json", &receipts),
        ("chart.report.json", CHART),
        ("series.csv", csv),
        ("filings.csv", &filings),
        (
            "compute.js",
            "throw new Error(\"RAW SOURCE MUST STAY IN PACK\")",
        ),
    ]);
    let bytes: Vec<_> = manifest
        .members
        .iter()
        .map(|member| {
            (
                member.path.as_str(),
                fs::read(directory.join(&member.path)).unwrap(),
            )
        })
        .collect();
    let members: Vec<_> = bytes
        .iter()
        .map(|(path, bytes)| (*path, bytes.as_slice()))
        .collect();
    for (mode, flags) in [
        (BriefMode::Agent, &[][..]),
        (BriefMode::Training, &["--training"][..]),
    ] {
        let opts = BriefOptions {
            mode,
            ..BriefOptions::default()
        };
        let markdown = brief(&directory, flags);
        assert_success(&markdown);
        let library = brief_in_memory(&manifest, &members, &opts).unwrap();
        assert_eq!(markdown.stdout, library.markdown.as_bytes());
        assert_eq!(library.member_count, manifest.member_count);
        let json_flags = [&["--json"][..], flags].concat();
        let output = brief(&directory, &json_flags);
        let report = read_report(&output);
        let typed = brief_report_in_memory(&manifest, &members, &opts).unwrap();
        assert_eq!(
            output.stdout,
            format!("{}\n", serde_json::to_string_pretty(&typed).unwrap()).as_bytes()
        );
        assert_eq!(output.stdout, brief(&directory, &json_flags).stdout);
        assert_eq!(report["markdown"], library.markdown);
        assert_eq!(report["version"], "pack.brief.v0");
        assert_eq!(report["verified"], true);
        assert_eq!(report["pack_id"], manifest.pack_id);
        assert!(library.markdown.contains("92 source receipts"));
        assert!(library.markdown.contains("0001539497-26-003116"));
        assert!(library.markdown.contains("| 2 | 74.30 |"));
        assert!(!library.markdown.contains("FILING-ROW"));
        assert!(!library.markdown.contains(&hash));
        assert!(!library.markdown.contains("RAW SOURCE MUST STAY IN PACK"));
        if mode == BriefMode::Training {
            assert!(report.get("drill_down").is_none());
            for absent in [
                "sha256:",
                "Available pack members",
                "s3://",
                "snowflake://",
                "/private/tmp",
                "series.csv",
            ] {
                assert!(!library.markdown.contains(absent), "{absent}");
            }
            assert!(library.markdown.contains("Replayed from"));
            assert_eq!(
                brief(&directory, &["--strip-hashes"]).stdout,
                markdown.stdout
            );
        } else {
            assert!(library
                .markdown
                .contains("filings.csv — csv, 92 rows × 2 cols (date_filed, accession)"));
            assert!(library.markdown.contains("compute.js — javascript"));
        }
    }
    let out = temp.path().join("brief.json");
    let file = brief(&directory, &["--json", "--out", out.to_str().unwrap()]);
    assert_success(&file);
    assert_eq!(
        String::from_utf8(file.stdout).unwrap(),
        format!("BRIEFED {}\n", manifest.pack_id)
    );
    assert_eq!(
        fs::read(&out).unwrap(),
        brief(&directory, &["--json"]).stdout
    );
    let existing = brief(&directory, &["--json", "--out", out.to_str().unwrap()]);
    assert_eq!(existing.status.code(), Some(2));
    assert_eq!(
        fs::read(&out).unwrap(),
        brief(&directory, &["--json"]).stdout
    );
    let inside = directory.join("brief.md");
    assert_eq!(
        brief(&directory, &["--out", inside.to_str().unwrap()])
            .status
            .code(),
        Some(2)
    );
    assert!(!inside.exists());
    let limit = brief(&directory, &["--training", "--max-chars", "500"]);
    assert_success(&limit);
    let text = std::str::from_utf8(&limit.stdout).unwrap();
    assert!(text.chars().count() <= 500);
    assert!(text.ends_with("[truncated to 500 chars]\n"));
    assert_eq!(
        limit.stdout,
        brief(&directory, &["--training", "--max-chars", "500"]).stdout
    );
    let operator = pack().arg("--describe").output().unwrap();
    let operator = read_report(&operator);
    let brief_command = operator["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|command| command["name"] == "brief")
        .unwrap();
    assert_eq!(brief_command["witness"], "not_recorded");
    assert!(operator["formats"]
        .as_array()
        .unwrap()
        .contains(&json!("pack.brief.v0 JSON")));
    let ledger = temp.path().join("witness.jsonl");
    let witnessed = pack()
        .arg("brief")
        .arg(&directory)
        .env("EPISTEMIC_WITNESS", &ledger)
        .output()
        .unwrap();
    assert_success(&witnessed);
    assert!(!ledger.exists());
}

#[test]
fn spine_verdicts_use_real_envelopes_and_exact_numeric_text() {
    let (_temp, directory, _) = seal(&[
        (
            "coverage.json",
            r#"{"version":"coverage.report.v0","outcome":"PARTIAL","spec":{"id":"coverage.nov","claim_type":"population"},"metrics":{"universe":{"matched_entities":16,"claimed_universe_entities":20,"entity_coverage_ratio":0.80000000000000004,"mass_coverage_ratio":0.9},"sample_adequacy":{"n_indep":7},"rosters":[{"name":"declared","missing_sample":["a",["b","bb"],"c","d","e","not-inline","not-inline2"]}]},"policy_signals":{"universe_band":"PARTIAL","noise":"NOT_EVALUATED"}}"#,
        ),
        (
            "assess.json",
            r#"{"version":"assess.v0","decision_band":"ESCALATE","policy":{"id":"strict"},"matched_rule":"review","risk_factors":[{"code":"thin"}]}"#,
        ),
        (
            "rvl.json",
            r#"{"version":"rvl.v0","outcome":"REAL_CHANGE","counts":{"rows_old":1,"rows_new":2,"rows_aligned":1},"contributors":[{"column":"balance","contribution":9007199254740992.10,"share":1E400}]}"#,
        ),
        (
            "verify.json",
            r#"{"version":"verify.report.v1","tool":"verify","execution_mode":"batch","outcome":"FAIL","constraint_set_id":"quality","constraint_hash":"sha256:x","bindings":{},"summary":{"total_rules":1,"passed_rules":0,"failed_rules":1,"by_severity":{}},"policy_signals":{},"results":[{"rule_id":"must-align","status":"FAIL"}],"refusal":null}"#,
        ),
        (
            "airlock.json",
            r#"{"manifest_version":"airlock.v0.3","achieved_claim":"SEALED","local_reads_clean":true,"bytes_crossed":42,"not_crossed":[{"path":"SECRET"}],"signature":{"algorithm":"ed25519"}}"#,
        ),
        (
            "convergence.json",
            r#"{"event":"convergence.v0","policy_id":"policy","totals":{"converged":2,"conflicted":1}}"#,
        ),
        (
            "twinning.json",
            r#"{"version":"twinning.twin-pair-proof.v0","proof_id":"twins","outcome":"PASS","endpoints":[],"cases":[{"verdict":"pass"}]}"#,
        ),
        (
            "unknown.json",
            r#"{"version":"new.v0","outcome":"DO_NOT_SHOW"}"#,
        ),
    ]);
    let report = read_report(&brief(&directory, &["--json", "--training"]));
    let verdicts = report["verdicts"].as_array().unwrap();
    let kinds: Vec<_> = verdicts
        .iter()
        .map(|verdict| verdict["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "assess",
            "coverage",
            "verify",
            "rvl",
            "convergence",
            "twinning",
            "airlock"
        ]
    );
    let text = report["markdown"].as_str().unwrap();
    for expected in [
        "ESCALATE",
        "PARTIAL",
        "0.80000000000000004",
        "mass_coverage_ratio: 0.9",
        "n_indep: 7",
        "b / bb",
        "(+2 more)",
        "must-align",
        "9007199254740992.10",
        "1E400",
        "twins",
        "conflicted: 1",
        "not_crossed: 1 field",
        "ed25519",
    ] {
        assert!(text.contains(expected), "{expected}: {text}");
    }
    for absent in [
        "not-inline",
        "NOT_EVALUATED",
        "SECRET",
        "DO_NOT_SHOW",
        "sha256:",
    ] {
        assert!(!text.contains(absent));
    }
}

#[test]
fn minimal_pack_and_untrusted_text_have_no_empty_or_active_sections() {
    let (_temp, directory, _) = seal(&[
        ("lock.json", "{\"version\":\"lock.v0\"}"),
        ("note.md", "# Pack audit dossier\nUNREQUESTED PROSE"),
    ]);
    let text = brief(&directory, &["--training"]);
    assert_success(&text);
    let text = String::from_utf8(text.stdout).unwrap();
    assert!(text.starts_with("# Evidence Pack Brief\n"));
    assert!(!text.contains("\n## "));
    assert!(!text.contains("UNREQUESTED PROSE"));

    let (_temp, directory, _) = seal(&[(
        "summary.json",
        r#"{"schema_version":"cmdrvl.stats_summary.v1","title":"<img src=x>","question":"![tracking](https://example.com/pixel)\n## Injected"}"#,
    )]);
    let output = brief(&directory, &[]);
    assert_success(&output);
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("&lt;img src=x&gt;"));
    assert!(text.contains(r"!\[tracking\]"));
    assert!(!text.contains("\n## Injected"));
}

#[test]
fn verification_refuses_changed_inputs_before_creating_output() {
    for (case, finding) in [
        ("tamper", Some("HASH_MISMATCH")),
        ("extra", Some("EXTRA_MEMBER")),
        ("missing", Some("MISSING_MEMBER")),
        ("edited", Some("PACK_ID_MISMATCH")),
        ("bad-id", Some("EXPECTED_ID_MISMATCH")),
        ("syntax", None),
        ("malformed", None),
        ("missing-manifest", None),
    ] {
        let (temp, directory, manifest) = seal(&[("summary.json", CPI_SUMMARY)]);
        let mut expected = manifest.pack_id.clone();
        match case {
            "tamper" => fs::write(directory.join("summary.json"), "UNVERIFIED").unwrap(),
            "extra" => fs::write(directory.join("extra.txt"), "UNVERIFIED").unwrap(),
            "missing" => fs::remove_file(directory.join("summary.json")).unwrap(),
            "missing-manifest" => fs::remove_file(directory.join("manifest.json")).unwrap(),
            "malformed" => fs::write(directory.join("manifest.json"), "{").unwrap(),
            "edited" => {
                let mut manifest = manifest.clone();
                manifest.note = Some("UNVERIFIED".into());
                fs::write(
                    directory.join("manifest.json"),
                    manifest.to_canonical_bytes(),
                )
                .unwrap();
            }
            "bad-id" => expected = format!("sha256:{}", "0".repeat(64)),
            "syntax" => expected = "invalid-id".into(),
            _ => unreachable!(),
        }
        let out = temp.path().join("refused.md");
        let refusal = brief(
            &directory,
            &[
                "--training",
                "--json",
                "--expect-id",
                &expected,
                "--out",
                out.to_str().unwrap(),
            ],
        );
        assert_eq!(refusal.status.code(), Some(2), "{case}");
        assert!(!out.exists(), "{case}");
        if case == "syntax" {
            assert!(refusal.stdout.is_empty());
            assert!(String::from_utf8_lossy(&refusal.stderr).contains("64 lowercase hex"));
            continue;
        }
        let envelope: Value = serde_json::from_slice(&refusal.stdout).unwrap();
        assert_eq!(envelope["refusal"]["code"], "E_BAD_PACK", "{case}");
        if let Some(code) = finding {
            let invalid = envelope["refusal"]["detail"]["verify_report"]["invalid"]
                .as_array()
                .unwrap();
            assert!(
                invalid.iter().any(|item| item["code"] == code),
                "{case}: {invalid:?}"
            );
        }
        assert!(!String::from_utf8_lossy(&refusal.stdout).contains("UNVERIFIED"));
    }
    let (_temp, directory, manifest) = seal(&[("summary.json", CPI_SUMMARY)]);
    fs::write(directory.join("summary.json"), "CHANGED").unwrap();
    let output = brief(&directory, &[]);
    let refused = brief_in_memory(
        &manifest,
        &[("summary.json", b"CHANGED")],
        &BriefOptions::default(),
    )
    .unwrap_err();
    assert_eq!(
        std::str::from_utf8(&output.stdout).unwrap().trim_end(),
        refused.to_json()
    );
}
