//! Incremental reader for Claude Code transcripts. The format is not a public contract,
//! so anything unexpected is skipped instead of being treated as an error.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use memchr::{memchr_iter, memmem, memrchr};
use serde_json::Value;

use crate::hash::fnv64;
use crate::paths::{O_NOFOLLOW, O_NONBLOCK};
use crate::pricing::{Flags, model_key};
use crate::sandbox;
use crate::store::{FileEntry, RETENTION_DAYS, Record, Store};

const CHUNK_BYTES: usize = 256 << 10;
const MAX_LINE_BYTES: usize = 16 << 20;
const SCAN_INTERVAL_SECS: u64 = 30;
const MAX_WALK_DEPTH: usize = 4;
const STALE_TMP_SECS: u64 = 60;
const DAY_SECS: i64 = 86_400;
/// Long enough to cover whole lines: the end of a JSON line alone often repeats.
const TAIL_BYTES: u64 = 4096;

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub min_day: i32,
    pub deadline: Instant,
}

/// Local calendar day number for an epoch timestamp (REQ-6).
pub fn local_day(epoch: i64) -> i32 {
    (epoch + sandbox::utc_offset(epoch)).div_euclid(DAY_SECS) as i32
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Parses `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)` into epoch seconds.
pub fn parse_timestamp(text: &str) -> Option<i64> {
    let bytes = text.as_bytes();
    if bytes.len() < 20 || bytes[4] != b'-' || bytes[7] != b'-' || bytes[10] != b'T' {
        return None;
    }
    let number = |range: std::ops::Range<usize>| -> Option<i64> { text.get(range)?.parse().ok() };
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 60 {
        return None;
    }
    let zone = text.get(19..)?;
    let zone = zone.strip_prefix('.').map_or(zone, |rest| rest.trim_start_matches(|c: char| c.is_ascii_digit()));
    let offset = if zone == "Z" {
        0
    } else {
        let sign = match zone.as_bytes().first()? {
            b'+' => 1,
            b'-' => -1,
            _ => return None,
        };
        let hours: i64 = zone.get(1..3)?.parse().ok()?;
        let minutes = zone.get(3..)?;
        let minutes: i64 = minutes.strip_prefix(':').unwrap_or(minutes).parse().ok()?;
        sign * (hours * 3600 + minutes * 60)
    };
    Some(days_from_civil(year, month, day) * DAY_SECS + hour * 3600 + minute * 60 + second - offset)
}

fn clamp(value: Option<&Value>) -> u32 {
    value.and_then(Value::as_u64).map_or(0, |v| v.min(u64::from(u32::MAX)) as u32)
}

/// Turns one transcript line into a record, or None if it is not a billable message.
fn parse_line(line: &[u8], fallback_time: i64) -> Option<Record> {
    // Cheap byte filter so that large tool results are never parsed.
    if memmem::find(line, b"\"usage\"").is_none() || memmem::find(line, b"assistant").is_none() {
        return None;
    }
    let value: Value = serde_json::from_slice(line).ok()?;
    if value.get("type")?.as_str()? != "assistant" {
        return None;
    }
    let message = value.get("message")?;
    let usage = message.get("usage")?.as_object()?;
    let model = message.get("model").and_then(Value::as_str).unwrap_or("");
    if model == "<synthetic>" {
        return None;
    }
    let id = message
        .get("id")
        .or_else(|| value.get("requestId"))
        .or_else(|| value.get("uuid"))?
        .as_str()?;
    let session = value.get("sessionId").and_then(Value::as_str).unwrap_or("");
    let time = value
        .get("timestamp")
        .and_then(Value::as_str)
        .and_then(parse_timestamp)
        .unwrap_or(fallback_time);

    let total_writes = clamp(usage.get("cache_creation_input_tokens"));
    let breakdown = usage.get("cache_creation");
    let write_1h = clamp(breakdown.and_then(|c| c.get("ephemeral_1h_input_tokens")));
    let write_5m = clamp(breakdown.and_then(|c| c.get("ephemeral_5m_input_tokens"))).max(total_writes.saturating_sub(write_1h));
    let text_field = |name: &str| usage.get(name).and_then(Value::as_str);
    let flags = Flags { fast: text_field("speed") == Some("fast"), geo_us: text_field("inference_geo") == Some("us") };

    Some(Record {
        id: fnv64(id.as_bytes()),
        session: fnv64(session.as_bytes()),
        day: local_day(time),
        model: model_key(model),
        flags: Record::pack_flags(flags),
        input: clamp(usage.get("input_tokens")),
        output: clamp(usage.get("output_tokens")),
        cache_write_5m: write_5m,
        cache_write_1h: write_1h,
        cache_read: clamp(usage.get("cache_read_input_tokens")),
    })
}

fn process_lines(store: &mut Store, lines: &[u8], fallback_time: i64, min_day: i32) {
    let mut start = 0;
    for newline in memchr_iter(b'\n', lines) {
        if let Some(record) = parse_line(&lines[start..newline], fallback_time) {
            if record.day >= min_day {
                store.upsert(record);
            }
        }
        start = newline + 1;
    }
}

/// Hash of up to TAIL_BYTES ending at `offset`. Zero on failure, which only forces a reread.
fn tail_hash(file: &mut File, offset: u64) -> u64 {
    let length = offset.min(TAIL_BYTES) as usize;
    let mut bytes = [0u8; TAIL_BYTES as usize];
    let read = file
        .seek(SeekFrom::Start(offset - length as u64))
        .and_then(|_| file.read_exact(&mut bytes[..length]));
    if read.is_ok() { fnv64(&bytes[..length]) } else { 0 }
}

fn path_key(path: &Path) -> u64 {
    fnv64(path.as_os_str().as_bytes())
}

/// Reads new complete lines from `path`. Returns false when the deadline stopped it early;
/// the offset is saved, so the next run continues from there. A missing file counts as done.
pub fn ingest_file(store: &mut Store, path: &Path, limits: &Limits) -> bool {
    let Ok(metadata) = fs::symlink_metadata(path) else { return true };
    if !metadata.file_type().is_file() {
        return true;
    }
    let key = path_key(path);
    let previous = store.file(key).filter(|e| e.inode == metadata.ino() && e.offset <= metadata.len());
    // A same-size rewrite goes unnoticed here; that keeps the idle path to a single stat.
    if previous.is_some_and(|e| e.offset == metadata.len()) {
        return true;
    }

    let Ok(mut file) = OpenOptions::new().read(true).custom_flags(O_NOFOLLOW | O_NONBLOCK).open(path) else {
        return true;
    };
    let mut offset = match previous {
        Some(entry) if tail_hash(&mut file, entry.offset) == entry.tail => entry.offset,
        _ => 0,
    };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return true;
    }
    let fallback_time = metadata.mtime();
    let mut buffer: Vec<u8> = Vec::with_capacity(CHUNK_BYTES);
    let mut finished = false;
    // The deadline is checked after each chunk, so a run always reads at least one chunk.
    // A line longer than what fits in one run's budget is retried from its start.
    loop {
        let filled = buffer.len();
        buffer.resize(filled + CHUNK_BYTES, 0);
        let read = match file.read(&mut buffer[filled..]) {
            Ok(read) => read,
            Err(e) if e.kind() == ErrorKind::Interrupted => {
                buffer.truncate(filled);
                continue;
            }
            Err(_) => {
                buffer.truncate(filled);
                finished = true;
                break;
            }
        };
        buffer.truncate(filled + read);
        if read == 0 {
            finished = true;
            break;
        }
        match memrchr(b'\n', &buffer) {
            Some(last) => {
                process_lines(store, &buffer[..=last], fallback_time, limits.min_day);
                offset += last as u64 + 1;
                buffer.drain(..=last);
            }
            None if buffer.len() > MAX_LINE_BYTES => {
                // Skips the bytes seen so far. The rest of this line will fail to parse.
                offset += buffer.len() as u64;
                buffer.clear();
            }
            None => {}
        }
        if Instant::now() >= limits.deadline {
            break;
        }
    }
    let tail = tail_hash(&mut file, offset);
    store.set_file(FileEntry { path: key, inode: metadata.ino(), offset, tail });
    finished
}

struct Found {
    path: PathBuf,
    size: u64,
    inode: u64,
    mtime: i64,
}

fn walk(dir: &Path, depth: usize, oldest: i64, found: &mut Vec<Found>) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(metadata) = entry.metadata() else { continue };
        let path = entry.path();
        if metadata.is_dir() {
            if depth < MAX_WALK_DEPTH {
                walk(&path, depth + 1, oldest, found);
            }
        } else if metadata.is_file() && path.extension().is_some_and(|e| e == "jsonl") && metadata.mtime() >= oldest {
            found.push(Found { size: metadata.len(), inode: metadata.ino(), mtime: metadata.mtime(), path });
        }
    }
}

/// Removes temporary files left behind by processes that were killed mid-save.
fn remove_stale_tmp(state_dir: &Path, now: u64) {
    let Ok(entries) = fs::read_dir(state_dir) else { return };
    for entry in entries.flatten() {
        if !entry.file_name().as_bytes().ends_with(b".tmp") {
            continue;
        }
        let modified = entry.metadata().and_then(|m| m.modified()).ok();
        let age = modified.and_then(|m| m.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| now.saturating_sub(d.as_secs()));
        if age > STALE_TMP_SECS {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Resolves the path from stdin, accepting only a regular file inside the projects root.
fn current_transcript(root: &Path, transcript: Option<&str>) -> Option<PathBuf> {
    let raw = Path::new(transcript?);
    if !fs::symlink_metadata(raw).ok()?.file_type().is_file() {
        return None;
    }
    let resolved = fs::canonicalize(raw).ok()?;
    resolved.starts_with(root).then_some(resolved)
}

/// One run of ingestion: the current transcript first, then the rest at most every 30 s.
pub fn refresh(store: &mut Store, projects: &Path, state_dir: &Path, transcript: Option<&str>, limits: &Limits) {
    let Ok(root) = fs::canonicalize(projects) else { return };
    let mut complete = true;
    if let Some(path) = current_transcript(&root, transcript) {
        complete &= ingest_file(store, &path, limits);
    }

    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    // A last_scan in the future means the clock moved back; waiting for it would stop scans.
    let scan_due = store.incomplete || store.last_scan > now || now - store.last_scan >= SCAN_INTERVAL_SECS;
    if scan_due {
        let oldest = now as i64 - i64::from(RETENTION_DAYS + 1) * DAY_SECS;
        let mut found = Vec::new();
        walk(&root, 0, oldest, &mut found);
        // Newest first, so the numbers that matter most settle first.
        found.sort_unstable_by_key(|f| std::cmp::Reverse(f.mtime));
        let known: HashMap<u64, FileEntry> = store.files().iter().map(|e| (e.path, *e)).collect();
        let mut scan_complete = true;
        for item in &found {
            let up_to_date = known
                .get(&path_key(&item.path))
                .is_some_and(|e| e.inode == item.inode && e.offset == item.size);
            if !up_to_date && !ingest_file(store, &item.path, limits) {
                scan_complete = false;
                break;
            }
        }
        if scan_complete {
            let seen: HashSet<u64> = found.iter().map(|f| path_key(&f.path)).collect();
            store.retain_files(|key| seen.contains(&key));
            store.last_scan = now;
            store.mark_dirty();
            remove_stale_tmp(state_dir, now);
        }
        complete &= scan_complete;
    }
    if store.incomplete != !complete {
        store.incomplete = !complete;
        store.mark_dirty();
    }
}
