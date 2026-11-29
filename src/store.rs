//! The state file: fixed-size numeric records, so it can never hold message text (NFR-4).
//! Saved through tmp + rename, so a killed process leaves the old or the new file (NFR-8).

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasherDefault, Hasher};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use crate::paths::{O_NOFOLLOW, O_NONBLOCK};
use crate::pricing::{Flags, Usage, cost_pico};
use crate::render::Totals;

const MAGIC: [u8; 4] = *b"MCSB";
const VERSION: u32 = 2;
const HEADER_LEN: usize = 32;
const FILE_LEN: usize = 32;
const RECORD_LEN: usize = 48;
const CHECKSUM_LEN: usize = 8;
const MAX_STATE_BYTES: u64 = 64 << 20;
const FLAG_INCOMPLETE: u32 = 1;
const RECORD_FLAG_FAST: u32 = 1;
const RECORD_FLAG_GEO_US: u32 = 2;
/// Records older than this many days are dropped.
pub const RETENTION_DAYS: i32 = 8;
pub const STATE_FILE: &str = "state.bin";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Record {
    pub id: u64,
    pub session: u64,
    pub day: i32,
    pub model: u32,
    pub flags: u32,
    pub input: u32,
    pub output: u32,
    pub cache_write_5m: u32,
    pub cache_write_1h: u32,
    pub cache_read: u32,
}

impl Record {
    pub fn pack_flags(flags: Flags) -> u32 {
        u32::from(flags.fast) * RECORD_FLAG_FAST | u32::from(flags.geo_us) * RECORD_FLAG_GEO_US
    }

    fn usage(&self) -> Usage {
        Usage {
            input: self.input.into(),
            output: self.output.into(),
            cache_write_5m: self.cache_write_5m.into(),
            cache_write_1h: self.cache_write_1h.into(),
            cache_read: self.cache_read.into(),
        }
    }

    fn pricing_flags(&self) -> Flags {
        Flags { fast: self.flags & RECORD_FLAG_FAST != 0, geo_us: self.flags & RECORD_FLAG_GEO_US != 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEntry {
    pub path: u64,
    pub inode: u64,
    pub offset: u64,
    /// Hash of the bytes just before `offset`, to notice a file rewritten in place.
    pub tail: u64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Summary {
    pub session: Totals,
    pub today: Totals,
    pub week: Totals,
}

/// Keys are already hashes, so hashing them again would only waste CPU.
#[derive(Default)]
pub struct IdentityHasher(u64);

impl Hasher for IdentityHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self.0.rotate_left(8) ^ u64::from(b);
        }
    }
    fn write_u64(&mut self, value: u64) {
        self.0 = value;
    }
}

type Index = HashMap<u64, usize, BuildHasherDefault<IdentityHasher>>;

#[derive(Debug, Default)]
pub struct Store {
    records: Vec<Record>,
    files: Vec<FileEntry>,
    index: Option<Index>,
    pub last_scan: u64,
    pub incomplete: bool,
    dirty: bool,
}

fn checksum(bytes: &[u8]) -> u64 {
    let mut hash = 0x9e37_79b9_7f4a_7c15u64;
    for word in bytes.chunks_exact(8) {
        let value = u64::from_le_bytes(word.try_into().unwrap_or([0; 8]));
        hash = (hash ^ value).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }
    hash
}

/// Sequential little-endian reader over bytes whose length was already validated.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, tail) = self.0.split_at(N);
        self.0 = tail;
        head.try_into().unwrap_or([0; N])
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn u64(&mut self) -> u64 {
        u64::from_le_bytes(self.take())
    }
}

impl Store {
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    pub fn file(&self, path: u64) -> Option<FileEntry> {
        self.files.iter().find(|f| f.path == path).copied()
    }

    pub fn set_file(&mut self, entry: FileEntry) {
        match self.files.iter_mut().find(|f| f.path == entry.path) {
            Some(existing) if *existing == entry => {}
            Some(existing) => {
                *existing = entry;
                self.dirty = true;
            }
            None => {
                self.files.push(entry);
                self.dirty = true;
            }
        }
    }

    pub fn files(&self) -> &[FileEntry] {
        &self.files
    }

    /// Forgets offsets of files that no longer exist or fell out of retention.
    pub fn retain_files(&mut self, keep: impl Fn(u64) -> bool) {
        let before = self.files.len();
        self.files.retain(|f| keep(f.path));
        self.dirty |= self.files.len() != before;
    }

    /// One record per message id (REQ-4). The smallest session and day win, so the result
    /// does not depend on reading order; the counters follow the latest line.
    pub fn upsert(&mut self, record: Record) {
        let records = &self.records;
        let index = self
            .index
            .get_or_insert_with(|| records.iter().enumerate().map(|(i, r)| (r.id, i)).collect());
        match index.get(&record.id) {
            Some(&position) => {
                let existing = &mut self.records[position];
                let merged = Record { session: existing.session.min(record.session), day: existing.day.min(record.day), ..record };
                if *existing != merged {
                    *existing = merged;
                    self.dirty = true;
                }
            }
            None => {
                index.insert(record.id, self.records.len());
                self.records.push(record);
                self.dirty = true;
            }
        }
    }

    pub fn prune(&mut self, min_day: i32) {
        let before = self.records.len();
        self.records.retain(|r| r.day >= min_day);
        if self.records.len() != before {
            self.index = None;
            self.dirty = true;
        }
    }

    /// Single pass over all records, priced at render time so a new table fixes history.
    pub fn summarize(&self, session: u64, today: i32) -> Summary {
        let mut summary = Summary::default();
        for record in &self.records {
            let usage = record.usage();
            let cost = cost_pico(record.model, &usage, record.pricing_flags());
            let add = |totals: &mut Totals| {
                totals.tokens += usage.displayed_tokens();
                match cost {
                    Some(pico) => totals.pico_usd += pico,
                    None => totals.unknown_cost = true,
                }
            };
            if record.session == session {
                add(&mut summary.session);
            }
            if record.day == today {
                add(&mut summary.today);
            }
            if record.day > today - 7 && record.day <= today {
                add(&mut summary.week);
            }
        }
        summary
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        let size = HEADER_LEN + self.files.len() * FILE_LEN + self.records.len() * RECORD_LEN + CHECKSUM_LEN;
        let mut out = Vec::with_capacity(size);
        out.extend_from_slice(&MAGIC);
        out.extend_from_slice(&VERSION.to_le_bytes());
        out.extend_from_slice(&self.last_scan.to_le_bytes());
        out.extend_from_slice(&(if self.incomplete { FLAG_INCOMPLETE } else { 0 }).to_le_bytes());
        out.extend_from_slice(&(self.files.len() as u32).to_le_bytes());
        out.extend_from_slice(&(self.records.len() as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for f in &self.files {
            out.extend_from_slice(&f.path.to_le_bytes());
            out.extend_from_slice(&f.inode.to_le_bytes());
            out.extend_from_slice(&f.offset.to_le_bytes());
            out.extend_from_slice(&f.tail.to_le_bytes());
        }
        for r in &self.records {
            out.extend_from_slice(&r.id.to_le_bytes());
            out.extend_from_slice(&r.session.to_le_bytes());
            out.extend_from_slice(&r.day.to_le_bytes());
            out.extend_from_slice(&r.model.to_le_bytes());
            out.extend_from_slice(&r.flags.to_le_bytes());
            for count in [r.input, r.output, r.cache_write_5m, r.cache_write_1h, r.cache_read] {
                out.extend_from_slice(&count.to_le_bytes());
            }
        }
        let sum = checksum(&out);
        out.extend_from_slice(&sum.to_le_bytes());
        out
    }

    /// None for anything that is not a complete, intact state of this version.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        if bytes.len() < HEADER_LEN + CHECKSUM_LEN || bytes.len() % 8 != 0 {
            return None;
        }
        let (body, stored) = bytes.split_at(bytes.len() - CHECKSUM_LEN);
        if u64::from_le_bytes(stored.try_into().ok()?) != checksum(body) {
            return None;
        }
        let mut reader = Reader(body);
        if reader.take::<4>() != MAGIC || reader.u32() != VERSION {
            return None;
        }
        let last_scan = reader.u64();
        let incomplete = reader.u32() & FLAG_INCOMPLETE != 0;
        let n_files = reader.u32() as usize;
        let n_records = reader.u32() as usize;
        let _reserved = reader.u32();
        let expected = n_files.checked_mul(FILE_LEN)?.checked_add(n_records.checked_mul(RECORD_LEN)?)?;
        if reader.0.len() != expected {
            return None;
        }
        let files = (0..n_files)
            .map(|_| FileEntry { path: reader.u64(), inode: reader.u64(), offset: reader.u64(), tail: reader.u64() })
            .collect();
        let records = (0..n_records)
            .map(|_| Record {
                id: reader.u64(),
                session: reader.u64(),
                day: reader.u32() as i32,
                model: reader.u32(),
                flags: reader.u32(),
                input: reader.u32(),
                output: reader.u32(),
                cache_write_5m: reader.u32(),
                cache_write_1h: reader.u32(),
                cache_read: reader.u32(),
            })
            .collect();
        Some(Self { records, files, index: None, last_scan, incomplete, dirty: false })
    }

    /// Any failure yields an empty store, which is rebuilt from the transcripts.
    pub fn load(dir: &Path) -> Self {
        read_private(&dir.join(STATE_FILE), MAX_STATE_BYTES)
            .ok()
            .and_then(|bytes| Self::from_bytes(&bytes))
            .unwrap_or_default()
    }

    pub fn save(&mut self, dir: &Path) -> io::Result<()> {
        write_atomic(dir, STATE_FILE, &self.to_bytes())?;
        self.dirty = false;
        Ok(())
    }
}

/// Reads a regular file without following symlinks or blocking on a FIFO.
pub fn read_private(path: &Path, max_bytes: u64) -> io::Result<Vec<u8>> {
    let file = OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_NONBLOCK).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return Err(io::Error::from(io::ErrorKind::InvalidData));
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Writes through a private temporary file and renames it into place.
pub fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<()> {
    let tmp = dir.join(format!("{name}.{}.tmp", std::process::id()));
    let _ = fs::remove_file(&tmp); // A leftover from a killed process with a recycled pid.
    let result = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&tmp)
        .and_then(|mut file| file.write_all(bytes))
        .and_then(|()| fs::rename(&tmp, dir.join(name)));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}
