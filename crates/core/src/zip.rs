// SPDX-License-Identifier: AGPL-3.0-or-later
//! A ZIP archive written front to back, for an export that is never whole
//! in memory and whose output cannot be gone back into.
//!
//! Every entry is stored without compression (what is backed up is mostly
//! compressed already, and the reader of an export should be able to trust
//! the simplest tool it has). Every entry uses the ZIP64 fields, whatever
//! its size: the sizes of an entry are not known when its header goes out,
//! and a reader has to know then whether they will be four or eight bytes
//! long. The checksum and the sizes follow the data in a data descriptor
//! (general-purpose bit 3) and are repeated in the central directory.
//!
//! The writer holds no file: it hands out the bytes that frame the data
//! and is told the data as the caller writes it.
//!
//! Format: PKWARE APPNOTE 6.3.x, sections 4.3 (records), 4.4 (fields),
//! 4.5.3 (ZIP64 extended information), 4.5.5/Info-ZIP `UT` (timestamp).

/// What has to be in the name of an entry for every common tool to take it:
/// see [`ZipWriter::begin_file`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ZipNameError {
    Empty,
    TooLong,
    /// Absolute, with a `..` or an empty component, a backslash or a
    /// control character.
    Unsafe,
}

struct Entry {
    name: String,
    mode: u32,
    mtime: i64,
    crc: u32,
    size: u64,
    header_at: u64,
}

pub struct ZipWriter {
    offset: u64,
    entries: Vec<Entry>,
    open: Option<(Entry, Crc32)>,
}

const VERSION_ZIP64: u16 = 45;
/// Bit 3: sizes and checksum follow the data. Bit 11: the name is UTF-8.
const FLAGS: u16 = (1 << 3) | (1 << 11);
const MADE_BY_UNIX: u16 = (3 << 8) | VERSION_ZIP64;
const U32_ELSEWHERE: u32 = u32::MAX;
const U16_ELSEWHERE: u16 = u16::MAX;

impl Default for ZipWriter {
    fn default() -> Self {
        Self::new()
    }
}

impl ZipWriter {
    pub fn new() -> Self {
        Self {
            offset: 0,
            entries: Vec::new(),
            open: None,
        }
    }

    /// Bytes handed out and told so far: where the archive's end is now.
    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn entries(&self) -> usize {
        self.entries.len()
    }

    /// Whether `name` can be an entry's name: relative, `/` separated, no
    /// `.` or `..` or empty component, no backslash, no control character,
    /// at most 65535 bytes.
    pub fn check_name(name: &str) -> Result<(), ZipNameError> {
        if name.is_empty() {
            return Err(ZipNameError::Empty);
        }
        if name.len() > usize::from(u16::MAX) {
            return Err(ZipNameError::TooLong);
        }
        let safe = name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
            && !name.chars().any(|c| c == '\\' || c.is_control());
        if safe {
            Ok(())
        } else {
            Err(ZipNameError::Unsafe)
        }
    }

    /// Begins an entry and returns its header. `mtime` is in Unix seconds,
    /// `mode` the permission bits (the entry is always a regular file).
    ///
    /// Panics when an entry is open or the name does not pass
    /// [`Self::check_name`]: both are mistakes of the caller's, not of the
    /// data.
    pub fn begin_file(&mut self, name: &str, mtime: i64, mode: u32) -> Vec<u8> {
        assert!(self.open.is_none(), "the entry before is not ended");
        Self::check_name(name).expect("an entry's name is checked by the caller");
        let entry = Entry {
            name: name.to_owned(),
            mode: 0o100_000 | (mode & 0o7777),
            mtime,
            crc: 0,
            size: 0,
            header_at: self.offset,
        };
        let (time, date) = dos_time(mtime);
        let mut out = Vec::with_capacity(30 + name.len() + 29);
        out.extend_from_slice(&0x0403_4b50_u32.to_le_bytes());
        out.extend_from_slice(&VERSION_ZIP64.to_le_bytes());
        out.extend_from_slice(&FLAGS.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes()); // stored
        out.extend_from_slice(&time.to_le_bytes());
        out.extend_from_slice(&date.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes()); // checksum: in the descriptor
        out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        let extra = [zip64_local(), unix_time(mtime)].concat();
        out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(&extra);
        self.offset += out.len() as u64;
        self.open = Some((entry, Crc32::new()));
        out
    }

    /// Tells the writer the next bytes of the open entry. The caller writes
    /// them itself, right after what [`Self::begin_file`] returned.
    pub fn data(&mut self, bytes: &[u8]) {
        let (entry, crc) = self.open.as_mut().expect("no entry is open");
        crc.update(bytes);
        entry.size += bytes.len() as u64;
        self.offset += bytes.len() as u64;
    }

    /// Ends the open entry and returns what follows its data.
    pub fn end_file(&mut self) -> Vec<u8> {
        let (mut entry, crc) = self.open.take().expect("no entry is open");
        entry.crc = crc.finish();
        let mut out = Vec::with_capacity(24);
        out.extend_from_slice(&0x0807_4b50_u32.to_le_bytes());
        out.extend_from_slice(&entry.crc.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
        out.extend_from_slice(&entry.size.to_le_bytes());
        self.offset += out.len() as u64;
        self.entries.push(entry);
        out
    }

    /// The central directory and the end records. Nothing follows them.
    pub fn finish(self) -> Vec<u8> {
        assert!(self.open.is_none(), "the last entry is not ended");
        let directory_at = self.offset;
        let mut out = Vec::new();
        for entry in &self.entries {
            let (time, date) = dos_time(entry.mtime);
            out.extend_from_slice(&0x0201_4b50_u32.to_le_bytes());
            out.extend_from_slice(&MADE_BY_UNIX.to_le_bytes());
            out.extend_from_slice(&VERSION_ZIP64.to_le_bytes());
            out.extend_from_slice(&FLAGS.to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes());
            out.extend_from_slice(&time.to_le_bytes());
            out.extend_from_slice(&date.to_le_bytes());
            out.extend_from_slice(&entry.crc.to_le_bytes());
            out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
            out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
            out.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            let mut extra = Vec::with_capacity(28 + 9);
            extra.extend_from_slice(&0x0001_u16.to_le_bytes());
            extra.extend_from_slice(&24_u16.to_le_bytes());
            extra.extend_from_slice(&entry.size.to_le_bytes());
            extra.extend_from_slice(&entry.size.to_le_bytes());
            extra.extend_from_slice(&entry.header_at.to_le_bytes());
            extra.extend_from_slice(&unix_time(entry.mtime));
            out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
            out.extend_from_slice(&0_u16.to_le_bytes()); // comment
            out.extend_from_slice(&0_u16.to_le_bytes()); // disk
            out.extend_from_slice(&0_u16.to_le_bytes()); // internal attributes
            out.extend_from_slice(&(entry.mode << 16).to_le_bytes());
            out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
            out.extend_from_slice(entry.name.as_bytes());
            out.extend_from_slice(&extra);
        }
        let directory_len = out.len() as u64;
        let count = self.entries.len() as u64;
        let zip64_end_at = directory_at + directory_len;

        out.extend_from_slice(&0x0606_4b50_u32.to_le_bytes());
        out.extend_from_slice(&44_u64.to_le_bytes());
        out.extend_from_slice(&MADE_BY_UNIX.to_le_bytes());
        out.extend_from_slice(&VERSION_ZIP64.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(&directory_len.to_le_bytes());
        out.extend_from_slice(&directory_at.to_le_bytes());

        out.extend_from_slice(&0x0706_4b50_u32.to_le_bytes());
        out.extend_from_slice(&0_u32.to_le_bytes());
        out.extend_from_slice(&zip64_end_at.to_le_bytes());
        out.extend_from_slice(&1_u32.to_le_bytes());

        out.extend_from_slice(&0x0605_4b50_u32.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out.extend_from_slice(&U16_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&U16_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&U32_ELSEWHERE.to_le_bytes());
        out.extend_from_slice(&0_u16.to_le_bytes());
        out
    }
}

/// The ZIP64 field of a local header whose sizes come in the descriptor.
fn zip64_local() -> Vec<u8> {
    let mut extra = Vec::with_capacity(20);
    extra.extend_from_slice(&0x0001_u16.to_le_bytes());
    extra.extend_from_slice(&16_u16.to_le_bytes());
    extra.extend_from_slice(&0_u64.to_le_bytes());
    extra.extend_from_slice(&0_u64.to_le_bytes());
    extra
}

/// Info-ZIP's `UT` field: the modification time in whole seconds, where
/// the DOS fields hold two-second steps of a local time without a zone.
/// Times outside its 32 bits are left to the DOS fields.
fn unix_time(mtime: i64) -> Vec<u8> {
    let Ok(seconds) = i32::try_from(mtime) else {
        return Vec::new();
    };
    let mut extra = Vec::with_capacity(9);
    extra.extend_from_slice(&0x5455_u16.to_le_bytes());
    extra.extend_from_slice(&5_u16.to_le_bytes());
    extra.push(1);
    extra.extend_from_slice(&seconds.to_le_bytes());
    extra
}

/// DOS time and date of a Unix time, as UTC. The format begins in 1980 and
/// ends in 2107; a time outside is given as the nearest end.
fn dos_time(mtime: i64) -> (u16, u16) {
    const DAY: i64 = 86_400;
    let first = 315_532_800; // 1980-01-01
    let last = 4_354_819_198; // 2107-12-31 23:59:58
    let seconds = mtime.clamp(first, last);
    let (days, of_day) = (seconds.div_euclid(DAY), seconds.rem_euclid(DAY));
    // Civil date of a day count (Howard Hinnant's `civil_from_days`).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    let time = (of_day / 3600) << 11 | (of_day % 3600 / 60) << 5 | (of_day % 60 / 2);
    let date = (year - 1980) << 9 | month << 5 | day;
    (time as u16, date as u16)
}

/// CRC-32 of ZIP (IEEE 802.3, reflected, polynomial 0xEDB88320).
pub struct Crc32(u32);

const CRC_TABLE: [u32; 256] = {
    let mut table = [0_u32; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = if value & 1 == 1 {
                (value >> 1) ^ 0xEDB8_8320
            } else {
                value >> 1
            };
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};

impl Default for Crc32 {
    fn default() -> Self {
        Self::new()
    }
}

impl Crc32 {
    pub fn new() -> Self {
        Self(u32::MAX)
    }

    pub fn update(&mut self, bytes: &[u8]) {
        let mut crc = self.0;
        for byte in bytes {
            crc = CRC_TABLE[usize::from((crc as u8) ^ byte)] ^ (crc >> 8);
        }
        self.0 = crc;
    }

    pub fn finish(self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_the_one_every_zip_tool_computes() {
        let mut crc = Crc32::new();
        crc.update(b"1234");
        crc.update(b"56789");
        assert_eq!(crc.finish(), 0xCBF4_3926);
        assert_eq!(Crc32::new().finish(), 0);
    }

    #[test]
    fn dos_times_are_utc_and_stay_inside_the_format() {
        // 2026-12-04 01:02:03 UTC.
        let (time, date) = dos_time(1_796_346_123);
        assert_eq!((date >> 9) + 1980, 2026);
        assert_eq!((date >> 5) & 15, 12);
        assert_eq!(date & 31, 4);
        assert_eq!((time >> 11, (time >> 5) & 63, (time & 31) * 2), (1, 2, 2));
        // A leap day.
        let (_, date) = dos_time(1_709_164_800);
        assert_eq!(
            ((date >> 9) + 1980, (date >> 5) & 15, date & 31),
            (2024, 2, 29)
        );
        assert_eq!(dos_time(0), dos_time(315_532_800));
        assert_eq!(dos_time(i64::MAX), dos_time(4_354_819_198));
    }

    #[test]
    fn names_that_a_tool_could_take_out_of_the_folder_are_refused() {
        for name in ["a.txt", "dir/a.txt", "ž/日本.txt", "a b/.hidden"] {
            assert_eq!(ZipWriter::check_name(name), Ok(()), "{name}");
        }
        for name in ["/a", "a//b", "../a", "a/../b", "a/.", "a\\b", "a\nb", "a/"] {
            assert_eq!(
                ZipWriter::check_name(name),
                Err(ZipNameError::Unsafe),
                "{name}"
            );
        }
        assert_eq!(ZipWriter::check_name(""), Err(ZipNameError::Empty));
        assert_eq!(
            ZipWriter::check_name(&"a".repeat(70_000)),
            Err(ZipNameError::TooLong)
        );
    }

    /// The records where a reader looks for them. That real tools read the
    /// archive is tested with `unzip` and Python by the export's tests.
    #[test]
    fn the_archive_ends_in_the_records_that_lead_to_its_directory() {
        let mut zip = ZipWriter::new();
        let mut archive = zip.begin_file("a/b.txt", 1_796_346_123, 0o644);
        zip.data(b"hello ");
        zip.data(b"world");
        archive.extend_from_slice(b"hello world");
        archive.extend(zip.end_file());
        archive.extend(zip.begin_file("empty", 0, 0o600));
        archive.extend(zip.end_file());
        assert_eq!(zip.offset(), archive.len() as u64);
        assert_eq!(zip.entries(), 2);
        let directory_at = archive.len() as u64;
        archive.extend(zip.finish());

        let u32_at = |at: usize| u32::from_le_bytes(archive[at..at + 4].try_into().unwrap());
        let u64_at = |at: usize| u64::from_le_bytes(archive[at..at + 8].try_into().unwrap());
        let end = archive.len() - 22;
        assert_eq!(u32_at(end), 0x0605_4b50);
        let locator = end - 20;
        assert_eq!(u32_at(locator), 0x0706_4b50);
        let zip64_end = u64_at(locator + 8) as usize;
        assert_eq!(u32_at(zip64_end), 0x0606_4b50);
        assert_eq!(u64_at(zip64_end + 32), 2);
        assert_eq!(u64_at(zip64_end + 48), directory_at);
        assert_eq!(u32_at(directory_at as usize), 0x0201_4b50);
        // The first entry's descriptor: checksum of "hello world", sizes.
        let descriptor = 30 + 7 + 29 + 11;
        assert_eq!(u32_at(descriptor), 0x0807_4b50);
        assert_eq!(u32_at(descriptor + 4), 0x0D4A_1185);
        assert_eq!(u64_at(descriptor + 8), 11);
    }
}
