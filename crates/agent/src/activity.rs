// SPDX-License-Identifier: AGPL-3.0-or-later
//! What a backup is doing at this moment, readable from another thread,
//! and the way to tell it to stop where it is.
//!
//! A round of the agent can be one file of many gigabytes. Whoever shows
//! its state cannot wait for the round to end, and neither can Pause or
//! Quit: the file's reader is where both get in.

use std::io::{self, Read};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default)]
pub struct Activity(Arc<Shared>);

#[derive(Debug, Default)]
struct Shared {
    /// Requests that wait for the work to stop. A count and not a flag:
    /// a flag that the worker clears can be cleared under a request that
    /// had just set it.
    waiting: AtomicUsize,
    /// Path and size of the file being read.
    file: Mutex<Option<(String, u64)>>,
    read: AtomicU64,
}

/// The file being read for a backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkingOn {
    pub path: String,
    pub size: u64,
    /// Bytes of it read so far.
    pub read: u64,
}

impl Activity {
    /// Asks the work in progress to end at the next read, until
    /// [`Self::served`] is called once for this call. What was read of
    /// the current file is dropped and the file stays queued.
    pub(crate) fn interrupt(&self) {
        self.0.waiting.fetch_add(1, Ordering::SeqCst);
    }

    /// One of the requests that interrupted has been taken up.
    pub(crate) fn served(&self) {
        self.0.waiting.fetch_sub(1, Ordering::SeqCst);
    }

    pub(crate) fn interrupted(&self) -> bool {
        self.0.waiting.load(Ordering::SeqCst) > 0
    }

    pub fn working_on(&self) -> Option<WorkingOn> {
        let file = self.file();
        let (path, size) = file.clone()?;
        Some(WorkingOn {
            path,
            size,
            read: self.0.read.load(Ordering::Relaxed),
        })
    }

    /// Wraps the content of a file for as long as it is read.
    pub(crate) fn reading<R: Read>(&self, content: R, path: String, size: u64) -> Reading<'_, R> {
        let mut file = self.file();
        self.0.read.store(0, Ordering::Relaxed);
        *file = Some((path, size));
        drop(file);
        Reading {
            content,
            activity: self,
        }
    }

    fn file(&self) -> MutexGuard<'_, Option<(String, u64)>> {
        // A name and a size are all the lock guards: what a thread that
        // panicked wrote is still a name and a size.
        self.0.file.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct Reading<'a, R> {
    content: R,
    activity: &'a Activity,
}

impl<R: Read> Read for Reading<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.activity.interrupted() {
            // Not `Interrupted`: readers retry that kind without asking.
            return Err(io::Error::other("the backup was told to stop"));
        }
        let count = self.content.read(buffer)?;
        self.activity
            .0
            .read
            .fetch_add(count as u64, Ordering::Relaxed);
        Ok(count)
    }
}

impl<R> Drop for Reading<'_, R> {
    fn drop(&mut self) {
        *self.activity.file() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_read_is_counted_and_an_interruption_ends_the_reading() {
        let activity = Activity::default();
        assert_eq!(activity.working_on(), None);
        let content = [7u8; 100];
        let mut reading = activity.reading(&content[..], "/a/b.bin".to_owned(), 100);
        let mut buffer = [0u8; 40];
        assert_eq!(reading.read(&mut buffer).unwrap(), 40);
        let seen = activity.clone().working_on().unwrap();
        assert_eq!(
            (seen.path.as_str(), seen.size, seen.read),
            ("/a/b.bin", 100, 40)
        );

        activity.interrupt();
        let error = reading.read(&mut buffer).unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::Interrupted);
        drop(reading);
        assert_eq!(activity.working_on(), None);

        // Two requests wait: taking one up does not let the work go on.
        activity.interrupt();
        activity.served();
        assert!(activity.interrupted());
        activity.served();
        assert!(!activity.interrupted());
    }
}
