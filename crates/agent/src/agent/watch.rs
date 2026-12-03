// SPDX-License-Identifier: AGPL-3.0-or-later
//! Change notifications from the kernel (ADR 0011, section 8).
//!
//! inotify watches directories, one watch each, and does not look below
//! them. A change to a file names the file; anything that happens to a
//! directory, and anything the kernel dropped, asks for a rescan of the
//! root. The rescan is what makes a backup complete; this only makes it
//! soon.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};

use bakkit_core::RootId;
use inotify::{EventMask, Inotify, WatchDescriptor, WatchMask};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum Change {
    Path {
        root_id: RootId,
        relative_path: String,
    },
    Rescan(RootId),
    /// The kernel's queue overflowed: events were lost, nobody knows which.
    RescanAll,
}

struct Watched {
    root_id: RootId,
    /// Relative to the root, with a trailing `/`; empty for the root.
    prefix: String,
    path: PathBuf,
}

pub(crate) struct Watcher {
    inotify: Inotify,
    watched: HashMap<WatchDescriptor, Watched>,
    by_path: HashMap<PathBuf, WatchDescriptor>,
}

impl Watcher {
    pub(crate) fn new() -> io::Result<Self> {
        Ok(Self {
            inotify: Inotify::init()?,
            watched: HashMap::new(),
            by_path: HashMap::new(),
        })
    }

    /// Watches a root's directory and the `directories` below it, and stops
    /// watching what is no longer among them. Returns how many directories
    /// were not watched before, or the error that kept one from being
    /// watched (the kernel's limit on watches, usually).
    pub(crate) fn watch_root(
        &mut self,
        root_id: RootId,
        root: &Path,
        directories: &[PathBuf],
    ) -> io::Result<usize> {
        let wanted: HashSet<&Path> = directories
            .iter()
            .map(PathBuf::as_path)
            .chain([root])
            .collect();
        let gone: Vec<WatchDescriptor> = self
            .watched
            .iter()
            .filter(|(_, watched)| {
                watched.root_id == root_id && !wanted.contains(watched.path.as_path())
            })
            .map(|(descriptor, _)| descriptor.clone())
            .collect();
        for descriptor in gone {
            self.unwatch(descriptor);
        }
        let mask = WatchMask::CLOSE_WRITE
            | WatchMask::MODIFY
            | WatchMask::ATTRIB
            | WatchMask::CREATE
            | WatchMask::DELETE
            | WatchMask::MOVE
            | WatchMask::DELETE_SELF
            | WatchMask::MOVE_SELF
            | WatchMask::DONT_FOLLOW
            | WatchMask::ONLYDIR;
        let mut added = 0;
        for directory in wanted {
            if self.by_path.contains_key(directory) {
                continue;
            }
            let Some(prefix) = prefix_below(root, directory) else {
                continue;
            };
            let descriptor = match self.inotify.watches().add(directory, mask) {
                Ok(descriptor) => descriptor,
                // Deleted since it was listed: the event of that asks for
                // the next rescan.
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            };
            self.by_path
                .insert(directory.to_path_buf(), descriptor.clone());
            self.watched.insert(
                descriptor,
                Watched {
                    root_id,
                    prefix,
                    path: directory.to_path_buf(),
                },
            );
            added += 1;
        }
        Ok(added)
    }

    pub(crate) fn forget_root(&mut self, root_id: RootId) {
        let gone: Vec<WatchDescriptor> = self
            .watched
            .iter()
            .filter(|(_, watched)| watched.root_id == root_id)
            .map(|(descriptor, _)| descriptor.clone())
            .collect();
        for descriptor in gone {
            self.unwatch(descriptor);
        }
    }

    fn unwatch(&mut self, descriptor: WatchDescriptor) {
        if let Some(watched) = self.watched.remove(&descriptor) {
            self.by_path.remove(&watched.path);
        }
        // Fails for a directory that is gone, whose watch went with it.
        let _ = self.inotify.watches().remove(descriptor);
    }

    /// What happened since the last call, each thing once. Does not wait.
    pub(crate) fn changes(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();
        let mut seen = HashSet::new();
        let mut note = |change: Change| {
            if seen.insert(change.clone()) {
                changes.push(change);
            }
        };
        let mut buffer = [0; 16 * 1024];
        loop {
            let events = match self.inotify.read_events(&mut buffer) {
                Ok(events) => events,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                // Whatever went wrong, what was missed is found by looking.
                Err(_) => {
                    note(Change::RescanAll);
                    break;
                }
            };
            for event in events {
                if event.mask.contains(EventMask::Q_OVERFLOW) {
                    note(Change::RescanAll);
                    continue;
                }
                let Some(watched) = self.watched.get(&event.wd) else {
                    continue;
                };
                let root_id = watched.root_id;
                if event.mask.contains(EventMask::IGNORED) {
                    if let Some(watched) = self.watched.remove(&event.wd) {
                        self.by_path.remove(&watched.path);
                    }
                    note(Change::Rescan(root_id));
                    continue;
                }
                // The watch went with the directory to wherever it is now.
                // Under its old name there may be another one soon, which
                // the rescan has to find unwatched.
                if event.mask.contains(EventMask::MOVE_SELF) {
                    self.unwatch(event.wd.clone());
                    note(Change::Rescan(root_id));
                    continue;
                }
                let about_a_directory = event.mask.intersects(
                    EventMask::ISDIR
                        | EventMask::DELETE_SELF
                        | EventMask::MOVE_SELF
                        | EventMask::UNMOUNT,
                );
                match event.name.and_then(|name| name.to_str()) {
                    Some(name) if !about_a_directory => note(Change::Path {
                        root_id,
                        relative_path: format!("{}{name}", watched.prefix),
                    }),
                    _ => note(Change::Rescan(root_id)),
                }
            }
        }
        changes
    }
}

impl AsFd for Watcher {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.inotify.as_fd()
    }
}

fn prefix_below(root: &Path, directory: &Path) -> Option<String> {
    let below = directory.strip_prefix(root).ok()?.to_str()?;
    Some(if below.is_empty() {
        String::new()
    } else {
        format!("{below}/")
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::agent::testing::Scratch;

    const ROOT: RootId = RootId::from_bytes([3; 16]);

    fn path(relative_path: &str) -> Change {
        Change::Path {
            root_id: ROOT,
            relative_path: relative_path.to_owned(),
        }
    }

    #[test]
    fn a_change_to_a_file_names_the_file_and_a_change_to_a_directory_asks_for_a_rescan() {
        let scratch = Scratch::new("watch");
        let root = scratch.directory("root");
        let sub = scratch.directory("root/sub");
        let mut watcher = Watcher::new().unwrap();
        assert_eq!(
            watcher
                .watch_root(ROOT, &root, std::slice::from_ref(&sub))
                .unwrap(),
            2
        );
        assert_eq!(
            watcher
                .watch_root(ROOT, &root, std::slice::from_ref(&sub))
                .unwrap(),
            0
        );
        assert_eq!(watcher.changes(), []);

        fs::write(root.join("a.txt"), "a").unwrap();
        fs::write(sub.join("b.txt"), "b").unwrap();
        assert_eq!(watcher.changes(), [path("a.txt"), path("sub/b.txt")]);

        fs::rename(sub.join("b.txt"), sub.join("c.txt")).unwrap();
        fs::remove_file(root.join("a.txt")).unwrap();
        assert_eq!(
            watcher.changes(),
            [path("sub/b.txt"), path("sub/c.txt"), path("a.txt")]
        );

        // A directory is moved aside and another one takes its name: the
        // watch went with the first, and the second gets its own.
        fs::rename(&sub, root.join("sub.old")).unwrap();
        fs::create_dir(&sub).unwrap();
        assert_eq!(watcher.changes(), [Change::Rescan(ROOT)]);
        assert_eq!(
            watcher
                .watch_root(ROOT, &root, &[sub.clone(), root.join("sub.old")])
                .unwrap(),
            2
        );
        fs::write(sub.join("d.txt"), "d").unwrap();
        fs::write(root.join("sub.old/c.txt"), "c again").unwrap();
        assert_eq!(
            watcher.changes(),
            [path("sub/d.txt"), path("sub.old/c.txt")]
        );

        fs::create_dir(root.join("new")).unwrap();
        assert_eq!(watcher.changes(), [Change::Rescan(ROOT)]);
        fs::remove_dir_all(&sub).unwrap();
        assert_eq!(watcher.changes(), [path("sub/d.txt"), Change::Rescan(ROOT)]);
        // The directory that is gone is no longer among the watched ones.
        assert_eq!(
            watcher
                .watch_root(ROOT, &root, &[root.join("new")])
                .unwrap(),
            1
        );

        watcher.forget_root(ROOT);
        fs::write(root.join("unseen.txt"), "x").unwrap();
        assert_eq!(watcher.changes(), []);
    }

    #[test]
    fn events_the_kernel_dropped_ask_for_a_rescan_of_everything() {
        let scratch = Scratch::new("overflow");
        let root = scratch.directory("root");
        let mut watcher = Watcher::new().unwrap();
        watcher.watch_root(ROOT, &root, &[]).unwrap();
        let queue: usize = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events")
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert!(
            queue < 1_000_000,
            "this test makes one event per queue slot"
        );
        // Two files in turn: the kernel merges an event that repeats the
        // one before it.
        let files = [
            fs::File::create(root.join("a")).unwrap(),
            fs::File::create(root.join("b")).unwrap(),
        ];
        for round in 0..queue + 100 {
            files[round % 2].set_len(round as u64 % 5).unwrap();
        }
        assert!(watcher.changes().contains(&Change::RescanAll));
    }
}
