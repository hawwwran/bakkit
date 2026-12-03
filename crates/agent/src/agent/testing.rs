// SPDX-License-Identifier: AGPL-3.0-or-later
//! A directory of its own for a test, removed when the test ends.

use std::fs;
use std::path::{Path, PathBuf};

use bakkit_core::{OsRandom, RandomSource};

pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub(crate) fn new(label: &str) -> Self {
        let mut suffix = [0u8; 8];
        OsRandom.fill(&mut suffix);
        let suffix: String = suffix.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = std::env::temp_dir().join(format!("bakkit-unit-{label}-{suffix}"));
        fs::create_dir(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    /// Creates a directory below this one and returns its path.
    pub(crate) fn directory(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
