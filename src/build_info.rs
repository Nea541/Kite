//! Version and update channel baked into this build from its release tag.

/// Full packaged version, including prerelease identifiers such as `0.6.99-preview.5`.
/// Plain development builds use the Cargo package version.
pub const VERSION: &str = env!("KITE_BUILD_VERSION");

/// Update channel selected from the baked version: `stable` or `preview`.
pub const CHANNEL: &str = env!("KITE_BUILD_CHANNEL");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baked_channel_matches_the_full_build_version() {
        assert!(!VERSION.trim().is_empty());
        assert!(matches!(CHANNEL, "stable" | "preview"));
        assert_eq!(CHANNEL == "preview", VERSION.contains('-'));
    }
}
