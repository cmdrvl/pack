# Changelog

## 0.10.0 - 2026-12-06

- `pack brief` can include selected, verified Markdown via repeatable `--include-context` paths. Training briefs also require `--allow-context-in-training`. The same policy is available through the in-memory brief API.
- Newly sealed `coverage.report.v0` artifacts are classified as typed report members. Existing packs retain their original manifests and IDs.

## 0.9.0 - 2026-12-04

- Added `pack brief` for verified Markdown and `pack.brief.v0` JSON. Briefs combine dataset summaries, lineage, receipt counts, report verdicts, and bounded CSV previews. Agent briefs include drill-down paths, and `--training` omits the pack ID and member inventory from the Markdown.
- Library: added `brief::brief_in_memory` and `brief::brief_report_in_memory`, plus loose-file verification through `verify::verify_manifest_bytes`, `verify::verify_manifest_members`, and `verify::verify_manifest_members_expecting`. The library builds for WASM without default features.
- Audit dossiers show Airlock exclusion counts and Ed25519 key fingerprints, and summarize Twinning reports. Newly sealed Twinning reports carry their artifact version and receive schema checks.

- Fixed: numbers in a source report are no longer read as 64-bit floating point for output. A rendered dossier prints `rvl` contributions and shares and `airlock` boundary numbers exactly. A number 0.8.0 printed exactly prints as before, and so does every figure written without an exponent in at most 15 digits. The numbers that print differently are those 0.8.0 got wrong. A number with more digits than a float holds now prints in full: 0.8.0 printed 9007199254740993 as 9007199254740992. 0.8.0 also sometimes read the neighbouring float: this reached doubles that a program printed with up to 17 significant digits, and some numbers of 15 digits or fewer written with an exponent or with trailing zeros, such as -882.05919365661900, printed as -882.0591936566191 in a boundary field.
- Fixed: a JSON file with a recognized `version` that held a number beyond the float range, such as `1e400`, was sealed as type `other` and skipped its schema check. It now retains its type and receives schema validation. Packs already sealed keep their IDs and manifests. Resealing records the new tool version and the updated classification where applicable, which changes the pack ID.
- Library: the `cli` feature (on by default) now holds the command-line code and its dependencies; the binary requires it. Without it the library builds for in-memory use, with `seal::seal_to_tar_bytes`, `verify::verify_tar_bytes` and `render::render_in_memory`.
- Internal: `cmdrvl-core` is pinned at the revision with its exact-decimal type.

## 0.8.0 - 2026-11-27

Versions 0.6.0 to 0.7.2 have no entries here; see their GitHub releases.

- New: `pack verify --expect-id <PACK_ID>` passes only when the pack is intact and its content has that id.
- `pack verify` now accepts `verify ground` reports whose `constraint_hash` is keyed or absent, including ground refusal reports. `verify run` reports are checked as before.
- Library: `VerifyChecks` has a new public field, so code that builds the struct directly must set it.
- Internal: manifest and witness serialization and in-memory hashing come from `cmdrvl-core`; sealed bytes match 0.7.2 in the compatibility tests. The crate forbids `unsafe`.
- Known issue (also in earlier releases): numbers in a source report are read as 64-bit floating point, so a JSON decimal with more than about 16 significant digits can be shown rounded in rendered output. Sealed file bytes and their hashes are not affected.

## 0.5.0 - 2026-05-10

- Removed `pack push` and `pack pull` command surface from the `pack` binary.
- Deleted `src/network/` and dropped the `PACK_DATA_FABRIC_*` environment contract.
- `pack` remains local-first and self-sufficient for `seal`, `verify`, `inspect`, `diff`, `archive`, and `witness`.
- For receipt registration and retrieval, use `cmdrvl context pack emit-receipt` and `cmdrvl context pack pull-receipt`.
