use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::hook_rt_sqlite_wal::{load_wal_overlay, parse_table_col_indices};

const MAX_VISITED_PAGES: usize = 16384;
const MAX_OVERFLOW_HOPS: usize = 256;
const MAX_PAYLOAD_BYTES: usize = 1024 * 1024;

#[derive(Debug)]
enum ColVal {
    Null,
    Int(i64),
    Text(String),
    Other,
}

struct SqliteReader {
    file: File,
    file_len: u64,
    page_size: usize,
    usable_size: usize,
    wal: HashMap<u32, Vec<u8>>,
}

pub(crate) fn lookup_conversation_agent_name(db_path: &Path, conv_id: &str) -> Option<String> {
    if conv_id.is_empty() || !db_path.is_file() {
        return None;
    }
    let mut rdr = SqliteReader::open(db_path)?;
    let (root_page, conv_idx, agent_idx) = rdr.find_conversation_table()?;
    let need = conv_idx.max(agent_idx);
    rdr.scan_table(root_page, |payload| {
        let cols = decode_record(payload, need)?;
        if !matches!(cols.get(conv_idx), Some(ColVal::Text(s)) if s == conv_id) {
            return None;
        }
        match cols.get(agent_idx) {
            Some(ColVal::Text(name)) => Some(Some(name.clone())),
            _ => Some(None),
        }
    })
    .flatten()
}

impl SqliteReader {
    fn open(path: &Path) -> Option<Self> {
        let mut file = File::open(path).ok()?;
        let file_len = file.metadata().ok()?.len();
        if file_len < 100 {
            return None;
        }
        let mut hdr = [0u8; 100];
        file.read_exact(&mut hdr).ok()?;
        if &hdr[..16] != b"SQLite format 3\0" {
            return None;
        }
        let raw_ps = u16::from_be_bytes([hdr[16], hdr[17]]) as usize;
        let page_size = if raw_ps == 1 { 65536 } else { raw_ps };
        if !(512..=65536).contains(&page_size) || !page_size.is_power_of_two() {
            return None;
        }
        let usable_size = page_size.checked_sub(hdr[20] as usize)?;
        if usable_size < 480 {
            return None;
        }
        let wal = load_wal_overlay(path, page_size);
        Some(Self { file, file_len, page_size, usable_size, wal })
    }

    fn read_page(&mut self, pg_no: u32) -> Option<Vec<u8>> {
        if pg_no == 0 {
            return None;
        }
        if let Some(p) = self.wal.get(&pg_no) {
            return Some(p.clone());
        }
        let off = u64::from(pg_no - 1).checked_mul(self.page_size as u64)?;
        if off.checked_add(self.page_size as u64)? > self.file_len {
            return None;
        }
        self.file.seek(SeekFrom::Start(off)).ok()?;
        let mut buf = vec![0u8; self.page_size];
        self.file.read_exact(&mut buf).ok()?;
        Some(buf)
    }

    fn find_conversation_table(&mut self) -> Option<(u32, usize, usize)> {
        self.scan_table(1, |payload| {
            let cols = decode_record(payload, 4)?;
            let is_tbl = matches!(cols.first(), Some(ColVal::Text(t)) if t == "table");
            let is_cs = matches!(
                cols.get(1),
                Some(ColVal::Text(n)) if n.eq_ignore_ascii_case("conversation_summaries")
            );
            if !is_tbl || !is_cs {
                return None;
            }
            let root = match cols.get(3) {
                Some(ColVal::Int(n)) if *n > 0 && *n <= i64::from(u32::MAX) => *n as u32,
                _ => return None,
            };
            let sql = match cols.get(4) {
                Some(ColVal::Text(s)) => s.as_str(),
                _ => return None,
            };
            let (ci, ai) = parse_table_col_indices(sql)?;
            Some((root, ci, ai))
        })
    }

    fn scan_table<T>(&mut self, root: u32, mut on_row: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
        let mut stack = vec![root];
        let mut visited = HashSet::new();
        while let Some(pg_no) = stack.pop() {
            if pg_no == 0 || visited.len() >= MAX_VISITED_PAGES || !visited.insert(pg_no) {
                continue;
            }
            let Some(page) = self.read_page(pg_no) else { continue; };
            let hdr_off = if pg_no == 1 { 100 } else { 0 };
            if hdr_off + 8 > page.len() { continue; }
            let ptype = page[hdr_off];
            let cells = u16::from_be_bytes([page[hdr_off + 3], page[hdr_off + 4]]) as usize;
            if ptype == 0x05 {
                if hdr_off + 12 + cells * 2 > page.len() { continue; }
                let right = u32::from_be_bytes(page[hdr_off + 8..hdr_off + 12].try_into().ok()?);
                for c in 0..cells {
                    let po = hdr_off + 12 + c * 2;
                    let ptr = u16::from_be_bytes([page[po], page[po + 1]]) as usize;
                    if ptr + 4 <= page.len() {
                        stack.push(u32::from_be_bytes(page[ptr..ptr + 4].try_into().ok()?));
                    }
                }
                // Visit rightmost (newest rowid) leaves first for O(height) live-session lookups.
                stack.push(right);
            } else if ptype == 0x0d {
                if hdr_off + 8 + cells * 2 > page.len() { continue; }
                for c in (0..cells).rev() {
                    let po = hdr_off + 8 + c * 2;
                    let ptr = u16::from_be_bytes([page[po], page[po + 1]]) as usize;
                    if let Some(payload) = self.read_leaf_cell(&page, ptr)
                        && let Some(found) = on_row(&payload)
                    {
                        return Some(found);
                    }
                }
            }
        }
        None
    }

    fn read_leaf_cell(&mut self, page: &[u8], ptr: usize) -> Option<Vec<u8>> {
        if ptr >= page.len() { return None; }
        let (p_u64, n1) = read_varint(&page[ptr..])?;
        let (_, n2) = read_varint(&page[ptr + n1..])?;
        let total = usize::try_from(p_u64).ok()?;
        if total > MAX_PAYLOAD_BYTES { return None; }
        let data_start = ptr + n1 + n2;
        let u = self.usable_size;
        let x = u.checked_sub(35)?;
        if total <= x {
            return page.get(data_start..data_start.checked_add(total)?).map(|s| s.to_vec());
        }
        let m = ((u - 12) * 32 / 255).saturating_sub(23);
        let k = m + ((total - m) % (u - 4));
        let local = if k <= x { k } else { m };
        let ov_off = data_start.checked_add(local)?;
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(page.get(data_start..ov_off)?);
        let mut next_pg = u32::from_be_bytes(page.get(ov_off..ov_off + 4)?.try_into().ok()?);
        let (mut seen, mut hops) = (HashSet::new(), 0usize);
        while out.len() < total && next_pg != 0 && hops < MAX_OVERFLOW_HOPS && seen.insert(next_pg) {
            let ov_page = self.read_page(next_pg)?;
            if ov_page.len() < 4 || u > ov_page.len() { return None; }
            next_pg = u32::from_be_bytes(ov_page[..4].try_into().ok()?);
            let take = (total - out.len()).min(u - 4);
            out.extend_from_slice(ov_page.get(4..4 + take)?);
            hops += 1;
        }
        (out.len() == total).then_some(out)
    }
}

fn read_varint(buf: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for (i, &b) in buf.iter().take(9).enumerate() {
        if i == 8 { return Some(((v << 8) | u64::from(b), 9)); }
        v = (v << 7) | u64::from(b & 0x7f);
        if (b & 0x80) == 0 { return Some((v, i + 1)); }
    }
    None
}

fn decode_record(payload: &[u8], max_col: usize) -> Option<Vec<ColVal>> {
    let (hdr_u64, n0) = read_varint(payload)?;
    let hdr_size = usize::try_from(hdr_u64).ok()?;
    if hdr_size < n0 || hdr_size > payload.len() { return None; }
    let (mut types, mut hp) = (Vec::new(), n0);
    while hp < hdr_size && types.len() <= max_col {
        let (st, sn) = read_varint(&payload[hp..hdr_size])?;
        types.push(st);
        hp += sn;
    }
    let (mut off, mut cols) = (hdr_size, Vec::with_capacity(types.len()));
    for st in types {
        let val = match st {
            0 => ColVal::Null,
            1..=6 => {
                let sz = [0, 1, 2, 3, 4, 6, 8][st as usize];
                let bytes = payload.get(off..off + sz)?;
                off += sz;
                let mut acc = if (bytes[0] & 0x80) != 0 { -1i64 } else { 0i64 };
                for &b in bytes { acc = (acc << 8) | i64::from(b); }
                ColVal::Int(acc)
            }
            7 => { off = off.checked_add(8)?; if off > payload.len() { return None; } ColVal::Other }
            8 => ColVal::Int(0),
            9 => ColVal::Int(1),
            10 | 11 => return None,
            n if n >= 12 && n % 2 == 0 => {
                off = off.checked_add(usize::try_from((n - 12) / 2).ok()?)?;
                if off > payload.len() { return None; }
                ColVal::Other
            }
            n => {
                let end = off.checked_add(usize::try_from((n - 13) / 2).ok()?)?;
                let s = String::from_utf8_lossy(payload.get(off..end)?).into_owned();
                off = end;
                ColVal::Text(s)
            }
        };
        cols.push(val);
    }
    Some(cols)
}
