use clap::{Args, ColorChoice, Parser, Subcommand, ValueEnum};
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "pack",
    about = "Seal lockfiles, reports, rules, and registry artifacts into one immutable, self-verifiable evidence pack.",
    version,
    override_usage = "pack [OPTIONS] <COMMAND>\n       pack --robot-triage\n       pack capabilities --json\n       pack robot-docs guide\n       pack seal <ARTIFACT>... [OPTIONS]\n       pack verify <PACK_DIR> [OPTIONS]\n       pack brief <PACK_DIR> [OPTIONS]\n       pack render <PACK_DIR> --format <html|md> --out <FILE>\n       pack inspect <PACK_DIR> [OPTIONS]\n       pack diff <A> <B> [OPTIONS]\n       pack archive <export|import> ...\n       pack witness <query|last|count> [OPTIONS]\n       pack doctor <health|capabilities|robot-docs> [OPTIONS]"
)]
#[command(color = ColorChoice::Never)]
pub struct Cli {
    /// Print compiled operator.json and exit.
    #[arg(long, global = true)]
    pub describe: bool,

    /// Print pack.v0 JSON Schema and exit.
    #[arg(long, global = true)]
    pub schema: bool,

    /// Suppress witness ledger recording.
    #[arg(long, global = true)]
    pub no_witness: bool,

    /// Emit one-call machine triage for headless agents.
    #[arg(long = "robot-triage")]
    pub robot_triage: bool,

    #[command(subcommand)]
    pub command: Option<Command>,
}

#[derive(Subcommand, Debug)]
pub enum Command {
    /// Seal artifacts into an evidence pack directory.
    Seal {
        /// Files or directories to include.
        #[arg(required = true)]
        artifacts: Vec<PathBuf>,

        /// Canonical output directory (default: ~/.cmdrvl/state/pack/<pack_id>/).
        #[arg(long = "out", visible_alias = "output")]
        output: Option<PathBuf>,

        /// Optional annotation in manifest.
        #[arg(long)]
        note: Option<String>,

        /// Reproducible manifest creation timestamp (RFC3339, normalized to UTC).
        #[arg(long, value_name = "RFC3339")]
        created: Option<String>,

        /// Optional canonical outcome anchor (must start with cmdrvl://).
        #[arg(long, value_name = "TAG")]
        outcome: Option<String>,
    },

    /// Verify pack integrity (members + pack_id).
    Verify {
        /// Path to the pack directory.
        pack_dir: PathBuf,

        /// Require the pack id recomputed from the manifest to equal this pinned id
        /// (sha256: and 64 lowercase hex characters). A different id is INVALID (exit 1).
        #[arg(long = "expect-id", value_name = "PACK_ID", value_parser = parse_pack_id)]
        expect_id: Option<String>,

        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Summarize verified evidence for agents and training corpora.
    Brief {
        /// Path to the pack directory.
        pack_dir: PathBuf,

        /// Write to a new file outside the pack.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Require the recomputed pack ID to match a trusted ID.
        #[arg(long, value_parser = parse_pack_id)]
        expect_id: Option<String>,

        /// Maximum data rows per table. Zero disables row previews.
        #[arg(long, default_value_t = crate::brief::BriefOptions::default().max_rows)]
        max_rows: usize,

        /// Limit the Markdown to this many Unicode characters (minimum 256).
        #[arg(long, value_parser = parse_brief_limit)]
        max_chars: Option<usize>,

        /// Omit artifact paths, hashes, and the drill-down inventory from training text.
        #[arg(long, visible_alias = "strip-hashes")]
        training: bool,

        /// Include a verified Markdown member by its exact pack path. Repeat to include more.
        #[arg(long, value_name = "PATH")]
        include_context: Vec<String>,

        /// Opt into including selected context in training output.
        #[arg(long)]
        allow_context_in_training: bool,

        /// Emit the structured pack.brief.v0 JSON report.
        #[arg(long)]
        json: bool,
    },

    /// Render a verified pack as a self-contained audit dossier.
    Render {
        /// Path to the pack directory.
        pack_dir: PathBuf,

        /// Dossier format.
        #[arg(long, value_enum)]
        format: RenderFormat,

        /// Output file to write.
        #[arg(long)]
        out: PathBuf,
    },

    /// Inspect pack metadata without verifying integrity.
    Inspect {
        /// Path to the pack directory.
        pack_dir: PathBuf,

        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Deterministically diff two packs.
    Diff {
        /// First pack directory.
        a: PathBuf,

        /// Second pack directory.
        b: PathBuf,

        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Export or import deterministic archive wrappers.
    Archive {
        #[command(subcommand)]
        command: ArchiveCommand,
    },

    /// Query witness ledger.
    Witness {
        #[command(subcommand)]
        command: WitnessCommand,
    },

    /// Print the machine-readable pack capability contract.
    Capabilities(TopLevelCapabilitiesArgs),

    /// Print paste-ready operating notes for agents.
    RobotDocs {
        #[command(subcommand)]
        action: Option<RobotDocsAction>,
    },

    /// Run read-only diagnostics for agents and operators.
    Doctor {
        /// Emit machine-readable triage JSON for agents.
        #[arg(long = "robot-triage")]
        robot_triage: bool,

        /// Refuse safely; repair mode is not available in this release.
        #[arg(long, hide = true)]
        fix: bool,

        /// Output health as JSON when no doctor subcommand is provided.
        #[arg(long)]
        json: bool,

        #[command(subcommand)]
        action: Option<DoctorAction>,
    },
}

/// Accept exactly the form `pack seal` writes. Nothing is trimmed or case-folded, so a mistyped
/// pin is a usage error instead of a different comparison.
fn parse_pack_id(value: &str) -> Result<String, String> {
    crate::verify::validate_pack_id(value)?;
    Ok(value.to_string())
}

fn parse_brief_limit(value: &str) -> Result<usize, String> {
    value
        .parse::<usize>()
        .ok()
        .filter(|size| *size >= 256)
        .ok_or_else(|| "expected an integer of at least 256".into())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, ValueEnum)]
pub enum RenderFormat {
    Html,
    Md,
}

#[derive(Args, Debug)]
pub struct TopLevelCapabilitiesArgs {
    /// Output JSON.
    #[arg(long)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum RobotDocsAction {
    /// Print the agent operating guide.
    Guide,
}

#[derive(Subcommand, Debug)]
pub enum DoctorAction {
    /// Run read-only health checks.
    Health {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },

    /// Describe supported doctor capabilities.
    Capabilities {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },

    /// Emit the machine-readable triage report.
    Triage {
        /// Output JSON.
        #[arg(long)]
        json: bool,
    },

    /// Print agent-oriented doctor documentation.
    RobotDocs,
}

#[derive(Subcommand, Debug)]
pub enum ArchiveCommand {
    /// Export a pack directory to a deterministic tar archive.
    Export {
        /// Pack directory to archive.
        pack_dir: PathBuf,

        /// Output archive file.
        #[arg(long)]
        out: PathBuf,
    },

    /// Import a deterministic tar archive into a pack directory.
    Import {
        /// Archive file to import.
        archive: PathBuf,

        /// Output pack directory.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand, Debug)]
pub enum WitnessCommand {
    /// Query witness records with optional filters.
    Query {
        #[command(flatten)]
        filters: WitnessFilters,

        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Show the last witness record.
    Last {
        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },

    /// Count witness records.
    Count {
        #[command(flatten)]
        filters: WitnessFilters,

        /// Output as JSON.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args, Debug, Clone, Default)]
pub struct WitnessFilters {
    /// Restrict matches to a specific tool. Defaults to pack rows.
    #[arg(long)]
    pub tool: Option<String>,

    /// Only include records at or after this RFC3339 timestamp.
    #[arg(long)]
    pub since: Option<String>,

    /// Only include records at or before this RFC3339 timestamp.
    #[arg(long)]
    pub until: Option<String>,

    /// Only include records with this outcome.
    #[arg(long)]
    pub outcome: Option<String>,

    /// Only include records whose inputs include this hash.
    #[arg(long = "input-hash")]
    pub input_hash: Option<String>,
}
