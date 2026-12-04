mod memory;
mod report;
mod schema;

#[cfg(feature = "cli")]
mod checks;
#[cfg(feature = "cli")]
mod command;

#[cfg(feature = "cli")]
pub(crate) use checks::run_checks;
#[cfg(feature = "cli")]
pub use command::{execute_verify, execute_verify_expecting};
pub use memory::{
    verify_manifest_bytes, verify_manifest_members, verify_manifest_members_expecting,
    verify_tar_bytes,
};
pub use report::{VerifyChecks, VerifyOutcome, VerifyReport};
#[cfg(feature = "cli")]
pub(crate) use schema::has_schema_for_version;

pub(crate) fn validate_pack_id(value: &str) -> Result<(), &'static str> {
    if value.strip_prefix("sha256:").is_some_and(|digest| {
        digest.len() == 64
            && digest
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    }) {
        Ok(())
    } else {
        Err("expected sha256: followed by 64 lowercase hex characters")
    }
}
