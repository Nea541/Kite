//! Native Windows directory enumeration.
//!
//! `std::fs::read_dir` asks Win32 for one basic entry at a time. On a local or network
//! directory this can turn one folder into many round trips. This module uses
//! `FindFirstFileExW` with `FindExInfoBasic` and `FIND_FIRST_EX_LARGE_FETCH`, and builds each
//! `FileEntry` from `WIN32_FIND_DATAW` without a per-entry path lookup.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_NO_MORE_FILES, HANDLE};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
    FILE_ATTRIBUTE_SYSTEM, FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic,
    FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
};
use windows::core::PCWSTR;

use crate::fs::{EntryKind, FileEntry, file_entry_from_metadata};

const MAX_PLAIN_PATTERN_UNITS: usize = 247;
const NAME_SURROGATE: u32 = 0x2000_0000;
const FILETIME_UNIX_EPOCH_DIFF: u64 = 116_444_736_000_000_000;

struct FindHandle(HANDLE);

impl Drop for FindHandle {
    fn drop(&mut self) {
        // SAFETY: the handle came from FindFirstFileExW and is owned by this wrapper.
        let _ = unsafe { FindClose(self.0) };
    }
}

enum Record {
    Entry(FileEntry),
    Ignored,
    Unreadable,
}

fn volume_key(path: &Path) -> String {
    path.components()
        .next()
        .map_or_default(|component| component.as_os_str().to_string_lossy().to_lowercase())
}

fn no_large_fetch() -> &'static Mutex<HashSet<String>> {
    static VOLUMES: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();
    VOLUMES.get_or_init(|| Mutex::new(HashSet::new()))
}

fn win32_error_code(error: &windows::core::Error) -> u32 {
    let code = error.code().0.cast_unsigned();
    if code & 0xFFFF_0000 == 0x8007_0000 {
        code & 0xFFFF
    } else {
        code
    }
}

/// Lists a Windows directory with large-fetch semantics.
///
/// `None` tells the caller to use the portable `std::fs::read_dir` fallback. That keeps error
/// wording, long paths, and file systems that reject `FindExInfoBasic` or large fetches exact.
pub(crate) fn load_directory(path: &Path) -> Option<Result<(Vec<FileEntry>, usize), String>> {
    let mut pattern = path.as_os_str().encode_wide().collect::<Vec<_>>();
    if pattern.contains(&0) {
        return Some(Err("无法读取文件夹：路径包含无效字符。".to_string()));
    }
    if pattern.len() > MAX_PLAIN_PATTERN_UNITS {
        return None;
    }
    let volume = volume_key(path);
    if no_large_fetch()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .contains(&volume)
    {
        return None;
    }
    if !pattern
        .last()
        .is_some_and(|unit| *unit == u16::from(b'\\') || *unit == u16::from(b'/'))
    {
        pattern.push(u16::from(b'\\'));
    }
    pattern.push(u16::from(b'*'));
    pattern.push(0);

    let mut data = WIN32_FIND_DATAW::default();
    // SAFETY: `pattern` is NUL-terminated and `data` is valid writable storage for the basic
    // find-data record requested by `FindExInfoBasic`.
    let handle = match unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            (&raw mut data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    } {
        Ok(handle) => handle,
        Err(error) => {
            let code = win32_error_code(&error);
            if matches!(code, 1 | 50 | 87 | 124) {
                no_large_fetch()
                    .lock()
                    .unwrap_or_else(|error| error.into_inner())
                    .insert(volume);
            }
            if error.code() == ERROR_FILE_NOT_FOUND.to_hresult() {
                // An existing empty directory and a missing path can both surface as
                // ERROR_FILE_NOT_FOUND. Only the former is a successful empty listing.
                return fs::metadata(path)
                    .ok()
                    .filter(|metadata| metadata.is_dir())
                    .map(|_| Ok((Vec::new(), 0)));
            }
            return None;
        }
    };
    let handle = FindHandle(handle);
    let first = Some(data);
    let mut pending = first;
    let mut entries = Vec::new();
    let mut skipped = 0usize;

    loop {
        let data = if let Some(first) = pending.take() {
            first
        } else {
            let mut next = WIN32_FIND_DATAW::default();
            // SAFETY: the find handle is valid and `next` is a writable WIN32_FIND_DATAW.
            if let Err(error) = unsafe { FindNextFileW(handle.0, &raw mut next) } {
                if error.code() == ERROR_NO_MORE_FILES.to_hresult() {
                    break;
                }
                // Let the portable path produce the exact error and a complete listing if a
                // redirector rejects enumeration part-way through.
                return None;
            }
            next
        };

        match entry_from_record(path, &data) {
            Record::Entry(entry) => entries.push(entry),
            Record::Ignored => {}
            Record::Unreadable => skipped += 1,
        }
    }

    Some(Ok((entries, skipped)))
}

fn entry_from_record(root: &Path, data: &WIN32_FIND_DATAW) -> Record {
    let name_len = data
        .cFileName
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(data.cFileName.len());
    let name_units = &data.cFileName[..name_len];
    if name_units == [u16::from(b'.')] || name_units == [u16::from(b'.'), u16::from(b'.')] {
        return Record::Ignored;
    }

    let attributes = data.dwFileAttributes;
    if attributes & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 {
        return Record::Ignored;
    }

    let os_name = OsString::from_wide(name_units);
    let name = os_name.to_string_lossy().into_owned();
    let entry_path = root.join(&os_name);

    // Name-surrogate reparse points (symlinks and junctions) have always been followed by
    // Kite's portable loader. Keep that behavior; ordinary files and directories need no
    // second path lookup because WIN32_FIND_DATAW already contains their metadata.
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 && data.dwReserved0 & NAME_SURROGATE != 0 {
        return match fs::metadata(&entry_path) {
            Ok(metadata) => Record::Entry(file_entry_from_metadata(entry_path, name, &metadata)),
            Err(_) => Record::Unreadable,
        };
    }

    let is_dir = attributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    let kind = if is_dir {
        EntryKind::Directory
    } else {
        EntryKind::File
    };
    let size = if is_dir {
        0
    } else {
        (u64::from(data.nFileSizeHigh) << 32) | u64::from(data.nFileSizeLow)
    };
    let extension = entry_path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    Record::Entry(FileEntry {
        path: entry_path,
        name,
        kind,
        size,
        modified: filetime_to_system_time(
            data.ftLastWriteTime.dwLowDateTime,
            data.ftLastWriteTime.dwHighDateTime,
        ),
        extension,
        git_status: None,
        svn_status: None,
    })
}

fn filetime_to_system_time(low: u32, high: u32) -> Option<SystemTime> {
    let ticks = (u64::from(high) << 32) | u64::from(low);
    if ticks >= FILETIME_UNIX_EPOCH_DIFF {
        UNIX_EPOCH.checked_add(Duration::from_nanos(
            ticks
                .saturating_sub(FILETIME_UNIX_EPOCH_DIFF)
                .checked_mul(100)?,
        ))
    } else {
        UNIX_EPOCH.checked_sub(Duration::from_nanos(
            FILETIME_UNIX_EPOCH_DIFF
                .saturating_sub(ticks)
                .checked_mul(100)?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs::SortSpec;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temporary_directory(label: &str) -> PathBuf {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_nanos();
        std::env::temp_dir().join(format!(
            "kite-win-dir-{label}-{}-{unique}",
            std::process::id()
        ))
    }

    #[test]
    fn large_fetch_listing_matches_portable_listing() {
        let root = temporary_directory("match");
        fs::create_dir_all(root.join("folder")).expect("create folder");
        fs::write(root.join("alpha.txt"), b"alpha").expect("write alpha");
        fs::write(root.join("附件.md"), b"unicode").expect("write unicode");

        let (mut native, native_skipped) = load_directory(&root)
            .expect("native listing")
            .expect("native support");
        let (mut portable, portable_skipped) =
            crate::fs::load_directory(&root, SortSpec::default())
                .map(|snapshot| ((*snapshot.entries).clone(), snapshot.skipped))
                .expect("portable listing");
        crate::fs::sort_entries(&mut native, SortSpec::default());
        crate::fs::sort_entries(&mut portable, SortSpec::default());
        assert_eq!(native, portable);
        assert_eq!(native_skipped, portable_skipped);

        fs::remove_dir_all(&root).expect("remove fixture");
    }

    #[test]
    fn missing_directory_falls_back() {
        let missing = temporary_directory("missing");
        assert!(load_directory(&missing).is_none());
    }
}
