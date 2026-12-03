// SPDX-License-Identifier: AGPL-3.0-or-later
//! Walking a directory tree: which files and links are below it, and what
//! could not be looked at.
//!
//! A walk never follows a link. It also says whether it saw everything:
//! a directory that cannot be read hides its files without saying anything
//! about them, and whoever records deletions has to know that.

use std::fmt;
use std::fs::{self, Metadata};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use bakkit_core::validate_relative_path;

#[derive(Debug)]
pub struct Skipped {
    pub path: PathBuf,
    pub reason: SkipReason,
}

#[derive(Debug)]
pub enum SkipReason {
    /// Format v1 stores paths as UTF-8.
    NameNotUtf8,
    PathTooLong,
    /// A socket, a pipe or a device: nothing to back up.
    SpecialFile,
    Unreadable(io::Error),
}

/// One file or link as a walk found it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    pub(crate) path: PathBuf,
    pub(crate) relative_path: String,
    pub(crate) kind: FoundKind,
    pub(crate) mode: u32,
    pub(crate) mtime_ns: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum FoundKind {
    File { size: u64 },
    Symlink { target: Vec<u8> },
}

pub(crate) struct Listing {
    pub(crate) entries: Vec<Found>,
    pub(crate) skipped: Vec<Skipped>,
    /// False once a directory could not be read: what is missing from
    /// `entries` may then exist.
    pub(crate) complete: bool,
    /// The directories the walk went into, the listed one not among them.
    pub(crate) directories: Vec<PathBuf>,
    /// Directories the walk does not enter, as absolute paths.
    excluded: Vec<PathBuf>,
}

impl Default for Listing {
    fn default() -> Self {
        Self::excluding(Vec::new())
    }
}

impl Listing {
    pub(crate) fn excluding(excluded: Vec<PathBuf>) -> Self {
        Self {
            entries: Vec::new(),
            skipped: Vec::new(),
            complete: true,
            directories: Vec::new(),
            excluded,
        }
    }
}

/// What is at one path below a root, without following a link.
#[derive(Debug)]
pub(crate) enum Looked {
    Found(Found),
    /// Nothing has this name, or a directory on the way is none any more.
    Missing,
    Directory,
    Skipped(SkipReason),
}

/// `path` is `relative_path` below a root. A link that stands where one of
/// the directories on the way was is not followed either: what is behind it
/// is not below the root, so the path is as missing as its directory.
pub(crate) fn look(path: &Path, relative_path: &str) -> Looked {
    let depth = relative_path.split('/').count() - 1;
    for directory in path.ancestors().skip(1).take(depth) {
        match fs::symlink_metadata(directory) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Looked::Missing,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Looked::Missing;
            }
            Err(error) => return Looked::Skipped(SkipReason::Unreadable(error)),
        }
    }
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Looked::Missing;
        }
        Err(error) => return Looked::Skipped(SkipReason::Unreadable(error)),
    };
    if metadata.is_dir() {
        return Looked::Directory;
    }
    match found(path, relative_path, &metadata) {
        Ok(found) => Looked::Found(found),
        Err(reason) => Looked::Skipped(reason),
    }
}

/// A file or a link as an entry. Not for a directory.
fn found(path: &Path, relative_path: &str, metadata: &Metadata) -> Result<Found, SkipReason> {
    let kind = if metadata.is_file() {
        FoundKind::File {
            size: metadata.len(),
        }
    } else if metadata.is_symlink() {
        let target = fs::read_link(path).map_err(SkipReason::Unreadable)?;
        FoundKind::Symlink {
            target: target.as_os_str().as_bytes().to_vec(),
        }
    } else {
        return Err(SkipReason::SpecialFile);
    };
    if validate_relative_path(relative_path).is_err() {
        return Err(SkipReason::PathTooLong);
    }
    Ok(Found {
        path: path.to_path_buf(),
        relative_path: relative_path.to_owned(),
        kind,
        mode: metadata.permissions().mode() & 0o7777,
        mtime_ns: mtime_ns(metadata),
    })
}

/// Lists `directory` in name order, depth first. An error is returned only
/// for `directory` itself; below it, what cannot be read is noted.
pub(crate) fn list(directory: &Path, prefix: &str, listing: &mut Listing) -> io::Result<()> {
    let mut names: Vec<_> = fs::read_dir(directory)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<_>>()?;
    names.sort();
    for name in names {
        let path = directory.join(&name);
        let mut skip = |reason| {
            listing.skipped.push(Skipped {
                path: path.clone(),
                reason,
            });
        };
        let Some(name) = name.to_str() else {
            // Whatever is below a directory with such a name is not seen.
            listing.complete = false;
            skip(SkipReason::NameNotUtf8);
            continue;
        };
        let relative_path = format!("{prefix}{name}");
        // Never follows a link: a link is backed up as a link.
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) => {
                listing.complete = false;
                skip(SkipReason::Unreadable(error));
                continue;
            }
        };
        if metadata.is_dir() {
            if listing.excluded.contains(&path) {
                continue;
            }
            listing.directories.push(path.clone());
            if let Err(error) = list(&path, &format!("{relative_path}/"), listing) {
                listing.complete = false;
                listing.skipped.push(Skipped {
                    path,
                    reason: SkipReason::Unreadable(error),
                });
            }
            continue;
        }
        match found(&path, &relative_path, &metadata) {
            Ok(found) => listing.entries.push(found),
            Err(reason) => {
                // The path exists; leaving an unreadable link out of a
                // complete listing would state that it was deleted.
                if matches!(reason, SkipReason::Unreadable(_)) {
                    listing.complete = false;
                }
                skip(reason);
            }
        }
    }
    Ok(())
}

pub(crate) fn mtime_ns(metadata: &Metadata) -> i64 {
    let Ok(modified) = metadata.modified() else {
        return 0;
    };
    let nanoseconds = match modified.duration_since(UNIX_EPOCH) {
        Ok(after) => i128::try_from(after.as_nanos()).unwrap_or(i128::MAX),
        Err(before) => -i128::try_from(before.duration().as_nanos()).unwrap_or(i128::MAX),
    };
    i64::try_from(nanoseconds).unwrap_or(if nanoseconds < 0 { i64::MIN } else { i64::MAX })
}

impl fmt::Display for SkipReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NameNotUtf8 => f.write_str("the name is not valid UTF-8"),
            Self::PathTooLong => f.write_str("the path is longer than 4096 bytes"),
            Self::SpecialFile => f.write_str("not a file, a directory or a symbolic link"),
            Self::Unreadable(error) => write!(f, "{error}"),
        }
    }
}
