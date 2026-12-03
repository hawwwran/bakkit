// SPDX-License-Identifier: AGPL-3.0-or-later
//! Selecting the directories to back up (ADR 0011, section 6).
//!
//! A root is known by a random ID and not by its name, so two directories
//! called `docs` stay two roots. Roots do not overlap: a file below two
//! roots would be backed up twice, and a deletion would have to be
//! recorded in both or in neither.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

use bakkit_core::{OsRandom, RandomSource, RootId};

use super::local_state::{LocalState, RootRecord, StateError};

#[derive(Debug)]
pub enum RootError {
    /// Missing, not a directory, or not reachable.
    NotADirectory {
        path: PathBuf,
        error: Option<io::Error>,
    },
    /// Paths are recorded as UTF-8.
    NameNotUtf8(PathBuf),
    AlreadySelected(PathBuf),
    /// The directory is below a root that is selected already.
    Inside {
        path: PathBuf,
        root: PathBuf,
    },
    /// A root that is selected already is below the directory.
    Contains {
        path: PathBuf,
        root: PathBuf,
    },
    /// Bakkit's own working directory, or one below it.
    OwnDirectory(PathBuf),
    NotSelected(PathBuf),
    State(StateError),
}

impl From<StateError> for RootError {
    fn from(error: StateError) -> Self {
        Self::State(error)
    }
}

/// Adds `directory` as a root. Links on the way are resolved first, so the
/// same directory reached by another name is the same root.
pub(crate) fn add_root(
    state: &LocalState,
    directory: &Path,
    own_directories: &[PathBuf],
    now: i64,
) -> Result<RootRecord, RootError> {
    let not_a_directory = |error| RootError::NotADirectory {
        path: directory.to_path_buf(),
        error,
    };
    let path = directory
        .canonicalize()
        .map_err(|error| not_a_directory(Some(error)))?;
    if !path.is_dir() {
        return Err(not_a_directory(None));
    }
    let Some(text) = path.to_str() else {
        return Err(RootError::NameNotUtf8(path));
    };
    if own_directories.iter().any(|own| path.starts_with(own)) {
        return Err(RootError::OwnDirectory(path));
    }
    for root in state.roots()? {
        let selected = PathBuf::from(&root.path);
        if selected == path {
            return Err(RootError::AlreadySelected(path));
        }
        if path.starts_with(&selected) {
            return Err(RootError::Inside {
                path,
                root: selected,
            });
        }
        if selected.starts_with(&path) {
            return Err(RootError::Contains {
                path,
                root: selected,
            });
        }
    }
    let mut root_id = [0; 16];
    OsRandom.fill(&mut root_id);
    let root_id = RootId::from_bytes(root_id);
    state.insert_root(root_id, text, now)?;
    Ok(RootRecord {
        root_id,
        path: text.to_owned(),
        rescan: true,
        empty_confirmed: false,
    })
}

/// The selected root `directory` names: by its recorded path, or by a path
/// that resolves to it. A root whose directory is gone can only be named
/// the first way.
pub(crate) fn find_root(state: &LocalState, directory: &Path) -> Result<RootRecord, RootError> {
    let resolved = directory.canonicalize().ok();
    state
        .roots()?
        .into_iter()
        .find(|root| {
            let selected = Path::new(&root.path);
            selected == directory || resolved.as_deref() == Some(selected)
        })
        .ok_or_else(|| RootError::NotSelected(directory.to_path_buf()))
}

impl fmt::Display for RootError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotADirectory {
                path,
                error: Some(error),
            } => {
                write!(f, "{}: {error}", path.display())
            }
            Self::NotADirectory { path, error: None } => {
                write!(f, "{} is not a directory", path.display())
            }
            Self::NameNotUtf8(path) => write!(
                f,
                "{}: the name is not valid UTF-8 and cannot be recorded",
                path.display()
            ),
            Self::AlreadySelected(path) => {
                write!(f, "{} is selected already", path.display())
            }
            Self::Inside { path, root } => write!(
                f,
                "{} is inside {}, which is selected already; its files are backed up with it",
                path.display(),
                root.display()
            ),
            Self::Contains { path, root } => write!(
                f,
                "{} contains {}, which is selected already; remove that one first to select \
                 the whole directory",
                path.display(),
                root.display()
            ),
            Self::OwnDirectory(path) => write!(
                f,
                "{} is where Bakkit keeps its own working files; it is never backed up",
                path.display()
            ),
            Self::NotSelected(path) => write!(f, "{} is not selected", path.display()),
            Self::State(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for RootError {}
