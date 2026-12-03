//! A read-only LevelDB reader, enough for a browser's localStorage folder: the
//! write-ahead logs (`*.log`) and the sorted tables (`*.ldb`, `*.sst`), uncompressed or
//! Snappy. It never opens the database, takes no lock and writes nothing: each file is read
//! whole with the default (shared) mode. The newest sequence number per key wins, and a
//! deletion hides older values. Checksums aren't verified; a damaged file fails its bounds
//! checks and is skipped.

use std::collections::HashMap;
use std::path::Path;

use super::snappy::{decompress, varint};

/// A key's newest record: its sequence number and value (`None`: deleted).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Record {
    pub seq: u64,
    pub value: Option<Vec<u8>>,
}

/// Every key's newest record in the folder, and a note per file that couldn't be read.
#[derive(Debug, Default)]
pub(crate) struct Read {
    pub records: HashMap<Vec<u8>, Record>,
    pub skipped: Vec<String>,
}

impl Read {
    fn apply(&mut self, key: &[u8], seq: u64, value: Option<&[u8]>) {
        let newer = self.records.get(key).is_none_or(|r| seq >= r.seq);
        if newer {
            self.records.insert(
                key.to_vec(),
                Record {
                    seq,
                    value: value.map(<[u8]>::to_vec),
                },
            );
        }
    }

    /// The live value of `key`.
    #[cfg(test)]
    pub(crate) fn get(&self, key: &[u8]) -> Option<&[u8]> {
        self.records.get(key)?.value.as_deref()
    }
}

/// Read every log and table in `dir`. A missing folder is an error; a file that doesn't
/// parse is noted in [`Read::skipped`] and the others still count.
pub(crate) fn read_dir(dir: &Path) -> Result<Read, String> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Read::default();
    let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    for path in files {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let parse: fn(&[u8], &mut Read) -> Result<(), String> = match ext {
            "log" => read_log,
            "ldb" | "sst" => read_table,
            _ => continue,
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        // A failed file must not leave half its records behind.
        let mut one = Read::default();
        match std::fs::read(&path)
            .map_err(|e| e.to_string())
            .and_then(|bytes| parse(&bytes, &mut one))
        {
            Ok(()) => {
                for (k, r) in one.records {
                    out.apply(&k, r.seq, r.value.as_deref());
                }
            }
            Err(e) => out.skipped.push(format!("{name}: {e}")),
        }
    }
    Ok(out)
}

const BLOCK: usize = 32 * 1024;
const HEADER: usize = 7;

/// A write-ahead log: its records reassembled, each a write batch.
fn read_log(bytes: &[u8], out: &mut Read) -> Result<(), String> {
    let mut pos = 0;
    let mut pending: Option<Vec<u8>> = None;
    while pos < bytes.len() {
        let left_in_block = BLOCK - pos % BLOCK;
        if left_in_block < HEADER {
            pos += left_in_block;
            continue;
        }
        let Some(h) = bytes.get(pos..pos + HEADER) else {
            break; // a torn tail: what came before stands
        };
        let len = usize::from(u16::from_le_bytes([h[4], h[5]]));
        let kind = h[6];
        let Some(data) = bytes.get(pos + HEADER..pos + HEADER + len) else {
            break;
        };
        if HEADER + len > left_in_block {
            return Err("log: a record crosses its block".into());
        }
        pos += HEADER + len;
        match kind {
            0 => {} // preallocated zeros
            1 => batch(data, out)?,
            2 => pending = Some(data.to_vec()),
            3 => pending
                .as_mut()
                .ok_or("log: a middle record without a first")?
                .extend_from_slice(data),
            4 => {
                let mut whole = pending.take().ok_or("log: a last record without a first")?;
                whole.extend_from_slice(data);
                batch(&whole, out)?;
            }
            k => return Err(format!("log: record type {k}")),
        }
    }
    Ok(())
}

/// A length-prefixed slice at `pos` of `b`, and the position after it.
fn slice(b: &[u8], pos: usize) -> Result<(&[u8], usize), String> {
    let (n, w) = varint(b.get(pos..).unwrap_or(&[])).ok_or("bad length")?;
    let n = usize::try_from(n).map_err(|_| "bad length")?;
    let start = pos + w;
    let end = start.checked_add(n).ok_or("bad length")?;
    let s = b.get(start..end).ok_or("truncated")?;
    Ok((s, end))
}

/// One write batch: a base sequence number, a count, then puts and deletes.
fn batch(b: &[u8], out: &mut Read) -> Result<(), String> {
    let head = b.get(..12).ok_or("batch: truncated header")?;
    let seq = u64::from_le_bytes(head[..8].try_into().unwrap_or_default());
    let count = u32::from_le_bytes(head[8..12].try_into().unwrap_or_default());
    let mut pos = 12;
    for i in 0..u64::from(count) {
        let tag = *b.get(pos).ok_or("batch: truncated")?;
        let (key, next) = slice(b, pos + 1).map_err(|e| format!("batch: {e}"))?;
        pos = next;
        match tag {
            1 => {
                let (value, next) = slice(b, pos).map_err(|e| format!("batch: {e}"))?;
                pos = next;
                out.apply(key, seq + i, Some(value));
            }
            0 => out.apply(key, seq + i, None),
            t => return Err(format!("batch: record tag {t}")),
        }
    }
    Ok(())
}

const MAGIC: u64 = 0xdb47_7524_8b80_fb57;
const FOOTER: usize = 48;

/// A block handle at `pos`: offset and size, and the position after it.
fn handle(b: &[u8], pos: usize) -> Result<((usize, usize), usize), String> {
    let mut at = pos;
    let mut next = || {
        let (v, w) = varint(b.get(at..).unwrap_or(&[])).ok_or("bad block handle")?;
        at += w;
        usize::try_from(v).map_err(|_| "bad block handle".to_string())
    };
    let (off, size) = (next()?, next()?);
    Ok(((off, size), at))
}

/// The contents of the block at `(off, size)`, decompressed.
fn block(bytes: &[u8], (off, size): (usize, usize)) -> Result<Vec<u8>, String> {
    let end = off.checked_add(size).ok_or("table: block out of range")?;
    let data = bytes.get(off..end).ok_or("table: block out of range")?;
    match bytes.get(end) {
        Some(0) => Ok(data.to_vec()),
        Some(1) => decompress(data),
        Some(t) => Err(format!("table: compression type {t}")),
        None => Err("table: block without a trailer".into()),
    }
}

/// A block's entries, (key, value) each.
type Entries = Vec<(Vec<u8>, Vec<u8>)>;

/// A block's entries as (key, value), keys rebuilt from their shared prefixes.
fn entries(b: &[u8]) -> Result<Entries, String> {
    let n = b.len().checked_sub(4).ok_or("block: too short")?;
    let restarts = u32::from_le_bytes(b[n..].try_into().unwrap_or_default());
    let restarts = usize::try_from(restarts).map_err(|_| "block: bad restarts")?;
    let end = restarts
        .checked_mul(4)
        .and_then(|r| n.checked_sub(r))
        .ok_or("block: bad restarts")?;
    let mut out = Vec::new();
    let mut key: Vec<u8> = Vec::new();
    let mut pos = 0;
    while pos < end {
        let mut next = || {
            let (v, w) = varint(b.get(pos..end).unwrap_or(&[])).ok_or("block: bad entry")?;
            pos += w;
            usize::try_from(v).map_err(|_| "block: bad entry".to_string())
        };
        let (shared, unshared, vlen) = (next()?, next()?, next()?);
        if shared > key.len() {
            return Err("block: bad shared prefix".into());
        }
        key.truncate(shared);
        let key_end = pos.checked_add(unshared).ok_or("block: bad entry")?;
        key.extend_from_slice(b.get(pos..key_end).ok_or("block: truncated")?);
        pos = key_end;
        let value_end = pos.checked_add(vlen).ok_or("block: bad entry")?;
        let value = b.get(pos..value_end).ok_or("block: truncated")?;
        pos = value_end;
        if pos > end {
            return Err("block: entry past its end".into());
        }
        out.push((key.clone(), value.to_vec()));
    }
    Ok(out)
}

/// A sorted table: the footer's index block, then each data block it names. Keys are
/// internal keys (the user key, then 8 bytes of sequence number and type).
fn read_table(bytes: &[u8], out: &mut Read) -> Result<(), String> {
    let start = bytes.len().checked_sub(FOOTER).ok_or("table: too short")?;
    let footer = &bytes[start..];
    let magic = u64::from_le_bytes(footer[40..].try_into().unwrap_or_default());
    if magic != MAGIC {
        return Err("table: not a table".into());
    }
    let (_meta, at) = handle(footer, 0)?;
    let (index, _) = handle(footer, at)?;
    for (_, value) in entries(&block(bytes, index)?)? {
        let (data, _) = handle(&value, 0)?;
        for (ikey, value) in entries(&block(bytes, data)?)? {
            let split = ikey
                .len()
                .checked_sub(8)
                .ok_or("table: short internal key")?;
            let tail = u64::from_le_bytes(ikey[split..].try_into().unwrap_or_default());
            let (seq, kind) = (tail >> 8, tail & 0xff);
            let user = &ikey[..split];
            match kind {
                1 => out.apply(user, seq, Some(&value)),
                0 => out.apply(user, seq, None),
                k => return Err(format!("table: value type {k}")),
            }
        }
    }
    Ok(())
}

/// Encoders for fixtures: what LevelDB writes, built by the tests themselves.
#[cfg(any(test, feature = "test-support"))]
pub(crate) mod fixture {
    use super::super::snappy::{compress_literals, put_varint};
    use super::*;

    /// One write-batch operation: a put (`Some`) or a delete.
    pub(crate) type Op<'a> = (&'a [u8], Option<&'a [u8]>);

    /// One table row: user key, sequence number, value (`None`: deleted).
    pub(crate) type Row<'a> = (&'a [u8], u64, Option<&'a [u8]>);

    fn put_slice(out: &mut Vec<u8>, s: &[u8]) {
        put_varint(out, s.len() as u64);
        out.extend_from_slice(s);
    }

    pub(crate) fn batch_bytes(seq: u64, ops: &[Op<'_>]) -> Vec<u8> {
        let mut b = seq.to_le_bytes().to_vec();
        b.extend((ops.len() as u32).to_le_bytes());
        for (k, v) in ops {
            b.push(u8::from(v.is_some()));
            put_slice(&mut b, k);
            if let Some(v) = v {
                put_slice(&mut b, v);
            }
        }
        b
    }

    /// A log holding `batches`, fragmented across blocks as LevelDB does.
    pub(crate) fn log(batches: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for b in batches {
            let mut rest = &b[..];
            let mut first = true;
            loop {
                let left = BLOCK - out.len() % BLOCK;
                if left < HEADER {
                    out.extend(std::iter::repeat_n(0u8, left));
                    continue;
                }
                let n = rest.len().min(left - HEADER);
                let last = n == rest.len();
                let kind = match (first, last) {
                    (true, true) => 1,
                    (true, false) => 2,
                    (false, false) => 3,
                    (false, true) => 4,
                };
                out.extend([0, 0, 0, 0]);
                out.extend((n as u16).to_le_bytes());
                out.push(kind);
                out.extend_from_slice(&rest[..n]);
                rest = &rest[n..];
                first = false;
                if last {
                    break;
                }
            }
        }
        out
    }

    fn block_bytes(entries: &[(Vec<u8>, Vec<u8>)]) -> Vec<u8> {
        // Restart at every entry (shared = 0) except the second of each pair, which
        // shares its prefix, so both forms are read.
        let mut b = Vec::new();
        let mut restarts = Vec::new();
        let mut prev: Vec<u8> = Vec::new();
        for (i, (k, v)) in entries.iter().enumerate() {
            let shared = if i % 2 == 1 {
                prev.iter().zip(k).take_while(|(a, b)| a == b).count()
            } else {
                restarts.push(b.len() as u32);
                0
            };
            put_varint(&mut b, shared as u64);
            put_varint(&mut b, (k.len() - shared) as u64);
            put_varint(&mut b, v.len() as u64);
            b.extend_from_slice(&k[shared..]);
            b.extend_from_slice(v);
            prev = k.clone();
        }
        if restarts.is_empty() {
            restarts.push(0);
        }
        for r in &restarts {
            b.extend(r.to_le_bytes());
        }
        b.extend((restarts.len() as u32).to_le_bytes());
        b
    }

    fn put_block(out: &mut Vec<u8>, contents: &[u8], snappy: bool) -> Vec<u8> {
        let (body, kind) = if snappy {
            (compress_literals(contents), 1u8)
        } else {
            (contents.to_vec(), 0u8)
        };
        let mut h = Vec::new();
        put_varint(&mut h, out.len() as u64);
        put_varint(&mut h, body.len() as u64);
        out.extend_from_slice(&body);
        out.push(kind);
        out.extend([0, 0, 0, 0]);
        h
    }

    /// A table of `(user key, seq, value)`, two keys per data block.
    pub(crate) fn table(rows: &[Row<'_>], snappy: bool) -> Vec<u8> {
        let mut out = Vec::new();
        let mut index = Vec::new();
        for chunk in rows.chunks(2) {
            let entries: Vec<(Vec<u8>, Vec<u8>)> = chunk
                .iter()
                .map(|(k, seq, v)| {
                    let mut ik = k.to_vec();
                    ik.extend(((seq << 8) | u64::from(v.is_some())).to_le_bytes());
                    (ik, v.unwrap_or_default().to_vec())
                })
                .collect();
            let last = entries.last().map(|e| e.0.clone()).unwrap_or_default();
            let h = put_block(&mut out, &block_bytes(&entries), snappy);
            index.push((last, h));
        }
        let meta = put_block(&mut out, &block_bytes(&[]), false);
        let idx = put_block(&mut out, &block_bytes(&index), snappy);
        let mut footer = meta;
        footer.extend(idx);
        footer.resize(40, 0);
        footer.extend(MAGIC.to_le_bytes());
        out.extend(footer);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::fixture::*;
    use super::*;

    #[test]
    fn a_log_s_batches_apply_in_order_and_deletes_hide_older_values() {
        let tmp = tempfile::TempDir::new().unwrap();
        let log = log(&[
            batch_bytes(1, &[(b"a", Some(b"1")), (b"b", Some(b"2"))]),
            batch_bytes(3, &[(b"a", Some(b"3")), (b"b", None)]),
        ]);
        std::fs::write(tmp.path().join("000003.log"), log).unwrap();
        let r = read_dir(tmp.path()).unwrap();
        assert_eq!(r.get(b"a"), Some(&b"3"[..]));
        assert_eq!(r.get(b"b"), None);
        assert!(r.skipped.is_empty());
    }

    #[test]
    fn a_record_fragmented_across_blocks_is_reassembled() {
        let tmp = tempfile::TempDir::new().unwrap();
        let big = vec![b'x'; 80_000];
        let log = log(&[
            batch_bytes(1, &[(b"small", Some(b"s"))]),
            batch_bytes(2, &[(b"big", Some(&big))]),
            batch_bytes(3, &[(b"after", Some(b"z"))]),
        ]);
        assert!(log.len() > 2 * BLOCK);
        std::fs::write(tmp.path().join("000001.log"), log).unwrap();
        let r = read_dir(tmp.path()).unwrap();
        assert_eq!(r.get(b"big").map(<[u8]>::len), Some(80_000));
        assert_eq!(r.get(b"after"), Some(&b"z"[..]));
    }

    #[test]
    fn tables_plain_and_snappy_read_and_the_newest_sequence_wins_across_files() {
        let tmp = tempfile::TempDir::new().unwrap();
        let rows: [Row<'_>; 5] = [
            (b"key-a", 5, Some(b"old")),
            (b"key-b", 6, Some(b"b")),
            (b"key-c", 7, Some(b"c")),
            (b"key-d", 8, None),
            (b"key-e", 9, Some(b"e")),
        ];
        std::fs::write(tmp.path().join("000005.ldb"), table(&rows, false)).unwrap();
        let newer: [Row<'_>; 2] = [(b"key-a", 20, Some(b"new")), (b"key-e", 2, Some(b"stale"))];
        std::fs::write(tmp.path().join("000007.sst"), table(&newer, true)).unwrap();
        // A log older than the table for one key.
        std::fs::write(
            tmp.path().join("000009.log"),
            log(&[batch_bytes(1, &[(b"key-b", Some(b"older"))])]),
        )
        .unwrap();
        let r = read_dir(tmp.path()).unwrap();
        assert_eq!(r.get(b"key-a"), Some(&b"new"[..]));
        assert_eq!(r.get(b"key-b"), Some(&b"b"[..]));
        assert_eq!(r.get(b"key-c"), Some(&b"c"[..]));
        assert_eq!(r.get(b"key-d"), None);
        assert_eq!(r.get(b"key-e"), Some(&b"e"[..]));
        assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    }

    #[test]
    fn a_damaged_file_is_skipped_and_the_rest_still_read() {
        let tmp = tempfile::TempDir::new().unwrap();
        std::fs::write(
            tmp.path().join("000001.log"),
            log(&[batch_bytes(1, &[(b"ok", Some(b"yes"))])]),
        )
        .unwrap();
        let mut bad = table(&[(b"k", 1, Some(b"v"))], true);
        let n = bad.len();
        bad[n - 30] ^= 0xff; // the footer's handles
        bad.truncate(n - 1);
        std::fs::write(tmp.path().join("000002.ldb"), bad).unwrap();
        std::fs::write(tmp.path().join("000003.ldb"), b"garbage").unwrap();
        // A handle whose offset and size overflow: an error, never a panic.
        let mut huge = Vec::new();
        for v in [0u64, 0, u64::MAX - 1, 10] {
            super::super::snappy::put_varint(&mut huge, v);
        }
        huge.resize(40, 0);
        huge.extend(MAGIC.to_le_bytes());
        assert!(read_table(&huge, &mut Read::default()).is_err());
        // A log whose batch claims more records than it holds.
        let mut torn = batch_bytes(5, &[(b"ok", Some(b"no"))]);
        torn[8] = 9;
        std::fs::write(tmp.path().join("000004.log"), log(&[torn])).unwrap();
        std::fs::write(tmp.path().join("LOCK"), b"").unwrap();
        let r = read_dir(tmp.path()).unwrap();
        assert_eq!(
            r.get(b"ok"),
            Some(&b"yes"[..]),
            "a failed file adds nothing"
        );
        assert_eq!(r.skipped.len(), 3, "{:?}", r.skipped);
        assert!(read_dir(&tmp.path().join("missing")).is_err());
    }
}
