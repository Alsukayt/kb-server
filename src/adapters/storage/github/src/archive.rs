//! Unpacks the repository archive GitHub sends: a gzip stream holding a
//! tar file.
//!
//! Pure Rust, no platform code, so it builds for wasm32: the deflate
//! decoder is miniz_oxide (already in the lock files), the gzip frame,
//! its CRC-32 and the tar reader are written here.
//!
//! The tar reader knows what `git archive` writes: ustar headers of 512
//! bytes with the `prefix` field for long paths, pax extended headers
//! (`x`) whose `path` record replaces the next entry's path, the pax
//! global header (`g`) that names the commit, and GNU long names (`L`) for
//! safety. Only regular files are returned. Links, folders and anything
//! else are never returned. Every path loses its first folder, the
//! `<owner>-<repo>-<sha>/` that GitHub puts around the tree. That folder
//! is the first segment of the first entry; an entry under any other
//! first folder refuses the whole archive.
//!
//! The gzip reader reads one member only, as GitHub sends it. Bytes after
//! the first member's trailer are ignored.
//!
//! The work is bounded as it goes ([`ArchiveLimits`]): the unpacked bytes,
//! the bytes and the number of files kept. Passing one stops at once with
//! `OverBudget`, and nothing is returned.

use kb_core::{ArchiveLimits, ArchivedFile, StorageError};
use miniz_oxide::inflate::stream::{InflateState, inflate};
use miniz_oxide::{DataFormat, MZError, MZFlush, MZStatus};

const BLOCK: usize = 512;

/// The largest pax or long name entry read, in bytes. Invented.
const MAX_META_BYTES: u64 = 64 * 1024;

fn bad(what: &'static str) -> StorageError {
    StorageError::Adapter { what, status: None }
}

const BAD_GZIP: &str = "the archive is not a gzip stream the adapter reads";
const BAD_TAR: &str = "the archive is not a tar file the adapter reads";

/// The CRC-32 of gzip (IEEE 802.3, reflected).
pub(crate) fn crc32(mut crc: u32, data: &[u8]) -> u32 {
    crc = !crc;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// The length of the gzip header at the start of `data`.
fn gzip_header(data: &[u8]) -> Result<usize, StorageError> {
    if data.len() < 10 || data[0] != 0x1f || data[1] != 0x8b || data[2] != 8 {
        return Err(bad(BAD_GZIP));
    }
    let flags = data[3];
    if flags & 0xe0 != 0 {
        return Err(bad(BAD_GZIP));
    }
    let mut at = 10;
    if flags & 4 != 0 {
        let len = data.get(at..at + 2).ok_or(bad(BAD_GZIP))?;
        at += 2 + usize::from(u16::from_le_bytes([len[0], len[1]]));
    }
    for bit in [8u8, 16] {
        if flags & bit != 0 {
            let end = data
                .get(at..)
                .and_then(|d| d.iter().position(|&b| b == 0))
                .ok_or(bad(BAD_GZIP))?;
            at += end + 1;
        }
    }
    if flags & 2 != 0 {
        at += 2;
    }
    if at > data.len() {
        return Err(bad(BAD_GZIP));
    }
    Ok(at)
}

/// Unpacks `gz`, keeping the regular files whose path `keep` accepts.
pub fn unpack(
    gz: &[u8],
    keep: &dyn Fn(&str) -> bool,
    limits: &ArchiveLimits,
) -> Result<Vec<ArchivedFile>, StorageError> {
    let start = gzip_header(gz)?;
    let mut state = InflateState::new_boxed(DataFormat::Raw);
    let mut input = &gz[start..];
    let mut out = vec![0u8; 64 * 1024];
    let mut tar = Tar::new(keep, limits);
    let mut crc = 0u32;
    let mut total: u64 = 0;
    loop {
        let r = inflate(&mut state, input, &mut out, MZFlush::None);
        input = &input[r.bytes_consumed..];
        let chunk = &out[..r.bytes_written];
        total += chunk.len() as u64;
        if total > limits.max_unpacked_bytes && !cfg!(feature = "break_github_archive_unpacked") {
            return Err(StorageError::OverBudget);
        }
        crc = crc32(crc, chunk);
        tar.push(chunk)?;
        match r.status {
            Ok(MZStatus::StreamEnd) => break,
            Ok(_) => {
                if r.bytes_consumed == 0 && r.bytes_written == 0 {
                    return Err(bad(BAD_GZIP));
                }
            }
            Err(MZError::Buf) if r.bytes_written > 0 => {}
            Err(_) => return Err(bad(BAD_GZIP)),
        }
    }
    let trailer = input.get(..8).ok_or(bad(BAD_GZIP))?;
    let want_crc = u32::from_le_bytes([trailer[0], trailer[1], trailer[2], trailer[3]]);
    let want_len = u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
    if (want_crc != crc || want_len != total as u32) && !cfg!(feature = "break_github_archive_crc")
    {
        return Err(bad(BAD_GZIP));
    }
    tar.finish()
}

/// Where the bytes of the current entry go.
enum Sink {
    Skip,
    Keep(String, Vec<u8>),
    Pax(Vec<u8>),
    LongName(Vec<u8>),
}

enum Part {
    Header,
    Body { data: u64, pad: u64, sink: Sink },
    End,
}

struct Tar<'a> {
    keep: &'a dyn Fn(&str) -> bool,
    limits: &'a ArchiveLimits,
    pending: Vec<u8>,
    part: Part,
    next_path: Option<String>,
    /// The first segment of the first entry: the folder around the tree.
    top: Option<String>,
    files: Vec<ArchivedFile>,
    kept: u64,
}

fn octal(field: &[u8]) -> Option<u64> {
    if field.first().is_some_and(|b| b & 0x80 != 0) {
        return None;
    }
    let text: Vec<u8> = field
        .iter()
        .copied()
        .take_while(|&b| b != 0)
        .filter(|&b| b != b' ')
        .collect();
    if text.is_empty() {
        return Some(0);
    }
    let mut n: u64 = 0;
    for b in text {
        if !(b'0'..=b'7').contains(&b) {
            return None;
        }
        n = n.checked_mul(8)?.checked_add(u64::from(b - b'0'))?;
    }
    Some(n)
}

fn text(field: &[u8]) -> Option<String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    String::from_utf8(field[..end].to_vec()).ok()
}

/// The `path` record of a pax header, if any.
fn pax_path(data: &[u8]) -> Option<String> {
    let mut rest = data;
    let mut found = None;
    while !rest.is_empty() {
        let space = rest.iter().position(|&b| b == b' ')?;
        let len: usize = std::str::from_utf8(&rest[..space]).ok()?.parse().ok()?;
        if len <= space || len > rest.len() {
            return None;
        }
        let record = &rest[space + 1..len];
        let record = record.strip_suffix(b"\n")?;
        let eq = record.iter().position(|&b| b == b'=')?;
        if &record[..eq] == b"path" {
            found = Some(String::from_utf8(record[eq + 1..].to_vec()).ok()?);
        }
        rest = &rest[len..];
    }
    found
}

/// The path inside the repository: the first folder, `top`, dropped,
/// refused when it could name anything outside the tree.
fn inner_path<'p>(full: &'p str, top: &str) -> Option<&'p str> {
    let (first, rest) = full.split_once('/')?;
    if first != top && !cfg!(feature = "break_github_archive_top") {
        return None;
    }
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let fine = !rest.is_empty()
        && !rest.starts_with('/')
        && rest
            .split('/')
            .all(|s| !s.is_empty() && s != "." && s != "..");
    fine.then_some(rest)
}

impl<'a> Tar<'a> {
    fn new(keep: &'a dyn Fn(&str) -> bool, limits: &'a ArchiveLimits) -> Self {
        Self {
            keep,
            limits,
            pending: Vec::new(),
            part: Part::Header,
            next_path: None,
            top: None,
            files: Vec::new(),
            kept: 0,
        }
    }

    fn push(&mut self, data: &[u8]) -> Result<(), StorageError> {
        if matches!(self.part, Part::End) {
            return Ok(());
        }
        self.pending.extend_from_slice(data);
        let mut at = 0;
        loop {
            let avail = self.pending.len() - at;
            match &mut self.part {
                Part::End => break,
                Part::Header => {
                    if avail < BLOCK {
                        break;
                    }
                    let block: [u8; BLOCK] = self.pending[at..at + BLOCK]
                        .try_into()
                        .map_err(|_| bad(BAD_TAR))?;
                    at += BLOCK;
                    self.part = self.header(&block)?;
                }
                Part::Body { data, pad, sink } => {
                    if *data > 0 {
                        let n = (*data).min(avail as u64) as usize;
                        if n == 0 {
                            break;
                        }
                        let bytes = &self.pending[at..at + n];
                        match sink {
                            Sink::Skip => {}
                            Sink::Keep(_, buf) | Sink::Pax(buf) | Sink::LongName(buf) => {
                                buf.extend_from_slice(bytes);
                            }
                        }
                        at += n;
                        *data -= n as u64;
                        continue;
                    }
                    if *pad > 0 {
                        let n = (*pad).min(avail as u64) as usize;
                        if n == 0 {
                            break;
                        }
                        at += n;
                        *pad -= n as u64;
                        continue;
                    }
                    let sink = std::mem::replace(sink, Sink::Skip);
                    self.part = Part::Header;
                    self.close(sink)?;
                }
            }
        }
        self.pending.drain(..at);
        Ok(())
    }

    fn close(&mut self, sink: Sink) -> Result<(), StorageError> {
        match sink {
            Sink::Skip => {}
            Sink::Keep(path, content) => self.files.push(ArchivedFile { path, content }),
            Sink::Pax(data) => {
                if !cfg!(feature = "break_github_archive_pax")
                    && let Some(p) = pax_path(&data)
                {
                    self.next_path = Some(p);
                }
            }
            Sink::LongName(data) => {
                self.next_path = Some(text(&data).ok_or(bad(BAD_TAR))?);
            }
        }
        Ok(())
    }

    fn header(&mut self, block: &[u8; BLOCK]) -> Result<Part, StorageError> {
        if block.iter().all(|&b| b == 0) {
            return Ok(Part::End);
        }
        let stored = octal(&block[148..156]).ok_or(bad(BAD_TAR))?;
        let sum: u64 = block
            .iter()
            .enumerate()
            .map(|(i, &b)| {
                if (148..156).contains(&i) {
                    32
                } else {
                    u64::from(b)
                }
            })
            .sum();
        if sum != stored {
            return Err(bad(BAD_TAR));
        }
        let size = octal(&block[124..136]).ok_or(bad(BAD_TAR))?;
        let pad = (BLOCK as u64 - size % BLOCK as u64) % BLOCK as u64;
        let kind = block[156];
        let name = text(&block[0..100]).ok_or(bad(BAD_TAR))?;
        let ustar = &block[257..262] == b"ustar";
        let prefix = if ustar && !cfg!(feature = "break_github_archive_prefix") {
            text(&block[345..500]).ok_or(bad(BAD_TAR))?
        } else {
            String::new()
        };
        let joined = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let sink = match kind {
            b'x' | b'L'
                if size > MAX_META_BYTES && !cfg!(feature = "break_github_archive_meta") =>
            {
                return Err(bad(BAD_TAR));
            }
            b'x' => Sink::Pax(Vec::new()),
            b'L' => Sink::LongName(Vec::new()),
            b'g' => Sink::Skip,
            _ => {
                let full = self.next_path.take().unwrap_or(joined);
                let first = full.split('/').next().unwrap_or("");
                let top = self.top.get_or_insert_with(|| first.to_owned());
                let wrong = first.is_empty() || first != top.as_str();
                if wrong && !cfg!(feature = "break_github_archive_top") {
                    return Err(bad(BAD_TAR));
                }
                let regular = kind == b'0' || kind == 0;
                let link = kind == b'2' && cfg!(feature = "break_github_archive_links");
                match inner_path(&full, top) {
                    Some(path) if (regular || link) && (self.keep)(path) => {
                        self.kept += size;
                        let over = self.kept > self.limits.max_kept_bytes
                            || self.files.len() >= self.limits.max_kept_files;
                        if over && !cfg!(feature = "break_github_archive_kept") {
                            return Err(StorageError::OverBudget);
                        }
                        if link {
                            let target = text(&block[157..257]).unwrap_or_default();
                            self.files.push(ArchivedFile {
                                path: path.to_owned(),
                                content: target.into_bytes(),
                            });
                            Sink::Skip
                        } else {
                            Sink::Keep(path.to_owned(), Vec::new())
                        }
                    }
                    _ => Sink::Skip,
                }
            }
        };
        Ok(Part::Body {
            data: size,
            pad,
            sink,
        })
    }

    fn finish(mut self) -> Result<Vec<ArchivedFile>, StorageError> {
        match self.part {
            Part::End => {}
            _ if cfg!(feature = "break_github_archive_end") => {}
            _ => return Err(bad(BAD_TAR)),
        }
        self.files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(self.files)
    }
}
