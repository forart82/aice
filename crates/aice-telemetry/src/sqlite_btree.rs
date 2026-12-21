use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use aice_governance::{JsonValue, parse_json};

use crate::sqlite_wal::PagedDb;

const MAX_PAYLOAD_READ: usize = 16_384;
const MAX_PAGES_GUARD: usize = 250_000;

#[derive(Debug, Clone)]
pub(crate) struct SqliteScanResult {
    pub entries: BTreeMap<String, Vec<String>>,
    pub pages_read: usize,
    pub db_bytes: u64,
    pub ok: bool,
    pub message: String,
}

fn read_varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut val = 0u64;
    for i in 0..9 {
        let b = *buf.get(*pos)?;
        *pos += 1;
        if i == 8 {
            return Some((val << 8) | b as u64);
        }
        val = (val << 7) | (b & 0x7f) as u64;
        if b & 0x80 == 0 {
            return Some(val);
        }
    }
    Some(val)
}

fn serial_len(st: u64) -> usize {
    match st {
        0 | 8 | 9 => 0,
        1 => 1,
        2 => 2,
        3 => 3,
        4 => 4,
        5 => 6,
        6 | 7 => 8,
        s if s >= 12 && s % 2 == 0 => ((s - 12) / 2) as usize,
        s if s >= 13 => ((s - 13) / 2) as usize,
        _ => 0,
    }
}

fn read_signed_int(bytes: &[u8]) -> i64 {
    let mut v = if bytes.first().is_some_and(|&b| b & 0x80 != 0) { -1i64 } else { 0i64 };
    for &b in bytes {
        v = (v << 8) | (b as i64);
    }
    v
}

fn decode_record_cols(payload: &[u8], max_col: usize) -> Option<Vec<(u64, &[u8])>> {
    let mut pos = 0usize;
    let hdr_len = read_varint(payload, &mut pos)? as usize;
    if hdr_len > payload.len() || hdr_len < pos {
        return None;
    }
    let mut types = Vec::new();
    while pos < hdr_len && types.len() <= max_col {
        types.push(read_varint(payload, &mut pos)?);
    }
    let mut data_pos = hdr_len;
    let mut out = Vec::with_capacity(types.len());
    for st in types {
        let len = serial_len(st);
        let end = data_pos.checked_add(len)?;
        if end > payload.len() {
            return None;
        }
        out.push((st, &payload[data_pos..end]));
        data_pos = end;
    }
    Some(out)
}

fn read_cell_payload(
    pdb: &mut PagedDb,
    page: &[u8],
    cell_off: usize,
    payload_buf: &mut Vec<u8>,
    ov_buf: &mut [u8],
) -> bool {
    let mut pos = cell_off;
    let Some(payload_len_u64) = read_varint(page, &mut pos) else { return false };
    if read_varint(page, &mut pos).is_none() {
        return false;
    }
    let u = pdb.usable_size;
    let x = u - 35;
    let m = ((u - 12) * 32 / 255).saturating_sub(23);
    let payload_len = payload_len_u64.min(usize::MAX as u64) as usize;
    let (local_len, mut ov_pg) = if payload_len <= x {
        (payload_len, 0u32)
    } else {
        let k = m + ((payload_len - m) % (u - 4));
        let loc = if k <= x { k } else { m };
        let ov_off = pos.saturating_add(loc);
        let Some(ov_slice) = page.get(ov_off..ov_off + 4) else { return false };
        (loc, u32::from_be_bytes([ov_slice[0], ov_slice[1], ov_slice[2], ov_slice[3]]))
    };
    let Some(local_slice) = page.get(pos..pos.saturating_add(local_len)) else { return false };
    payload_buf.clear();
    let target = payload_len.min(MAX_PAYLOAD_READ);
    payload_buf.extend_from_slice(&local_slice[..local_slice.len().min(target)]);
    let mut hops = 0usize;
    while payload_buf.len() < target && ov_pg != 0 && hops < 8 {
        hops += 1;
        if !pdb.read_page(ov_pg, ov_buf) {
            break;
        }
        ov_pg = u32::from_be_bytes([ov_buf[0], ov_buf[1], ov_buf[2], ov_buf[3]]);
        let take = (target - payload_buf.len()).min(u - 4);
        payload_buf.extend_from_slice(&ov_buf[4..4 + take]);
    }
    true
}

fn visit_table_btree(pdb: &mut PagedDb, root_pg: u32, mut on_payload: impl FnMut(&[u8])) {
    let mut stack = vec![root_pg];
    let mut visited = BTreeSet::new();
    let mut page = vec![0u8; pdb.page_size];
    let mut ov_buf = vec![0u8; pdb.page_size];
    let mut payload = Vec::with_capacity(4096);
    while let Some(pgno) = stack.pop() {
        if pgno == 0 || !visited.insert(pgno) || visited.len() > MAX_PAGES_GUARD {
            continue;
        }
        if !pdb.read_page(pgno, &mut page) {
            continue;
        }
        let hdr_off = if pgno == 1 { 100 } else { 0 };
        if hdr_off + 8 > page.len() {
            continue;
        }
        let ptype = page[hdr_off];
        let count = u16::from_be_bytes([page[hdr_off + 3], page[hdr_off + 4]]) as usize;
        if ptype == 0x05 && hdr_off + 12 <= page.len() {
            let right = u32::from_be_bytes([
                page[hdr_off + 8], page[hdr_off + 9], page[hdr_off + 10], page[hdr_off + 11],
            ]);
            stack.push(right);
            let ptrs_start = hdr_off + 12;
            for i in (0..count).rev() {
                let p_off = ptrs_start + i * 2;
                let Some(ps) = page.get(p_off..p_off + 2) else { break };
                let cell_off = u16::from_be_bytes([ps[0], ps[1]]) as usize;
                if let Some(cs) = page.get(cell_off..cell_off + 4) {
                    stack.push(u32::from_be_bytes([cs[0], cs[1], cs[2], cs[3]]));
                }
            }
        } else if ptype == 0x0d {
            let ptrs_start = hdr_off + 8;
            for i in 0..count {
                let p_off = ptrs_start + i * 2;
                let Some(ps) = page.get(p_off..p_off + 2) else { break };
                let cell_off = u16::from_be_bytes([ps[0], ps[1]]) as usize;
                if read_cell_payload(pdb, &page, cell_off, &mut payload, &mut ov_buf) {
                    on_payload(&payload);
                }
            }
        }
    }
}

fn find_col_indices(create_sql: &str) -> (usize, usize) {
    let Some(open) = create_sql.find('(') else { return (0, 5) };
    let body = &create_sql[open + 1..];
    let (mut id_col, mut ws_col, mut depth, mut col_idx, mut start) = (0usize, 5usize, 0usize, 0usize, 0usize);
    for (i, ch) in body.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' if depth > 0 => depth -= 1,
            ',' | ')' if depth == 0 => {
                let tok = body[start..i]
                    .split_whitespace()
                    .next()
                    .unwrap_or("")
                    .trim_matches(|c| matches!(c, '`' | '"' | '[' | ']'));
                if tok.eq_ignore_ascii_case("conversation_id") { id_col = col_idx; }
                else if tok.eq_ignore_ascii_case("workspace_uris") { ws_col = col_idx; }
                col_idx += 1;
                start = i + 1;
                if ch == ')' { break; }
            }
            _ => {}
        }
    }
    (id_col, ws_col)
}

pub(crate) fn scan_conversation_summaries_btree(
    db_path: &Path,
    decode_uri: fn(&str) -> String,
) -> SqliteScanResult {
    let db_bytes = std::fs::metadata(db_path).map(|m| m.len()).unwrap_or(0);
    let mut pdb = match PagedDb::open(db_path) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return SqliteScanResult {
                entries: BTreeMap::new(), pages_read: 0, db_bytes, ok: false,
                message: "not a valid SQLite 3 database header".into(),
            };
        }
        Err(msg) => {
            return SqliteScanResult {
                entries: BTreeMap::new(), pages_read: 0, db_bytes, ok: false, message: msg,
            };
        }
    };
    let mut table_info: Option<(u32, usize, usize)> = None;
    visit_table_btree(&mut pdb, 1, |payload| {
        if table_info.is_some() { return; }
        let Some(cols) = decode_record_cols(payload, 4) else { return };
        if cols.len() < 5 { return; }
        let Ok(kind) = std::str::from_utf8(cols[0].1) else { return };
        let Ok(name) = std::str::from_utf8(cols[1].1) else { return };
        if kind == "table" && name == "conversation_summaries" {
            let root_pg = match cols[3].0 {
                8 => 0,
                9 => 1,
                1..=6 => read_signed_int(cols[3].1).max(0) as u32,
                _ => 0,
            };
            let sql = std::str::from_utf8(cols[4].1).unwrap_or("");
            let (id_c, ws_c) = find_col_indices(sql);
            if root_pg > 0 { table_info = Some((root_pg, id_c, ws_c)); }
        }
    });
    let Some((root_pg, id_col, ws_col)) = table_info else {
        return SqliteScanResult {
            entries: BTreeMap::new(), pages_read: pdb.pages_read, db_bytes, ok: false,
            message: "conversation_summaries table not found in sqlite_master".into(),
        };
    };
    let max_col = id_col.max(ws_col);
    let mut entries = BTreeMap::new();
    visit_table_btree(&mut pdb, root_pg, |payload| {
        let Some(cols) = decode_record_cols(payload, max_col) else { return };
        if cols.len() <= max_col { return; }
        let Ok(id) = std::str::from_utf8(cols[id_col].1) else { return };
        let Ok(ws_raw) = std::str::from_utf8(cols[ws_col].1) else { return };
        if id.is_empty() || ws_raw.is_empty() || !ws_raw.starts_with('[') { return; }
        if let Ok(JsonValue::Array(items)) = parse_json(ws_raw) {
            let paths: Vec<String> = items
                .iter()
                .filter_map(JsonValue::as_str)
                .map(|u| decode_uri(u.strip_prefix("file://").unwrap_or(u)))
                .filter(|s| !s.is_empty())
                .collect();
            if !paths.is_empty() { entries.insert(id.to_string(), paths); }
        }
    });
    let pages_read = pdb.pages_read;
    let mb = db_bytes as f64 / (1024.0 * 1024.0);
    let message = format!("B-tree scan ok ({mb:.1} MiB, {pages_read} pages, {} workspaces)", entries.len());
    SqliteScanResult { entries, pages_read, db_bytes, ok: true, message }
}
