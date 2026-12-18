//! Test build label and source commit, embedded at compile time by build.rs.
//!
//! The label comes from build-label.txt at the repository root. It is shown
//! next to the version in About, the startup log and crash reports, and never
//! replaces the version itself.

/// Test build details as the frontend receives them from `get_build_label`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct BuildLabel {
    /// Test build name such as "0.7.0-beta.1", or None for a regular build.
    pub label: Option<String>,
    /// Short hash of the commit the build was made from, when git was available.
    pub commit: Option<String>,
    /// True when the working tree had uncommitted changes at build time.
    pub dirty: bool,
}

impl BuildLabel {
    /// Commit for display, such as "a1b2c3d with uncommitted changes".
    pub fn commit_text(&self) -> Option<String> {
        let commit = self.commit.as_deref()?;
        Some(if self.dirty {
            format!("{commit} with uncommitted changes")
        } else {
            commit.to_string()
        })
    }

    /// One line for logs and crash reports, such as
    /// "test build 0.7.0-beta.1, commit a1b2c3d". None without a label.
    pub fn summary(&self) -> Option<String> {
        let label = self.label.as_deref()?;
        Some(match self.commit_text() {
            Some(commit) => format!("test build {label}, commit {commit}"),
            None => format!("test build {label}"),
        })
    }
}

/// Turn the raw compile-time values into a [`BuildLabel`]. A blank label or
/// hash counts as missing, and the dirty flag only counts with a hash.
pub fn build_label(label: Option<&str>, commit: Option<&str>, dirty: bool) -> BuildLabel {
    let clean = |s: Option<&str>| s.map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    let commit = clean(commit);
    BuildLabel {
        label: clean(label),
        dirty: dirty && commit.is_some(),
        commit,
    }
}

/// The label, commit and dirty flag this binary was built with.
pub fn current() -> BuildLabel {
    build_label(
        option_env!("BUILD_LABEL"),
        option_env!("BUILD_COMMIT"),
        option_env!("BUILD_DIRTY").is_some(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_label_gives_no_summary() {
        let b = build_label(Some(""), Some("a1b2c3d"), false);
        assert_eq!(b.label, None);
        assert_eq!(b.summary(), None);
        assert_eq!(build_label(None, Some("a1b2c3d"), false).summary(), None);
    }

    #[test]
    fn whitespace_and_trailing_newline_are_trimmed() {
        assert_eq!(build_label(Some("  \n\t"), None, false).label, None);
        let b = build_label(Some("0.7.0-beta.1\n"), Some("a1b2c3d\n"), false);
        assert_eq!(b.label.as_deref(), Some("0.7.0-beta.1"));
        assert_eq!(b.commit.as_deref(), Some("a1b2c3d"));
    }

    #[test]
    fn label_only() {
        let b = build_label(Some("0.7.0-beta.1"), None, false);
        assert_eq!(b.summary().as_deref(), Some("test build 0.7.0-beta.1"));
        assert_eq!(b.commit_text(), None);
    }

    #[test]
    fn label_and_hash() {
        let b = build_label(Some("0.7.0-beta.1"), Some("a1b2c3d"), false);
        assert_eq!(b.summary().as_deref(), Some("test build 0.7.0-beta.1, commit a1b2c3d"));
        assert_eq!(b.commit_text().as_deref(), Some("a1b2c3d"));
    }

    #[test]
    fn dirty_flag_is_shown_with_the_hash() {
        let b = build_label(Some("0.7.0-beta.1"), Some("a1b2c3d"), true);
        assert!(b.dirty);
        assert_eq!(
            b.summary().as_deref(),
            Some("test build 0.7.0-beta.1, commit a1b2c3d with uncommitted changes")
        );
    }

    #[test]
    fn missing_hash_drops_the_dirty_flag() {
        let b = build_label(Some("0.7.0-beta.1"), None, true);
        assert_eq!(b.commit, None);
        assert!(!b.dirty);
        assert_eq!(b.summary().as_deref(), Some("test build 0.7.0-beta.1"));
        assert_eq!(build_label(Some("0.7.0-beta.1"), Some("  "), true).commit, None);
    }
}
