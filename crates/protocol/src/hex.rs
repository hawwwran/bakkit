// SPDX-License-Identifier: AGPL-3.0-or-later
//! Binary values in JSON: lowercase hex of an exact length, as the server
//! writes and accepts them (ADR 0008).

use std::fmt;
use std::str::FromStr;

use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};

pub(crate) fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        text.push(char::from_digit(u32::from(byte >> 4), 16).expect("a nibble"));
        text.push(char::from_digit(u32::from(byte & 0x0f), 16).expect("a nibble"));
    }
    text
}

/// None for anything but an even number of lowercase hex digits.
pub(crate) fn decode(text: &str) -> Option<Vec<u8>> {
    let (pairs, odd) = text.as_bytes().as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    pairs
        .iter()
        .map(|[high, low]| Some(nibble(*high)? << 4 | nibble(*low)?))
        .collect()
}

fn nibble(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

/// `N` bytes carried as `2 * N` lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct Hex<const N: usize>(pub [u8; N]);

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&encode(&self.0))
    }
}

impl<const N: usize> fmt::Debug for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Hex({self})")
    }
}

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode(&self.0))
    }
}

/// Text that is not the lowercase hex digits of a [`Hex`] of this length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidHex {
    expected_digits: usize,
}

impl fmt::Display for InvalidHex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "expected {} lowercase hex digits", self.expected_digits)
    }
}

impl std::error::Error for InvalidHex {}

impl<const N: usize> FromStr for Hex<N> {
    type Err = InvalidHex;

    fn from_str(text: &str) -> Result<Self, InvalidHex> {
        decode(text)
            .and_then(|bytes| <[u8; N]>::try_from(bytes).ok())
            .map(Self)
            .ok_or(InvalidHex {
                expected_digits: 2 * N,
            })
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(D::Error::custom)
    }
}

/// Bytes of a length the surrounding type decides, as lowercase hex.
#[derive(Clone, PartialEq, Eq)]
pub struct HexBytes(pub Vec<u8>);

impl fmt::Debug for HexBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "HexBytes({} bytes)", self.0.len())
    }
}

impl Serialize for HexBytes {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&encode(&self.0))
    }
}

impl<'de> Deserialize<'de> for HexBytes {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        decode(&text)
            .map(Self)
            .ok_or_else(|| D::Error::custom("expected lowercase hex"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_is_strict() {
        assert_eq!(encode(&[0x00, 0x9f, 0xa0, 0xff]), "009fa0ff");
        assert_eq!(decode("009fa0ff"), Some(vec![0x00, 0x9f, 0xa0, 0xff]));
        assert_eq!(decode(""), Some(vec![]));
        for bad in ["0", "0g", "0A", " 00", "00 ", "0x00"] {
            assert_eq!(decode(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn fixed_length_values_refuse_other_lengths() {
        let value: Hex<2> = serde_json::from_str("\"00ff\"").unwrap();
        assert_eq!(value, Hex([0x00, 0xff]));
        assert_eq!(serde_json::to_string(&value).unwrap(), "\"00ff\"");
        assert!(serde_json::from_str::<Hex<2>>("\"00\"").is_err());
        assert!(serde_json::from_str::<Hex<2>>("\"00ff00\"").is_err());
        assert!(serde_json::from_str::<Hex<2>>("\"00FF\"").is_err());
        assert!(serde_json::from_str::<Hex<2>>("255").is_err());

        assert_eq!("00ff".parse(), Ok(Hex([0x00, 0xff])));
        let wrong = "00FF".parse::<Hex<2>>().unwrap_err();
        assert_eq!(wrong.to_string(), "expected 4 lowercase hex digits");
    }
}
