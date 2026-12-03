// SPDX-License-Identifier: AGPL-3.0-or-later
//! Content-defined chunking (ADR 0007, section 6).
//!
//! Boundaries follow the content, so an insertion near the start of a file
//! changes the chunks around it and leaves the rest deduplicated. The sizes
//! and the FastCDC 2020 variant are properties of format v1: a change to
//! either would not break restore, but would stop new backups from
//! deduplicating against old ones. `boundaries_are_the_pinned_ones` guards it.

use std::io::{self, Read};

use fastcdc::v2020::StreamCDC;

use crate::object::MAX_CHUNK_LEN;

pub const MIN_CHUNK_LEN: usize = 256 * 1024;
pub const AVERAGE_CHUNK_LEN: usize = 1024 * 1024;

/// Splits a byte stream into chunks of [`MIN_CHUNK_LEN`] to
/// [`MAX_CHUNK_LEN`] bytes; only the last chunk can be shorter. An empty
/// stream yields no chunk. Memory use is one maximum chunk plus the chunk
/// being returned, whatever the length of the stream.
pub struct Chunker<R: Read> {
    chunks: StreamCDC<RetryInterrupted<R>>,
    failed: bool,
}

impl<R: Read> Chunker<R> {
    pub fn new(source: R) -> Self {
        Self {
            chunks: StreamCDC::new(
                RetryInterrupted(source),
                MIN_CHUNK_LEN,
                AVERAGE_CHUNK_LEN,
                MAX_CHUNK_LEN,
            ),
            failed: false,
        }
    }
}

impl<R: Read> Iterator for Chunker<R> {
    type Item = io::Result<Vec<u8>>;

    /// Yields a read error once and then ends. The underlying chunker would
    /// ask the failed source again on every call, and bytes it had buffered
    /// before the error must not come out as if they were a whole chunk.
    fn next(&mut self) -> Option<Self::Item> {
        if self.failed {
            return None;
        }
        let chunk = self
            .chunks
            .next()?
            .map(|chunk| chunk.data)
            .map_err(io::Error::from);
        self.failed = chunk.is_err();
        Some(chunk)
    }
}

/// The chunker treats every read error as final; a signal arriving during a
/// read is not one.
struct RetryInterrupted<R>(R);

impl<R: Read> Read for RetryInterrupted<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            match self.0.read(buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                other => return other,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::object::testing::incompressible;

    fn chunk_lengths(content: &[u8]) -> Vec<usize> {
        Chunker::new(content)
            .map(|chunk| chunk.unwrap().len())
            .collect()
    }

    #[test]
    fn empty_input_has_no_chunks_and_short_input_has_one() {
        assert_eq!(chunk_lengths(&[]), Vec::<usize>::new());
        assert_eq!(chunk_lengths(&[1]), vec![1]);
        assert_eq!(
            chunk_lengths(&incompressible(MIN_CHUNK_LEN - 1, 1)),
            vec![MIN_CHUNK_LEN - 1]
        );
    }

    #[test]
    fn chunks_reassemble_to_the_input_and_respect_the_bounds() {
        let content = incompressible(24 * 1024 * 1024 + 12345, 2);
        let chunks: Vec<Vec<u8>> = Chunker::new(content.as_slice())
            .map(Result::unwrap)
            .collect();
        assert_eq!(chunks.concat(), content);
        let (last, full) = chunks.split_last().unwrap();
        assert!(full.len() >= 6, "{} chunks", chunks.len());
        assert!(
            full.iter()
                .all(|chunk| (MIN_CHUNK_LEN..=MAX_CHUNK_LEN).contains(&chunk.len()))
        );
        assert!((1..=MAX_CHUNK_LEN).contains(&last.len()));
    }

    #[test]
    fn content_without_boundaries_is_cut_at_the_maximum() {
        assert_eq!(
            chunk_lengths(&vec![0; 2 * MAX_CHUNK_LEN + 10]),
            vec![MAX_CHUNK_LEN, MAX_CHUNK_LEN, 10]
        );
    }

    /// Format guard: these cut points are what format v1 deduplicates
    /// against. If a dependency update changes them, old and new backups of
    /// the same file stop sharing chunks.
    #[test]
    fn boundaries_are_the_pinned_ones() {
        let content = incompressible(8 * 1024 * 1024, 0x0bac_0bac);
        assert_eq!(
            chunk_lengths(&content),
            [
                327_166, 1_461_773, 753_332, 807_136, 488_051, 1_149_382, 1_986_035, 1_041_922,
                373_811
            ]
        );
    }

    /// The reason for content-defined chunking: bytes inserted near the
    /// start shift everything after them, and most chunks are still shared.
    #[test]
    fn an_insertion_leaves_later_chunks_unchanged() {
        let original = incompressible(16 * 1024 * 1024, 3);
        let mut edited = original[..1000].to_vec();
        edited.extend_from_slice(b"seventeen inserted bytes");
        edited.extend_from_slice(&original[1000..]);

        let chunks = |content: &[u8]| -> Vec<Vec<u8>> {
            Chunker::new(content).map(Result::unwrap).collect()
        };
        let before = chunks(&original);
        let after = chunks(&edited);
        let shared = after.iter().filter(|chunk| before.contains(chunk)).count();
        assert!(
            shared >= after.len() - 2,
            "{shared} of {} chunks shared",
            after.len()
        );
    }

    /// A reader that returns a few bytes at a time and is interrupted now
    /// and then must give the same chunks as one that returns everything.
    #[test]
    fn chunking_does_not_depend_on_how_the_reader_delivers() {
        struct Trickle<'a> {
            rest: &'a [u8],
            calls: usize,
        }
        impl Read for Trickle<'_> {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                self.calls += 1;
                if self.calls.is_multiple_of(7) {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                let length = buffer
                    .len()
                    .min(self.rest.len())
                    .min(1 + self.calls % 70_000);
                buffer[..length].copy_from_slice(&self.rest[..length]);
                self.rest = &self.rest[length..];
                Ok(length)
            }
        }
        let content = incompressible(6 * 1024 * 1024, 4);
        let trickled: Vec<usize> = Chunker::new(Trickle {
            rest: &content,
            calls: 0,
        })
        .map(|chunk| chunk.unwrap().len())
        .collect();
        assert_eq!(trickled, chunk_lengths(&content));
    }

    #[test]
    fn a_read_error_is_reported_and_not_taken_for_the_end() {
        struct Failing(usize);
        impl Read for Failing {
            fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
                if self.0 == 0 {
                    return Err(io::Error::other("disk gone"));
                }
                let length = buffer.len().min(self.0);
                buffer[..length].fill(0x5a);
                self.0 -= length;
                Ok(length)
            }
        }
        // `take` keeps a regression from looping until memory runs out.
        let outcomes: Vec<_> = Chunker::new(Failing(100_000)).take(5).collect();
        assert_eq!(
            outcomes.len(),
            1,
            "the 100 kB read before the error are not a chunk"
        );
        assert_eq!(outcomes[0].as_ref().unwrap_err().to_string(), "disk gone");

        let outcomes: Vec<_> = Chunker::new(Failing(3 * MAX_CHUNK_LEN + 5))
            .take(9)
            .collect();
        let (last, chunks) = outcomes.split_last().unwrap();
        assert!(last.is_err() && chunks.iter().all(Result::is_ok));
        assert!(chunks.len() <= 3);
    }
}
