// SPDX-License-Identifier: AGPL-3.0-or-later
//! Canonical encoding of format v1 (ADR 0007, section 1).
//!
//! Every byte string that is authenticated, hashed for an ID or stored as
//! structured plaintext is built here: a domain tag, then fields in a fixed
//! order with explicit lengths. There is exactly one encoding of a value, and
//! a reader checks every length against its bound before using it.

use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecodeError {
    WrongDomain,
    Truncated,
    /// A length or count exceeds what the format allows at this position.
    OverLimit {
        limit: usize,
        found: u64,
    },
    InvalidUtf8,
    TrailingBytes,
    /// The bytes are well-formed but not a value this format defines.
    Invalid(&'static str),
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongDomain => f.write_str("wrong domain tag"),
            Self::Truncated => f.write_str("data ends early"),
            Self::OverLimit { limit, found } => {
                write!(f, "length {found} exceeds the limit of {limit}")
            }
            Self::InvalidUtf8 => f.write_str("text is not valid UTF-8"),
            Self::TrailingBytes => f.write_str("unexpected bytes after the end"),
            Self::Invalid(what) => write!(f, "invalid {what}"),
        }
    }
}

impl std::error::Error for DecodeError {}

/// Builds one canonical byte string: the domain tag, a zero byte, then the
/// fields in the order they are written. Signed protocol messages use it as
/// well as the repository format.
pub struct Writer {
    bytes: Vec<u8>,
}

impl Writer {
    pub fn new(domain: &str) -> Self {
        let mut bytes = Vec::with_capacity(domain.len() + 1 + 64);
        bytes.extend_from_slice(domain.as_bytes());
        bytes.push(0);
        Self { bytes }
    }

    pub fn u8(mut self, value: u8) -> Self {
        self.bytes.push(value);
        self
    }

    pub fn u32(mut self, value: u32) -> Self {
        self.bytes.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn u64(mut self, value: u64) -> Self {
        self.bytes.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn i64(mut self, value: i64) -> Self {
        self.bytes.extend_from_slice(&value.to_be_bytes());
        self
    }

    pub fn fixed(mut self, value: &[u8]) -> Self {
        self.bytes.extend_from_slice(value);
        self
    }

    /// Length-prefixed bytes. Callers bound every value far below 4 GiB
    /// before encoding it, so a longer one is a programming error.
    pub fn bytes(self, value: &[u8]) -> Self {
        self.count(value.len()).fixed(value)
    }

    pub fn count(self, count: usize) -> Self {
        self.u32(u32::try_from(count).expect("format v1 lengths fit in u32"))
    }

    pub fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

pub(crate) struct Reader<'a> {
    rest: &'a [u8],
}

impl<'a> Reader<'a> {
    pub(crate) fn new(bytes: &'a [u8], domain: &str) -> Result<Self, DecodeError> {
        let rest = bytes
            .strip_prefix(domain.as_bytes())
            .and_then(|rest| rest.strip_prefix(&[0]))
            .ok_or(DecodeError::WrongDomain)?;
        Ok(Self { rest })
    }

    fn take(&mut self, length: usize) -> Result<&'a [u8], DecodeError> {
        if self.rest.len() < length {
            return Err(DecodeError::Truncated);
        }
        let (taken, rest) = self.rest.split_at(length);
        self.rest = rest;
        Ok(taken)
    }

    pub(crate) fn fixed<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    pub(crate) fn u8(&mut self) -> Result<u8, DecodeError> {
        Ok(self.fixed::<1>()?[0])
    }

    pub(crate) fn u32(&mut self) -> Result<u32, DecodeError> {
        Ok(u32::from_be_bytes(self.fixed()?))
    }

    pub(crate) fn u64(&mut self) -> Result<u64, DecodeError> {
        Ok(u64::from_be_bytes(self.fixed()?))
    }

    pub(crate) fn i64(&mut self) -> Result<i64, DecodeError> {
        Ok(i64::from_be_bytes(self.fixed()?))
    }

    /// A length or element count, refused above `limit` before anything is
    /// read or allocated for it.
    pub(crate) fn count(&mut self, limit: usize) -> Result<usize, DecodeError> {
        let found = self.u32()?;
        match usize::try_from(found) {
            Ok(count) if count <= limit => Ok(count),
            _ => Err(DecodeError::OverLimit {
                limit,
                found: found.into(),
            }),
        }
    }

    pub(crate) fn bytes(&mut self, limit: usize) -> Result<&'a [u8], DecodeError> {
        let length = self.count(limit)?;
        self.take(length)
    }

    pub(crate) fn string(&mut self, limit: usize) -> Result<&'a str, DecodeError> {
        std::str::from_utf8(self.bytes(limit)?).map_err(|_| DecodeError::InvalidUtf8)
    }

    pub(crate) fn finish(self) -> Result<(), DecodeError> {
        if self.rest.is_empty() {
            Ok(())
        } else {
            Err(DecodeError::TrailingBytes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encoding_is_the_documented_byte_layout() {
        let encoded = Writer::new("bakkit/v1/example")
            .u8(0xab)
            .u32(0x0102_0304)
            .u64(0x0102_0304_0506_0708)
            .i64(-2)
            .fixed(&[0xee, 0xff])
            .bytes(b"abc")
            .count(2)
            .finish();
        let mut expected = b"bakkit/v1/example\0".to_vec();
        expected.extend_from_slice(&[0xab]);
        expected.extend_from_slice(&[1, 2, 3, 4]);
        expected.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        expected.extend_from_slice(&[0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xfe]);
        expected.extend_from_slice(&[0xee, 0xff]);
        expected.extend_from_slice(&[0, 0, 0, 3, b'a', b'b', b'c']);
        expected.extend_from_slice(&[0, 0, 0, 2]);
        assert_eq!(encoded, expected);
    }

    #[test]
    fn reader_returns_what_the_writer_wrote() {
        let encoded = Writer::new("d")
            .u8(7)
            .u32(8)
            .u64(9)
            .i64(-10)
            .fixed(&[1, 2])
            .bytes("žluť".as_bytes())
            .finish();
        let mut reader = Reader::new(&encoded, "d").unwrap();
        assert_eq!(reader.u8(), Ok(7));
        assert_eq!(reader.u32(), Ok(8));
        assert_eq!(reader.u64(), Ok(9));
        assert_eq!(reader.i64(), Ok(-10));
        assert_eq!(reader.fixed::<2>(), Ok([1, 2]));
        assert_eq!(reader.string(16), Ok("žluť"));
        assert_eq!(reader.finish(), Ok(()));
    }

    #[test]
    fn a_tag_that_is_only_a_prefix_of_the_expected_one_is_refused() {
        let encoded = Writer::new("bakkit/v1/chunk").u8(1).finish();
        assert!(matches!(
            Reader::new(&encoded, "bakkit/v1/chunk-list"),
            Err(DecodeError::WrongDomain)
        ));
        let encoded = Writer::new("bakkit/v1/chunk-list").u8(1).finish();
        assert!(matches!(
            Reader::new(&encoded, "bakkit/v1/chunk"),
            Err(DecodeError::WrongDomain)
        ));
    }

    #[test]
    fn truncation_limits_utf8_and_trailing_bytes_are_refused() {
        let encoded = Writer::new("d").bytes(b"abcd").finish();

        let mut reader = Reader::new(&encoded[..encoded.len() - 1], "d").unwrap();
        assert_eq!(reader.bytes(16), Err(DecodeError::Truncated));

        let mut reader = Reader::new(&encoded, "d").unwrap();
        assert_eq!(
            reader.bytes(3),
            Err(DecodeError::OverLimit { limit: 3, found: 4 })
        );

        let mut reader = Reader::new(&encoded, "d").unwrap();
        assert_eq!(reader.u8(), Ok(0));
        assert_eq!(reader.finish(), Err(DecodeError::TrailingBytes));

        let invalid = Writer::new("d").bytes(&[0xff, 0xfe]).finish();
        let mut reader = Reader::new(&invalid, "d").unwrap();
        assert_eq!(reader.string(16), Err(DecodeError::InvalidUtf8));
    }

    /// A hostile length must be refused by the bound, not by running out of
    /// input after an allocation sized from it.
    #[test]
    fn a_huge_declared_length_is_refused_by_its_limit() {
        let encoded = Writer::new("d").u32(u32::MAX).finish();
        let mut reader = Reader::new(&encoded, "d").unwrap();
        assert_eq!(
            reader.bytes(1 << 20),
            Err(DecodeError::OverLimit {
                limit: 1 << 20,
                found: u32::MAX.into()
            })
        );
    }
}
