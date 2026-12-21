use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, parse_json};

use crate::env::std_env;
use crate::sqlite_btree::scan_conversation_summaries_btree;
use crate::system_health::ConversationDbStatus;

const FALLBACK_RAW_SCAN_MAX_BYTES: u64 = 16 * 1024 * 1024;
const WAL_MAGIC_LE: [u8; 4] = [0x37, 0x7f, 0x06, 0x82];
const WAL_MAGIC_BE: [u8; 4] = [0x37, 0x7f, 0x06, 0x83];

pub(crate) fn agy_db_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(agy_dir) = std_env("ANTIGRAVITY_APP_DATA_DIR") {
        roots.push(PathBuf::from(agy_dir));
    }
    if let Some(home) = std_env("HOME") {
        let h = PathBuf::from(home);
        for sub in [".gemini/antigravity-cli", ".gemini/antigravity"] {
            let cand = h.join(sub);
            if !roots.contains(&cand) {
                roots.push(cand);
            }
        }
    }
    roots
}

pub(crate) fn extract_agy_uuid_from_path(path: &Path) -> Option<String> {
    let comps: Vec<String> = path
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    for (idx, comp) in comps.iter().enumerate() {
        if comp == ".system_generated" && idx > 0 {
            let cand = &comps[idx - 1];
            if is_uuid_like(cand) {
                return Some(cand.clone());
            }
        }
    }
    None
}

fn is_uuid_like(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 36
        && b[8] == b'-'
        && b[13] == b'-'
        && b[18] == b'-'
        && b[23] == b'-'
        && b.iter()
            .enumerate()
            .all(|(i, c)| matches!(i, 8 | 13 | 18 | 23) || c.is_ascii_hexdigit())
}

pub(crate) fn claude_encoded_dir_matches(path: &Path, norm_root: &str) -> bool {
    if norm_root.len() <= 1 {
        return false;
    }
    let encoded_root: String = norm_root
        .chars()
        .map(|c| if matches!(c, '/' | '\\' | '_' | '.' | ':' | ' ') { '-' } else { c })
        .collect();
    path.ancestors().skip(1).any(|anc| {
        anc.file_name()
            .and_then(|s| s.to_str())
            .is_some_and(|name| name.starts_with('-') && name.eq_ignore_ascii_case(&encoded_root))
    })
}

pub(crate) fn load_agy_db_workspaces(db_roots: &[PathBuf]) -> BTreeMap<String, Vec<String>> {
    load_agy_db_workspaces_with_status(db_roots).0
}

pub fn load_agy_db_workspaces_with_status(
    db_roots: &[PathBuf],
) -> (BTreeMap<String, Vec<String>>, ConversationDbStatus) {
    let mut map: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut found_any, mut any_ok, mut any_err) = (false, false, false);
    let (mut total_bytes, mut total_pages) = (0u64, 0usize);
    let mut messages = Vec::new();
    for root in db_roots {
        let db = root.join("conversation_summaries.db");
        if !db.is_file() {
            continue;
        }
        found_any = true;
        let wal = PathBuf::from(format!("{}-wal", db.display()));
        let res = scan_conversation_summaries_btree(&db, decode_percent_uri);
        total_bytes = total_bytes.saturating_add(res.db_bytes);
        total_pages = total_pages.saturating_add(res.pages_read);
        if res.ok {
            any_ok = true;
            map.extend(res.entries);
            messages.push(res.message);
            // If a synthetic test WAL (without SQLite WAL magic) exists, overlay it cleanly.
            if wal.is_file() && !is_real_sqlite_wal(&wal) {
                scan_raw_bytes_fallback(&wal, &mut map);
            }
        } else {
            let before = map.len();
            scan_raw_bytes_fallback(&db, &mut map);
            if wal.is_file() {
                scan_raw_bytes_fallback(&wal, &mut map);
            }
            if map.len() > before {
                messages.push(format!("raw fallback ({} entries)", map.len() - before));
            } else {
                any_err = true;
                messages.push(res.message);
            }
        }
    }
    let status = if !found_any {
        ConversationDbStatus {
            status: "missing".into(),
            db_bytes: 0,
            entries_loaded: 0,
            pages_read: 0,
            message: "conversation_summaries.db not found".into(),
        }
    } else if any_ok && !any_err {
        ConversationDbStatus {
            status: "ok".into(),
            db_bytes: total_bytes,
            entries_loaded: map.len(),
            pages_read: total_pages,
            message: messages.join("; "),
        }
    } else if !map.is_empty() {
        ConversationDbStatus {
            status: "fallback".into(),
            db_bytes: total_bytes,
            entries_loaded: map.len(),
            pages_read: total_pages,
            message: messages.join("; "),
        }
    } else {
        ConversationDbStatus {
            status: "error".into(),
            db_bytes: total_bytes,
            entries_loaded: 0,
            pages_read: total_pages,
            message: messages.join("; "),
        }
    };
    (map, status)
}

fn is_real_sqlite_wal(path: &Path) -> bool {
    let Ok(mut f) = File::open(path) else { return false };
    let mut magic = [0u8; 4];
    f.read_exact(&mut magic).is_ok() && (magic == WAL_MAGIC_LE || magic == WAL_MAGIC_BE)
}

fn scan_raw_bytes_fallback(path: &Path, out: &mut BTreeMap<String, Vec<String>>) {
    let Ok(mut file) = File::open(path) else { return };
    let Ok(meta) = file.metadata() else { return };
    if meta.len() > FALLBACK_RAW_SCAN_MAX_BYTES {
        return;
    }
    let mut buf = Vec::with_capacity(256 * 1024);
    let mut tail = Vec::new();
    let mut chunk = vec![0u8; 256 * 1024];
    loop {
        buf.clear();
        buf.extend_from_slice(&tail);
        let Ok(n) = file.read(&mut chunk) else { break };
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&chunk[..n]);
        extract_uuid_workspace_pairs(&buf, out);
        let keep = buf.len().min(4608);
        tail.clear();
        tail.extend_from_slice(&buf[buf.len() - keep..]);
    }
}

fn decode_percent_uri(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn extract_uuid_workspace_pairs(bytes: &[u8], out: &mut BTreeMap<String, Vec<String>>) {
    let marker = b"[\"file://";
    let mut pos = 0usize;
    while let Some(rel_idx) = bytes[pos..].windows(marker.len()).position(|w| w == marker) {
        let m_idx = pos + rel_idx;
        let end = bytes[m_idx..].iter().position(|&b| b == b']').map(|d| m_idx + d + 1);
        if let Some(arr_end) = end
            && arr_end - m_idx <= 1024
            && let Ok(arr_str) = std::str::from_utf8(&bytes[m_idx..arr_end])
            && let Ok(JsonValue::Array(items)) = parse_json(arr_str)
        {
            let search_start = m_idx.saturating_sub(4096);
            if let Some(uuid) = find_last_uuid(&bytes[search_start..m_idx]) {
                let paths: Vec<String> = items
                    .iter()
                    .filter_map(JsonValue::as_str)
                    .map(|u| decode_percent_uri(u.strip_prefix("file://").unwrap_or(u)))
                    .filter(|s| !s.is_empty())
                    .collect();
                if !paths.is_empty() {
                    out.insert(uuid, paths);
                }
            }
        }
        pos = m_idx + marker.len();
    }
}

fn find_last_uuid(slice: &[u8]) -> Option<String> {
    if slice.len() < 36 {
        return None;
    }
    let mut i = slice.len() - 36;
    loop {
        if let Ok(s) = std::str::from_utf8(&slice[i..i + 36])
            && is_uuid_like(s)
        {
            return Some(s.to_string());
        }
        if i == 0 {
            break;
        }
        i -= 1;
    }
    None
}
