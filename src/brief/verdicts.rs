use std::collections::{BTreeMap, BTreeSet};

use super::{array, array_len, clean, get, scalar, BriefMode, BriefVerdict, Node};

const ORDER: &[&str] = &[
    "assess",
    "coverage",
    "verify",
    "rvl",
    "chart",
    "convergence",
    "twinning",
    "airlock",
    "benchmark",
];
const SAMPLE_LIMIT: usize = 5;

pub(super) fn order(kind: &str) -> usize {
    ORDER
        .iter()
        .position(|item| *item == kind)
        .unwrap_or(ORDER.len())
}

pub(super) fn extract(doc: &Node<'_>, path: &str, agent: bool) -> Option<BriefVerdict> {
    let version = get(
        doc,
        &["version", "schema_version", "manifest_version", "event"],
    )?;
    let kind = match version.as_str() {
        "assess.v0" => "assess",
        "coverage.report.v0" => "coverage",
        "verify.report.v1" | "verify.v0" => "verify",
        "rvl.v0" => "rvl",
        "chart.report.v0" => "chart",
        "convergence.v0" => "convergence",
        "twinning.twin-pair-proof.v0" | "twinning.v0" | "twinning.snowflake-report.v0" => {
            "twinning"
        }
        "airlock.v0" | "airlock.v0.2" | "airlock.v0.3" | "airlock.v0.4" => "airlock",
        "benchmark.v0" => "benchmark",
        _ => return None,
    };
    let mut details = BTreeMap::new();
    for (parent, fields) in [("spec", &["id", "claim_type"][..]), ("policy", &["id"][..])] {
        copy(&mut details, doc.get(parent), fields);
    }
    match kind {
        "assess" => {
            copy(&mut details, Some(doc), &["matched_rule"]);
            let codes: BTreeSet<_> = array(doc.get("risk_factors"))
                .iter()
                .filter_map(|risk| get(risk, &["code"]))
                .collect();
            if !codes.is_empty() {
                details.insert(
                    "risk_factors".into(),
                    codes.into_iter().collect::<Vec<_>>().join(", "),
                );
            }
        }
        "coverage" => coverage(doc, &mut details),
        "verify" | "benchmark" => verify(doc, &mut details),
        "rvl" => rvl(doc, &mut details),
        "chart" => chart(doc, &mut details),
        "convergence" => {
            copy(
                &mut details,
                Some(doc),
                &["policy_id", "n_indep", "conflicts", "divergence"],
            );
            copy(
                &mut details,
                doc.get("totals"),
                &[
                    "buckets",
                    "converged",
                    "converging",
                    "single_source",
                    "conflicted",
                    "escalated",
                ],
            );
            for key in ["conflicts", "divergence"] {
                if let Some(count) = doc.get(key).and_then(array_len) {
                    details.insert(key.into(), count.to_string());
                }
            }
        }
        "twinning" => twinning(doc, &mut details),
        "airlock" => {
            copy(
                &mut details,
                Some(doc),
                &["bytes_crossed", "bytes_not_crossed"],
            );
            let local_reads = get(doc, &["LOCAL_READS_CLEAN", "local_reads_clean"]);
            insert(&mut details, "local_reads_clean", local_reads);
            let not_crossed = doc
                .get("not_crossed")
                .or_else(|| doc.get("bytes_not_crossed"));
            insert(
                &mut details,
                "not_crossed",
                not_crossed.and_then(|value| {
                    array_len(value)
                        .map(crate::render::field_count)
                        .or_else(|| scalar(value))
                }),
            );
            let signer = get(doc, &["signer", "signed_by"]).or_else(|| {
                doc.get("signature")
                    .and_then(|signature| get(signature, &["signer", "algorithm"]))
            });
            insert(&mut details, "signer", signer);
        }
        _ => {}
    }
    let mode = if agent {
        BriefMode::Agent
    } else {
        BriefMode::Training
    };
    details = details
        .into_iter()
        .filter_map(|(key, value)| {
            let key = clean(&key, mode);
            let value = clean(&value, mode);
            (!key.is_empty() && !value.is_empty()).then_some((key, value))
        })
        .collect();
    Some(BriefVerdict {
        kind,
        path: agent.then(|| super::without_hashes(path)),
        outcome: get(
            doc,
            &[
                "decision_band",
                "achieved_claim",
                "outcome",
                "status",
                "verdict",
                "claim",
            ],
        )
        .map(|value| clean(&value, mode))
        .filter(|value| !value.is_empty()),
        details,
    })
}

fn coverage(doc: &Node<'_>, details: &mut BTreeMap<String, String>) {
    let metrics = doc.get("metrics").unwrap_or(doc);
    copy(
        details,
        metrics.get("universe"),
        &[
            "basis",
            "observed_entities",
            "claimed_universe_entities",
            "matched_entities",
            "missing_entities",
            "extra_entities",
            "entity_coverage_ratio",
            "mass_coverage_ratio",
            "unexplained_gap",
            "over_coverage_delta",
            "governing_universe",
            "universe_agreement_jaccard",
        ],
    );
    copy(
        details,
        metrics
            .get("sample_adequacy")
            .or_else(|| metrics.get("sample")),
        &[
            "n",
            "n_indep",
            "n_eff",
            "top_1_weight_share",
            "top_3_weight_share",
        ],
    );
    if let Some(Node::Object(signals)) = doc.get("policy_signals") {
        let signals: Vec<_> = signals
            .iter()
            .filter_map(|(key, value)| {
                let value = scalar(value)?;
                (!matches!(value.as_str(), "NOT_APPLICABLE" | "NOT_EVALUATED"))
                    .then(|| format!("{key}={value}"))
            })
            .collect();
        if !signals.is_empty() {
            details.insert("policy_signals".into(), signals.join(", "));
        }
    }
    let rosters = array(metrics.get("rosters"));
    for key in ["missing_sample", "extra_sample"] {
        let mut displayed = false;
        for (index, roster) in rosters.iter().enumerate() {
            let sample = bounded(array(roster.get(key)).iter().filter_map(coverage_key));
            if let Some(sample) = sample {
                let name =
                    get(roster, &["name", "id"]).unwrap_or_else(|| format!("roster {}", index + 1));
                details.insert(format!("{key} ({name})"), sample);
                displayed = true;
            }
        }
        if !displayed {
            insert(
                details,
                key,
                bounded(array(doc.get(key)).iter().filter_map(coverage_key)),
            );
        }
    }
}

fn coverage_key(node: &Node<'_>) -> Option<String> {
    if let Node::Array(parts) = node {
        return Some(
            parts
                .iter()
                .filter_map(scalar)
                .collect::<Vec<_>>()
                .join(" / "),
        );
    }
    scalar(node)
}

fn verify(doc: &Node<'_>, details: &mut BTreeMap<String, String>) {
    insert(
        details,
        "id",
        get(doc, &["constraint_set_id", "benchmark_id"]),
    );
    let summary = doc.get("summary").unwrap_or(doc);
    insert(
        details,
        "passed",
        get(summary, &["passed_rules", "passed", "pass_count"]),
    );
    insert(
        details,
        "failed",
        get(summary, &["failed_rules", "failed", "fail_count"]),
    );
    let failed = array(doc.get("results")).iter().filter_map(|result| {
        let failed = get(result, &["outcome", "status", "verdict"])
            .is_some_and(|status| status.eq_ignore_ascii_case("fail"))
            || get(result, &["passed"]).as_deref() == Some("false");
        if failed {
            get(result, &["rule_id", "rule_name", "name"])
        } else {
            None
        }
    });
    insert(details, "failed_rules", bounded(failed));
}

fn rvl(doc: &Node<'_>, details: &mut BTreeMap<String, String>) {
    copy(
        details,
        doc.get("counts").or(Some(doc)),
        &["rows_old", "rows_new", "rows_aligned"],
    );
    let changes = get(doc, &["field_change_count"]).or_else(|| {
        doc.get("field_changes")
            .and_then(array_len)
            .map(|count| count.to_string())
    });
    insert(details, "field_change_count", changes);
    let contributors = array(doc.get("contributors"))
        .iter()
        .filter_map(|contributor| {
            let facts = [
                get(contributor, &["column", "field"]),
                get(contributor, &["contribution"]).map(|value| format!("contribution {value}")),
                get(contributor, &["share"]).map(|value| format!("share {value}")),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
            (!facts.is_empty()).then(|| facts.join(", "))
        });
    insert(details, "contributors", bounded(contributors));
}

fn chart(doc: &Node<'_>, details: &mut BTreeMap<String, String>) {
    copy(
        details,
        doc.get("policy_signals"),
        &[
            "admissibility_band",
            "grounding_tier",
            "geometry_band",
            "data_band",
            "label_band",
            "disclosure_band",
        ],
    );
    let audit = doc.get("audit");
    copy(details, audit, &["max_geometry_residual_px"]);
    if let Some(findings) = audit.and_then(|audit| audit.get("findings")) {
        insert(
            details,
            "finding_count",
            array_len(findings).map(|count| count.to_string()),
        );
        insert(
            details,
            "findings",
            bounded(array(Some(findings)).iter().filter_map(|finding| {
                get(finding, &["code", "message"]).or_else(|| scalar(finding))
            })),
        );
    }
    copy(
        details,
        doc.get("inputs").and_then(|inputs| inputs.get("data")),
        &["lock_verified"],
    );
}

fn twinning(doc: &Node<'_>, details: &mut BTreeMap<String, String>) {
    insert(details, "id", get(doc, &["proof_id"]));
    copy(
        details,
        doc.get("counts").or(Some(doc)),
        &["passed", "failed", "skipped"],
    );
    if let Some(Node::Array(cases)) = doc.get("cases") {
        let statuses: Vec<_> = cases
            .iter()
            .filter_map(|case| get(case, &["verdict", "outcome"]))
            .collect();
        let counts = crate::render::tally_twin_cases(statuses.iter().map(String::as_str));
        for (key, count) in ["passed", "failed", "skipped"].into_iter().zip(counts) {
            details.insert(key.into(), count.to_string());
        }
    }
}

fn copy(details: &mut BTreeMap<String, String>, node: Option<&Node<'_>>, keys: &[&str]) {
    if let Some(node) = node {
        for key in keys {
            insert(details, key, get(node, &[*key]));
        }
    }
}

fn insert(details: &mut BTreeMap<String, String>, key: &str, value: Option<String>) {
    if let Some(value) = value {
        details.insert(key.into(), value);
    }
}

fn bounded(mut values: impl Iterator<Item = String>) -> Option<String> {
    let sample: Vec<_> = values.by_ref().take(SAMPLE_LIMIT).collect();
    if sample.is_empty() {
        return None;
    }
    let more = values.count();
    let text = sample.join(" · ");
    Some(if more == 0 {
        text
    } else {
        format!("{text} (+{more} more)")
    })
}
