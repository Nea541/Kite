//! Fail-closed path identity checks for destructive document operations.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

/// Return whether two paths identify the same file.
///
/// Existing files are compared by platform file identity, which covers
/// relative paths, canonical aliases, symlinks, and hard links. Missing
/// destinations fall back to canonicalized-parent plus file-name comparison.
pub fn paths_refer_to_same_file(first: &Path, second: &Path) -> io::Result<bool> {
    if first == second {
        return Ok(true);
    }
    if let Ok(same) = same_file::is_same_file(first, second) {
        return Ok(same);
    }
    Ok(normalize_path(first)? == normalize_path(second)?)
}

/// Reject `candidate` when it identifies the protected source path.
pub fn ensure_distinct_path(source: &Path, candidate: &Path) -> io::Result<()> {
    if paths_refer_to_same_file(source, candidate)? {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "candidate path identifies the protected source file",
        ));
    }
    Ok(())
}

fn normalize_path(path: &Path) -> io::Result<PathBuf> {
    // Fail closed on lexical parent traversal. Resolving `missing/../file`
    // differs across Windows and Unix and can hide an alias to a protected path.
    if path
        .components()
        .any(|component| component == Component::ParentDir)
        || path
            .to_string_lossy()
            .split(|character| character == '/' || character == '\\')
            .any(|segment| segment == "..")
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path contains parent-directory traversal",
        ));
    }
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()?.join(path)
    };
    if let Ok(canonical) = fs::canonicalize(&absolute) {
        return Ok(canonical);
    }
    let parent = absolute.parent().unwrap_or_else(|| Path::new("."));
    let parent = fs::canonicalize(parent)?;
    let name = absolute.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "path has no canonical parent or file name",
        )
    })?;
    Ok(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lexical_aliases_are_rejected_for_missing_destinations() {
        let root =
            std::env::temp_dir().join(format!("kite-mindmap-path-identity-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.xmind");
        fs::write(&source, b"source").unwrap();
        assert!(paths_refer_to_same_file(&source, &root.join(".").join("source.xmind")).unwrap());
        match paths_refer_to_same_file(
            &source,
            &root.join("missing").join("..").join("source.xmind"),
        ) {
            Ok(true) | Err(_) => {}
            Ok(false) => panic!("lexical alias must fail closed or resolve to the same file"),
        }
        let _ = fs::remove_dir_all(root);
    }
}
