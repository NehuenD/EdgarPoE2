//! The exact source revision this binary was built from.
//!
//! `build.rs` fills these constants from `EDGAR_GIT_COMMIT` / `EDGAR_GIT_TAG`
//! (set by `tools/package.ps1` and `tools/release.ps1`) or from `git` in the
//! checkout. The About card and the Diagnostics report expose them, so a beta
//! build can always be traced to its exact release tag and commit.

#[allow(dead_code)] // paired with COMMIT/TAG for completeness and tests
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("EDGAR_GIT_COMMIT");
pub const TAG: &str = env!("EDGAR_GIT_TAG");

/// True when the binary was built from a working tree with uncommitted changes.
pub fn dirty() -> bool {
    env!("EDGAR_GIT_DIRTY") == "1"
}

/// The short form used in the About card.
pub fn short_commit() -> &'static str {
    COMMIT.get(..12).unwrap_or(COMMIT)
}

/// `v0.0.0 · abcdef123456` (plus `· modified` for a working-tree build).
pub fn label() -> String {
    let tag = if TAG.is_empty() || TAG == "untagged" {
        "untagged"
    } else {
        TAG
    };
    let suffix = if dirty() { " · modified" } else { "" };
    format!("{tag} · {}{suffix}", short_commit())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_source_identity_is_always_present() {
        assert!(!VERSION.is_empty());
        assert!(!COMMIT.is_empty());
        assert!(!TAG.is_empty());
        assert!(short_commit().len() <= 12);
        assert!(!label().is_empty());
    }
}
