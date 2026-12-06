//! Concise, deterministic context extracted from verified evidence packs.

mod tabular;
mod verdicts;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{json, Value};

use crate::exact_json::{self, Node};
use crate::refusal::{RefusalCode, RefusalEnvelope};
use crate::seal::manifest::Manifest;
use crate::verify::{verify_manifest_members, VerifyOutcome, VerifyReport};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum BriefMode {
    #[default]
    Agent,
    Training,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefOptions {
    pub mode: BriefMode,
    pub max_rows: usize,
    pub max_chars: Option<usize>,
    /// Exact manifest paths to verified Markdown members.
    pub include_context: Vec<String>,
    /// Allow the selected Markdown to appear in the training brief.
    pub allow_context_in_training: bool,
}

impl Default for BriefOptions {
    fn default() -> Self {
        Self {
            mode: BriefMode::Agent,
            max_rows: 12,
            max_chars: None,
            include_context: Vec::new(),
            allow_context_in_training: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BriefOutput {
    pub pack_id: String,
    pub member_count: usize,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BriefReport {
    pub version: &'static str,
    pub mode: BriefMode,
    pub verified: bool,
    pub pack_id: String,
    pub created: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub primary_outcome_tag: Option<String>,
    pub title: String,
    pub summary: BTreeMap<String, String>,
    pub verdicts: Vec<BriefVerdict>,
    pub tables: Vec<BriefTable>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub context_members: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub drill_down: Vec<BriefMember>,
    pub truncated: bool,
    pub markdown: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BriefVerdict {
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    pub details: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BriefTable {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub rows: usize,
    pub columns: Vec<String>,
    pub inlined: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BriefMember {
    pub path: String,
    pub kind: String,
    pub bytes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub records: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub frozen: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rows: Option<usize>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub columns: Vec<String>,
}

/// Verify and summarize a complete member set without filesystem or witness I/O.
pub fn brief_in_memory(
    manifest: &Manifest,
    member_bytes: &[(&str, &[u8])],
    options: &BriefOptions,
) -> Result<BriefOutput, Box<RefusalEnvelope>> {
    let report = brief_report_in_memory(manifest, member_bytes, options)?;
    Ok(BriefOutput {
        pack_id: report.pack_id,
        member_count: manifest.member_count,
        markdown: report.markdown,
    })
}

/// Verify and summarize a complete member set into a typed report.
pub fn brief_report_in_memory(
    manifest: &Manifest,
    member_bytes: &[(&str, &[u8])],
    options: &BriefOptions,
) -> Result<BriefReport, Box<RefusalEnvelope>> {
    require_verified(verify_manifest_members(manifest, member_bytes))?;
    build_report(manifest, member_bytes, options)
}

fn require_verified(report: VerifyReport) -> Result<(), Box<RefusalEnvelope>> {
    let code = match report.outcome {
        VerifyOutcome::OK => return Ok(()),
        VerifyOutcome::INVALID => 1,
        VerifyOutcome::REFUSAL => 2,
    };
    Err(unverified(
        json!({"verify_exit_code": code, "verify_report": report}),
    ))
}

fn unverified(detail: Value) -> Box<RefusalEnvelope> {
    Box::new(RefusalEnvelope::new(
        RefusalCode::BadPack,
        Some("Cannot brief an unverified pack".into()),
        Some(detail),
    ))
}

const SUMMARY_FIELDS: &[(&str, &str)] = &[
    ("question", "Question"),
    ("headline_value", "Headline"),
    ("headline_period", "Headline period"),
    ("headline_date", "Headline date"),
    ("previous_value", "Previous value"),
    ("previous_date", "Previous date"),
    ("units", "Units"),
    ("pack_mode", "Pack mode"),
    ("provider_name", "Source"),
    ("official_source_url", "Official source"),
    ("latest_fetched_at", "Latest fetch"),
    ("revision_note", "Revision note"),
];

fn build_report(
    manifest: &Manifest,
    member_bytes: &[(&str, &[u8])],
    options: &BriefOptions,
) -> Result<BriefReport, Box<RefusalEnvelope>> {
    if options.max_chars.is_some_and(|limit| limit < 256) {
        return Err(Box::new(RefusalEnvelope::new(
            RefusalCode::BadPack,
            Some("max_chars must be at least 256".into()),
            None,
        )));
    }
    let agent = options.mode == BriefMode::Agent;
    let bytes: BTreeMap<_, _> = member_bytes.iter().copied().collect();
    let context = domain_context(&bytes, options)?;
    let mut members: Vec<_> = manifest.members.iter().collect();
    members.sort_by_key(|member| &member.path);
    let has_series = members.iter().any(|member| {
        tabular::basename(&member.path) == "series.csv"
            && tabular::read_csv(bytes[member.path.as_str()], 0).is_some_and(|table| table.rows > 0)
    });

    let mut title = None;
    let mut summary = BTreeMap::new();
    let mut lineage = Vec::new();
    let mut evidence = Vec::new();
    let mut verdicts = Vec::new();
    let mut tables = Vec::new();
    let mut data = String::new();
    let mut drill_down = Vec::new();

    for member in members {
        let content = bytes[member.path.as_str()];
        let path = member.path.as_str();
        let version = member.artifact_version.clone();
        let mut entry = BriefMember {
            path: path.to_owned(),
            kind: member_kind(path, &member.member_type).into(),
            bytes: content.len(),
            artifact_version: version,
            records: None,
            frozen: member.profile_frozen,
            rows: None,
            columns: Vec::new(),
        };
        if tabular::is_csv(path) {
            if let Some(table) = tabular::read_csv(content, options.max_rows) {
                let facts = tabular::summarize(&mut data, path, table, options, has_series);
                entry.rows = Some(facts.rows);
                entry.columns.clone_from(&facts.columns);
                tables.push(facts);
            } else {
                entry.kind = "unparseable CSV".into();
            }
        } else if let Some(doc) = std::str::from_utf8(content)
            .ok()
            .filter(|text| text.trim_start().starts_with(['{', '[']))
            .and_then(exact_json::parse)
        {
            let version = get(&doc, &["schema_version", "version", "manifest_version"]);
            if entry.artifact_version.is_none() {
                entry.artifact_version.clone_from(&version);
            }
            entry.records = array_len(&doc).or_else(|| doc.get("receipts").and_then(array_len));
            match version.as_deref() {
                Some("cmdrvl.stats_summary.v1") => {
                    if title.is_none() {
                        title = get(&doc, &["title"]);
                    }
                    for (key, _) in SUMMARY_FIELDS {
                        if let Some(value) = get(&doc, &[*key]) {
                            summary.entry((*key).to_owned()).or_insert(value);
                        }
                    }
                }
                Some("cmdrvl.stats_lineage.v2") => extract_lineage(&mut lineage, &doc, agent),
                Some("cmdrvl.evidence_receipt.v1") => {
                    evidence.push(receipt_summary(&doc, entry.records))
                }
                Some("lock.v0") => evidence.extend(lock_summary(&doc, agent)),
                _ => {}
            }
            if let Some(verdict) = verdicts::extract(&doc, path, agent) {
                verdicts.push(verdict);
            }
        }
        if agent {
            drill_down.push(entry);
        }
    }

    verdicts.sort_by_key(|verdict| verdicts::order(verdict.kind));
    let mode = options.mode;
    let display_title = title
        .as_deref()
        .or(manifest.primary_outcome_tag.as_deref())
        .or(manifest.note.as_deref())
        .map(|title| clean(title, mode))
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| "Evidence Pack Brief".into());
    summary.retain(|_, value| {
        *value = clean(value, mode);
        !value.is_empty()
    });

    let mut markdown = format!(
        "# {}\n\n- Status: VERIFIED\n",
        markdown_text(&display_title)
    );
    if agent {
        bullet(&mut markdown, "Pack ID", &manifest.pack_id);
    }
    bullet(&mut markdown, "Created", &clean(&manifest.created, mode));
    if let Some(anchor) = &manifest.primary_outcome_tag {
        bullet(&mut markdown, "Outcome anchor", &clean(anchor, mode));
    }
    if let Some(note) = &manifest.note {
        bullet(&mut markdown, "Note", &clean(note, mode));
    }
    for (key, label) in SUMMARY_FIELDS {
        if let Some(value) = summary.get(*key) {
            bullet(&mut markdown, label, value);
        }
    }
    section(&mut markdown, "Lineage", &lineage, mode);
    section(&mut markdown, "Evidence Scope", &evidence, mode);
    if !verdicts.is_empty() {
        markdown.push_str("\n## Epistemic Verdicts\n\n");
        for verdict in &verdicts {
            let mut text = verdict.kind.to_owned();
            if let Some(id) = verdict.path.as_ref().or_else(|| verdict.details.get("id")) {
                let _ = write!(text, " ({id})");
            }
            if let Some(outcome) = &verdict.outcome {
                let _ = write!(text, ": {outcome}");
            }
            let _ = writeln!(markdown, "- {}", markdown_text(&text));
            for (key, value) in &verdict.details {
                if key == "id" && !agent {
                    continue;
                }
                let _ = writeln!(
                    markdown,
                    "  - {}: {}",
                    markdown_text(key),
                    markdown_text(value)
                );
            }
        }
    }
    markdown.push_str(&data);
    if !context.is_empty() {
        markdown.push_str("\n## Domain Context\n");
        for (_, prose) in &context {
            markdown.push('\n');
            if let Some((cut, _)) = prose.char_indices().nth(4_000) {
                markdown.push_str(&prose[..cut]);
                markdown.push_str("\n\n[context truncated]\n");
            } else {
                markdown.push_str(prose);
                if !prose.ends_with('\n') {
                    markdown.push('\n');
                }
            }
        }
    }
    if !drill_down.is_empty() {
        markdown.push_str("\n## Available pack members (drill-down)\n\n");
        for member in &drill_down {
            let mut info = format!("{} — {}", member.path, member.kind);
            if let Some(rows) = member.rows {
                let _ = write!(
                    info,
                    ", {rows} rows × {} cols ({})",
                    member.columns.len(),
                    member.columns.join(", ")
                );
            } else {
                let _ = write!(info, ", {} bytes", member.bytes);
                if let Some(version) = &member.artifact_version {
                    let _ = write!(info, ", {version}");
                }
                if let Some(records) = member.records {
                    let _ = write!(info, ", {records} records");
                }
                if member.frozen == Some(true) {
                    info.push_str(", frozen");
                }
            }
            let _ = writeln!(markdown, "- {}", markdown_text(&without_hashes(&info)));
        }
    }
    let truncated = options
        .max_chars
        .is_some_and(|limit| truncate(&mut markdown, limit));
    Ok(BriefReport {
        version: "pack.brief.v0",
        mode,
        verified: true,
        pack_id: manifest.pack_id.clone(),
        created: manifest.created.clone(),
        primary_outcome_tag: manifest.primary_outcome_tag.clone(),
        title: display_title,
        summary,
        verdicts,
        tables,
        context_members: context
            .into_iter()
            .map(|(path, _)| path.to_owned())
            .collect(),
        drill_down,
        truncated,
        markdown,
    })
}

fn domain_context<'a>(
    bytes: &BTreeMap<&str, &'a [u8]>,
    options: &'a BriefOptions,
) -> Result<Vec<(&'a str, &'a str)>, Box<RefusalEnvelope>> {
    if options.allow_context_in_training
        && (options.mode != BriefMode::Training || options.include_context.is_empty())
    {
        return Err(context_refusal(
            "--allow-context-in-training requires --training and --include-context",
            None,
        ));
    }
    if options.mode == BriefMode::Training
        && !options.include_context.is_empty()
        && !options.allow_context_in_training
    {
        return Err(context_refusal(
            "Training context requires explicit opt-in (--allow-context-in-training)",
            None,
        ));
    }
    let paths: BTreeSet<_> = options.include_context.iter().map(String::as_str).collect();
    paths
        .into_iter()
        .map(|path| {
            let bytes = bytes
                .get(path)
                .ok_or_else(|| context_refusal("Context path is not a pack member", Some(path)))?;
            if !path
                .rsplit_once('.')
                .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("md"))
            {
                return Err(context_refusal(
                    "Context member must be Markdown (.md)",
                    Some(path),
                ));
            }
            let text = std::str::from_utf8(bytes)
                .map_err(|_| context_refusal("Context member must be UTF-8", Some(path)))?;
            let text = text.strip_prefix('\u{feff}').unwrap_or(text);
            let prose = strip_context_frontmatter(text).ok_or_else(|| {
                context_refusal("Context member has unclosed YAML frontmatter", Some(path))
            })?;
            if prose.trim_start().starts_with("# Pack audit dossier") {
                return Err(context_refusal(
                    "Context member is a pack audit dossier",
                    Some(path),
                ));
            }
            Ok((path, prose))
        })
        .collect()
}

fn strip_context_frontmatter(text: &str) -> Option<&str> {
    let mut lines = text.split_inclusive('\n');
    let Some(opening) = lines.next() else {
        return Some(text);
    };
    if opening.trim_end_matches(['\r', '\n']) != "---" {
        return Some(text);
    }
    let mut offset = opening.len();
    for line in lines {
        offset += line.len();
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some(&text[offset..]);
        }
    }
    None
}

fn context_refusal(message: &str, path: Option<&str>) -> Box<RefusalEnvelope> {
    Box::new(RefusalEnvelope::new(
        RefusalCode::BadPack,
        Some(message.into()),
        path.map(|path| json!({"path": path})),
    ))
}

fn extract_lineage(lines: &mut Vec<String>, doc: &Node<'_>, agent: bool) {
    for hop in array(doc.get("hops")) {
        let Some(stage) = get(hop, &["stage"]) else {
            continue;
        };
        let step = get(hop, &["step"]);
        let mut text = step.map_or_else(|| stage.clone(), |step| format!("{step}. {stage}"));
        if let Some(detail) = get(hop, &["detail"]) {
            let _ = write!(text, " — {detail}");
        }
        if agent {
            if let Some(entity) = get(hop, &["entity_key"]) {
                let _ = write!(text, " ({entity})");
            }
        }
        lines.push(text);
    }
    if let Some(admissibility) = doc.get("admissibility") {
        let facts = facts(
            admissibility,
            &[("confidence", "confidence"), ("determinism", "determinism")],
        );
        if !facts.is_empty() {
            lines.push(format!("Admissibility — {}", facts.join(", ")));
        }
    }
}

fn receipt_summary(doc: &Node<'_>, count: Option<usize>) -> String {
    let mut summary = facts(
        doc,
        &[
            ("provider", "provider"),
            ("seal_scope", "scope"),
            ("hash_rule", "hash rule"),
            ("captured_at", "captured"),
        ],
    );
    if let Some(count) = count {
        summary.insert(0, format!("{count} source receipts"));
    }
    summary.join(", ")
}

fn lock_summary(doc: &Node<'_>, agent: bool) -> Option<String> {
    let inputs = ["members", "inputs", "files", "artifacts"]
        .iter()
        .find_map(|key| match doc.get(key) {
            Some(Node::Array(items)) => Some(items.as_slice()),
            _ => None,
        });
    let count =
        get(doc, &["member_count"]).or_else(|| inputs.map(|items| items.len().to_string()))?;
    let mut summary = if count == "1" {
        "1 locked input".to_owned()
    } else {
        format!("{count} locked inputs")
    };
    if agent {
        let names: Vec<_> = inputs
            .unwrap_or_default()
            .iter()
            .filter_map(|input| scalar(input).or_else(|| get(input, &["path", "filename", "name"])))
            .map(|path| path.rsplit(['/', '\\']).next().unwrap_or(&path).to_owned())
            .collect();
        if !names.is_empty() {
            let _ = write!(summary, " ({})", names.join(", "));
        }
    }
    Some(summary)
}

fn facts(doc: &Node<'_>, fields: &[(&str, &str)]) -> Vec<String> {
    fields
        .iter()
        .filter_map(|(key, label)| get(doc, &[*key]).map(|value| format!("{label}: {value}")))
        .collect()
}

fn member_kind<'a>(path: &str, detected: &'a str) -> &'a str {
    if matches!(detected, "profile" | "report") {
        return detected;
    }
    match path
        .rsplit('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "csv" => "csv",
        "json" => "json",
        "js" | "mjs" => "javascript",
        "sql" => "sql",
        "yaml" | "yml" if path.ends_with(".fp.yaml") || path.ends_with(".fp.yml") => "fingerprint",
        "yaml" | "yml" => "yaml",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => detected,
    }
}

fn bullet(output: &mut String, label: &str, value: &str) {
    if !value.is_empty() {
        let _ = writeln!(output, "- {label}: {}", markdown_text(value));
    }
}

fn section(output: &mut String, title: &str, lines: &[String], mode: BriefMode) {
    let mut lines = lines
        .iter()
        .map(|line| clean(line, mode))
        .filter(|line| !line.is_empty())
        .peekable();
    if lines.peek().is_some() {
        let _ = writeln!(output, "\n## {title}\n");
        for line in lines {
            let _ = writeln!(output, "- {}", markdown_text(&line));
        }
    }
}

fn truncate(text: &mut String, limit: usize) -> bool {
    if text.char_indices().nth(limit).is_none() {
        return false;
    }
    let marker = format!("\n\n[truncated to {limit} chars]\n");
    let cut = text
        .char_indices()
        .nth(limit - marker.chars().count())
        .unwrap()
        .0;
    let prefix = &text[..cut];
    let boundary = prefix
        .rfind('\n')
        .filter(|boundary| *boundary >= cut / 2)
        .or_else(|| {
            prefix
                .rfind(char::is_whitespace)
                .filter(|boundary| *boundary >= cut / 2)
        })
        .unwrap_or(cut);
    text.truncate(boundary);
    text.push_str(&marker);
    true
}

fn get(doc: &Node<'_>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| doc.get(key).and_then(scalar))
}

fn scalar(node: &Node<'_>) -> Option<String> {
    match node {
        Node::Number(text) => Some((*text).to_owned()),
        Node::Other(Value::String(text)) if !text.trim().is_empty() => Some(text.clone()),
        Node::Other(Value::Bool(value)) => Some(value.to_string()),
        _ => None,
    }
}

fn array<'doc, 'src>(node: Option<&'doc Node<'src>>) -> &'doc [Node<'src>] {
    match node {
        Some(Node::Array(values)) => values,
        _ => &[],
    }
}

fn array_len(node: &Node<'_>) -> Option<usize> {
    match node {
        Node::Array(values) => Some(values.len()),
        _ => None,
    }
}

fn clean(text: &str, mode: BriefMode) -> String {
    let scrubbed = without_hashes(text);
    if mode == BriefMode::Agent {
        return scrubbed.trim().to_owned();
    }
    scrubbed
        .split_whitespace()
        .filter(|word| {
            let word = word.trim_start_matches(['(', '[', '"', '\x60', '\'', '=']);
            let locations = ["aws_s3://", "s3://", "snowflake://", "file://"];
            let local_path = (word.len() > 1 && word.starts_with(['/', '\\']))
                || word.starts_with("./")
                || word.starts_with("../")
                || word
                    .as_bytes()
                    .get(1..3)
                    .is_some_and(|prefix| prefix == b":\\" || prefix == b":/");
            let internal_uri = locations.iter().any(|location| word.contains(location));
            !(local_path || internal_uri)
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn without_hashes(text: &str) -> String {
    let mut output = String::new();
    let mut start = 0;
    for (index, character) in text.char_indices() {
        if character != ':' {
            continue;
        }
        let Some(prefix_len) = ["sha256", "blake3"]
            .iter()
            .find(|prefix| text[start..index].ends_with(**prefix))
            .map(|prefix| prefix.len())
        else {
            continue;
        };
        let length = text.as_bytes()[index + 1..]
            .iter()
            .take_while(|byte| byte.is_ascii_hexdigit())
            .count();
        if length >= 64 {
            output.push_str(&text[start..index - prefix_len]);
            start = index + 1 + length;
        }
    }
    output.push_str(&text[start..]);
    output
}

pub(crate) fn markdown_text(value: &str) -> String {
    let mut markdown = String::new();
    for ch in value.chars() {
        match ch {
            '&' => markdown.push_str("&amp;"),
            '<' => markdown.push_str("&lt;"),
            '>' => markdown.push_str("&gt;"),
            '\\' | '\x60' | '*' | '[' | ']' | '|' | '~' => {
                markdown.push('\\');
                markdown.push(ch);
            }
            ch if ch.is_control() => markdown.push(' '),
            ch => markdown.push(ch),
        }
    }
    markdown
}

#[cfg(feature = "cli")]
pub fn execute_brief(
    pack_dir: &std::path::Path,
    expect_id: Option<&str>,
    options: &BriefOptions,
) -> Result<BriefReport, Box<RefusalEnvelope>> {
    use std::fs;

    let (verify_json, code) = crate::verify::execute_verify_expecting(pack_dir, expect_id, true);
    let report: VerifyReport =
        serde_json::from_str(&verify_json).expect("verify report round trips");
    let verified_id = report.pack_id.clone();
    require_verified(report)?;
    debug_assert_eq!(code, 0);

    let root = fs::canonicalize(pack_dir).map_err(|error| io_refusal(pack_dir, &error))?;
    let manifest_path = root.join("manifest.json");
    let manifest_bytes =
        fs::read(&manifest_path).map_err(|error| io_refusal(&manifest_path, &error))?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).map_err(|error| {
        unverified(json!({"message": format!("Invalid manifest.json: {error}")}))
    })?;
    if Some(manifest.recompute_pack_id().as_str()) != verified_id.as_deref() {
        return Err(unverified(
            json!({"message": "Manifest changed after verification"}),
        ));
    }
    let mut loaded = Vec::with_capacity(manifest.members.len());
    for member in &manifest.members {
        let path = root.join(&member.path);
        let resolved = fs::canonicalize(&path).map_err(|error| io_refusal(&path, &error))?;
        let metadata = fs::symlink_metadata(&path).map_err(|error| io_refusal(&path, &error))?;
        if !resolved.starts_with(&root) || !metadata.is_file() {
            return Err(unverified(
                json!({"message": "Member is not a regular file within the pack", "path": member.path}),
            ));
        }
        let bytes = fs::read(&resolved).map_err(|error| io_refusal(&path, &error))?;
        loaded.push((member.path.as_str(), bytes));
    }
    let members: Vec<_> = loaded
        .iter()
        .map(|(path, bytes)| (*path, bytes.as_slice()))
        .collect();
    // Hash the exact bytes that the summary will consume, including after a file replacement.
    brief_report_in_memory(&manifest, &members, options)
}

#[cfg(feature = "cli")]
pub(crate) fn write_brief(
    pack_dir: &std::path::Path,
    output: &std::path::Path,
    bytes: &[u8],
) -> Result<(), Box<RefusalEnvelope>> {
    use std::io::Write as _;
    use std::path::Path;

    let parent = output
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent = parent
        .canonicalize()
        .map_err(|error| io_refusal(output, &error))?;
    let root = pack_dir
        .canonicalize()
        .map_err(|error| io_refusal(pack_dir, &error))?;
    if parent.starts_with(&root) {
        return Err(Box::new(RefusalEnvelope::new(
            RefusalCode::Io,
            Some("Brief output must be outside the sealed pack".into()),
            None,
        )));
    }
    let mut staged =
        tempfile::NamedTempFile::new_in(&parent).map_err(|error| io_refusal(output, &error))?;
    staged
        .write_all(bytes)
        .map_err(|error| io_refusal(output, &error))?;
    staged
        .persist_noclobber(parent.join(output.file_name().ok_or_else(|| {
            io_refusal(
                output,
                &std::io::Error::from(std::io::ErrorKind::InvalidInput),
            )
        })?))
        .map_err(|error| io_refusal(output, &error.error))?;
    Ok(())
}

#[cfg(feature = "cli")]
fn io_refusal(path: &std::path::Path, error: &std::io::Error) -> Box<RefusalEnvelope> {
    Box::new(RefusalEnvelope::new(
        RefusalCode::Io,
        Some("Could not read or write brief data".into()),
        Some(json!({"path": path, "error": error.to_string()})),
    ))
}
