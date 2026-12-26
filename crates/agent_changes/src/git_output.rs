//! Reads what git prints for programs.

use std::path::PathBuf;

use collections::HashMap;

use crate::{ChangeKind, ChangedFile};

pub(crate) fn non_empty_trimmed(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .map(str::trim)
        .filter(|value| !value.is_empty())
}

#[cfg(unix)]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt as _;
    PathBuf::from(std::ffi::OsStr::from_bytes(bytes))
}

#[cfg(not(unix))]
pub(crate) fn path_from_bytes(bytes: &[u8]) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(bytes).into_owned())
}

pub(crate) struct ParsedStatus {
    pub(crate) branch: Option<String>,
    pub(crate) detached: bool,
    pub(crate) has_commits: bool,
    pub(crate) files: Vec<ChangedFile>,
}

pub(crate) fn parse_status(output: &[u8]) -> ParsedStatus {
    let mut branch = None;
    let mut detached = false;
    let mut has_commits = true;
    let mut files = Vec::new();

    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        if let Some(oid) = record.strip_prefix(b"# branch.oid ") {
            if oid == b"(initial)" {
                has_commits = false;
            }
        } else if let Some(head) = record.strip_prefix(b"# branch.head ") {
            if head == b"(detached)" {
                detached = true;
                branch = None;
            } else {
                detached = false;
                branch = Some(String::from_utf8_lossy(head).into_owned());
            }
        } else if let Some(rest) = record.strip_prefix(b"1 ") {
            if let (Some(xy), Some(path_bytes)) = (rest.get(0..2), field_after_spaces(rest, 7)) {
                let kind = status_kind(xy[0], xy[1]);
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(rest) = record.strip_prefix(b"2 ") {
            // Porcelain v2 `-z` emits `2 <XY> ... <X><score> <path>\0<origPath>\0`.
            let orig_path = records.next().unwrap_or_default();
            if let (Some(xy), Some(score_field), Some(path_bytes)) = (
                rest.get(0..2),
                nth_space_field(rest, 7),
                field_after_spaces(rest, 8),
            ) {
                let kind = if score_field.starts_with(b"R") {
                    ChangeKind::Renamed {
                        from: path_from_bytes(orig_path),
                    }
                } else if score_field.starts_with(b"C") {
                    ChangeKind::Added
                } else {
                    status_kind(xy[0], xy[1])
                };
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(rest) = record.strip_prefix(b"u ") {
            if let Some(path_bytes) = field_after_spaces(rest, 9) {
                files.push(ChangedFile {
                    path: path_from_bytes(path_bytes),
                    kind: ChangeKind::Conflicted,
                    added: 0,
                    removed: 0,
                    binary: false,
                });
            }
        } else if let Some(path_bytes) = record.strip_prefix(b"? ") {
            files.push(ChangedFile {
                path: path_from_bytes(path_bytes),
                kind: ChangeKind::Untracked,
                added: 0,
                removed: 0,
                binary: false,
            });
        }
    }

    ParsedStatus {
        branch,
        detached,
        has_commits,
        files,
    }
}

fn status_kind(index_status: u8, worktree_status: u8) -> ChangeKind {
    match (index_status, worktree_status) {
        (b'A', _) | (_, b'A') => ChangeKind::Added,
        (b'D', _) | (_, b'D') => ChangeKind::Deleted,
        _ => ChangeKind::Modified,
    }
}

fn field_after_spaces(bytes: &[u8], count: usize) -> Option<&[u8]> {
    let mut seen = 0;
    for (index, byte) in bytes.iter().enumerate() {
        if *byte == b' ' {
            seen += 1;
            if seen == count {
                return Some(&bytes[index + 1..]);
            }
        }
    }
    None
}

fn nth_space_field(bytes: &[u8], target: usize) -> Option<&[u8]> {
    bytes.split(|byte| *byte == b' ').nth(target)
}

#[derive(Default)]
pub(crate) struct FileStats {
    pub(crate) added: u32,
    pub(crate) removed: u32,
    pub(crate) binary: bool,
}

pub(crate) fn parse_numstat(output: &[u8]) -> HashMap<PathBuf, FileStats> {
    let mut stats = HashMap::default();
    let mut records = output.split(|byte| *byte == 0);
    while let Some(record) = records.next() {
        if record.is_empty() {
            continue;
        }
        let Some((added_bytes, rest)) = split_once_byte(record, b'\t') else {
            continue;
        };
        let Some((removed_bytes, path_bytes)) = split_once_byte(rest, b'\t') else {
            continue;
        };
        // With `-z`, rename entries leave the inline path empty and follow with `old\0new\0`.
        let actual_path_bytes = if path_bytes.is_empty() {
            let _old_path = records.next();
            let Some(new_path) = records.next() else {
                continue;
            };
            new_path
        } else {
            path_bytes
        };

        let binary = added_bytes == b"-" || removed_bytes == b"-";
        let added = if binary { 0 } else { parse_count(added_bytes) };
        let removed = if binary {
            0
        } else {
            parse_count(removed_bytes)
        };
        stats.insert(
            path_from_bytes(actual_path_bytes),
            FileStats {
                added,
                removed,
                binary,
            },
        );
    }
    stats
}

fn split_once_byte(bytes: &[u8], needle: u8) -> Option<(&[u8], &[u8])> {
    let index = bytes.iter().position(|byte| *byte == needle)?;
    Some((&bytes[..index], &bytes[index + 1..]))
}

fn parse_count(bytes: &[u8]) -> u32 {
    std::str::from_utf8(bytes)
        .ok()
        .and_then(|value| value.parse::<u32>().ok())
        .unwrap_or(0)
}
