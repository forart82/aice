use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use aice_governance::{JsonValue, escape_json_str, parse_json};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSig {
    pub len: u64,
    pub modified_ns: u128,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DirSignature {
    pub errors: FileSig,
    pub gains: FileSig,
    pub routing: FileSig,
    pub state: FileSig,
}

impl DirSignature {
    pub fn sample(dir: &Path) -> Self {
        Self {
            errors: file_sig(&dir.join("errors.jsonl")),
            gains: file_sig(&dir.join("gains.jsonl")),
            routing: file_sig(&dir.join("routing.jsonl")),
            state: file_sig(&dir.join("problems_state.json")),
        }
    }
}

fn file_sig(path: &Path) -> FileSig {
    let Ok(meta) = fs::metadata(path) else {
        return FileSig::default();
    };
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    FileSig {
        len: meta.len(),
        modified_ns,
    }
}

#[derive(Debug, Clone)]
pub struct ProblemRecord {
    pub id: String,
    pub kind: String,
    pub status: String,
    pub regressed: bool,
    pub regression_count: u64,
    pub title: String,
    pub category: String,
    pub description: String,
    pub occurrences: u64,
    pub wasted_tokens: u64,
    pub first_seen_ms: u64,
    pub last_seen_ms: u64,
    pub projects: Vec<String>,
    pub files: Vec<String>,
    pub surfaces: Vec<String>,
    pub operations: Vec<String>,
    pub agents: Vec<String>,
    pub sample_message: String,
    pub resolution_note: String,
    pub fixed_in_version: String,
    pub fixed_commit: String,
}

#[derive(Debug, Clone)]
pub struct ProblemStateEntry {
    pub status: String,
    pub solved_at_ms: u64,
    pub resolution_note: String,
    pub fixed_in_version: String,
    pub fixed_commit: String,
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub fn fnv1a_hex(s: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for b in s.bytes() {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

pub fn load_state_file(path: &Path) -> (BTreeMap<String, ProblemStateEntry>, Vec<ProblemRecord>) {
    let mut states = BTreeMap::new();
    let mut manuals = Vec::new();
    let Ok(raw) = fs::read_to_string(path) else {
        return (states, manuals);
    };
    let Ok(val) = parse_json(&raw) else {
        return (states, manuals);
    };
    let Some(obj) = val.as_object() else {
        return (states, manuals);
    };
    if let Some(st_map) = obj.get("states").and_then(JsonValue::as_object) {
        for (id, entry) in st_map {
            let Some(m) = entry.as_object() else { continue };
            states.insert(
                id.clone(),
                ProblemStateEntry {
                    status: str_or(m, "status", "open"),
                    solved_at_ms: m.get("solvedAtMs").and_then(JsonValue::as_u64).unwrap_or(0),
                    resolution_note: str_or(m, "resolutionNote", ""),
                    fixed_in_version: str_or(m, "fixedInVersion", ""),
                    fixed_commit: str_or(m, "fixedCommit", ""),
                },
            );
        }
    }
    if let Some(arr) = obj.get("manualProblems").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(m) = item.as_object() else { continue };
            let Some(id) = m.get("id").and_then(JsonValue::as_str) else {
                continue;
            };
            let created = m.get("createdAtMs").and_then(JsonValue::as_u64).unwrap_or(0);
            manuals.push(ProblemRecord {
                id: id.to_string(),
                kind: "manual".to_string(),
                status: "open".to_string(),
                regressed: false,
                regression_count: 0,
                title: str_or(m, "title", ""),
                category: str_or(m, "category", "manual"),
                description: str_or(m, "description", ""),
                occurrences: 1,
                wasted_tokens: 0,
                first_seen_ms: created,
                last_seen_ms: created,
                projects: str_vec(m, "projectRoot"),
                files: str_vec(m, "filePath"),
                surfaces: str_vec(m, "surface"),
                operations: str_vec(m, "operation"),
                agents: vec!["user".to_string()],
                sample_message: String::new(),
                resolution_note: String::new(),
                fixed_in_version: String::new(),
                fixed_commit: String::new(),
            });
        }
    }
    (states, manuals)
}

pub fn write_state_file(
    path: &Path,
    states: &BTreeMap<String, ProblemStateEntry>,
    manuals: &[ProblemRecord],
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir failed: {e}"))?;
    }
    let mut out = String::from("{\"states\":{");
    for (i, (id, st)) in states.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        escape_json_str(id, &mut out);
        out.push_str(":{\"status\":");
        escape_json_str(&st.status, &mut out);
        out.push_str(&format!(",\"solvedAtMs\":{},\"resolutionNote\":", st.solved_at_ms));
        escape_json_str(&st.resolution_note, &mut out);
        out.push_str(",\"fixedInVersion\":");
        escape_json_str(&st.fixed_in_version, &mut out);
        out.push_str(",\"fixedCommit\":");
        escape_json_str(&st.fixed_commit, &mut out);
        out.push('}');
    }
    out.push_str("},\"manualProblems\":[");
    for (i, m) in manuals.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str("{\"id\":");
        escape_json_str(&m.id, &mut out);
        out.push_str(",\"title\":");
        escape_json_str(&m.title, &mut out);
        out.push_str(",\"category\":");
        escape_json_str(&m.category, &mut out);
        out.push_str(",\"description\":");
        escape_json_str(&m.description, &mut out);
        out.push_str(&format!(",\"createdAtMs\":{},\"projectRoot\":", m.first_seen_ms));
        escape_json_str(first_or_empty(&m.projects), &mut out);
        out.push_str(",\"filePath\":");
        escape_json_str(first_or_empty(&m.files), &mut out);
        out.push_str(",\"surface\":");
        escape_json_str(first_or_empty(&m.surfaces), &mut out);
        out.push_str(",\"operation\":");
        escape_json_str(first_or_empty(&m.operations), &mut out);
        out.push('}');
    }
    out.push_str("]}");
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, out).map_err(|e| format!("write tmp failed: {e}"))?;
    fs::rename(&tmp, path).map_err(|e| format!("rename state failed: {e}"))
}

fn str_or(m: &BTreeMap<String, JsonValue>, key: &str, default: &str) -> String {
    m.get(key)
        .and_then(JsonValue::as_str)
        .unwrap_or(default)
        .to_string()
}

fn str_vec(m: &BTreeMap<String, JsonValue>, key: &str) -> Vec<String> {
    m.get(key)
        .and_then(JsonValue::as_str)
        .filter(|s| !s.is_empty())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default()
}

fn first_or_empty(vals: &[String]) -> &str {
    vals.first().map(String::as_str).unwrap_or("")
}
