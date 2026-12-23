use std::collections::{BTreeMap, BTreeSet};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use aice_governance::{JsonValue, parse_json};

use crate::analyze_transcript_db::{
    agy_db_roots, claude_encoded_dir_matches, extract_agy_uuid_from_path, load_agy_db_workspaces,
};
use crate::analyze_transcript_extract::{apply_record_events, extract_record_events};
pub use crate::analyze_transcript_scan::{
    discover_transcript_files, discover_transcript_files_for_project,
    discover_transcript_files_in_dirs,
};
use crate::analyze_transcript_scan::read_bounded_line;
use crate::patterns_transcript_hydrate::{LazyFullLineHydrator, should_hydrate_compact_obj};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptErrorSample {
    pub conversation_id: String,
    pub step: usize,
    pub snippet: String,
    pub cause: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnalyzedSessionSummary {
    pub conversation_id: String,
    pub source: &'static str,
    pub workspace: String,
    pub total_steps: usize,
    pub llm_turns: usize,
    pub tool_calls_total: usize,
    pub aice_subcommands: BTreeMap<String, usize>,
    pub hook_routed_calls: usize,
    pub native_file_bypasses: BTreeMap<String, usize>,
    pub errors: Vec<TranscriptErrorSample>,
    pub read_turns: usize,
    pub max_consecutive_read_streak: usize,
    pub extra_read_turns: usize,
}

pub(crate) fn normalize_path_str(raw: &str) -> String {
    let mut replaced = raw.trim().replace('\\', "/");
    let b = replaced.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/') {
        let drive = (b[0] as char).to_ascii_lowercase();
        replaced = format!("/mnt/{drive}{}", &replaced[2..]);
    }
    let trimmed = replaced.trim_end_matches('/');
    if trimmed.is_empty() && replaced.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    }
}

pub(crate) fn workspace_matches_root(ws: &str, norm_root: &str, project_root: &Path) -> bool {
    let norm_ws = normalize_path_str(ws);
    if norm_ws.is_empty() || norm_root.is_empty() {
        return false;
    }
    if norm_ws.eq_ignore_ascii_case(norm_root) {
        return true;
    }
    if norm_root == "/" {
        return norm_ws.starts_with('/');
    }
    if norm_ws.len() > norm_root.len()
        && norm_ws.as_bytes()[..norm_root.len()].eq_ignore_ascii_case(norm_root.as_bytes())
        && norm_ws.as_bytes().get(norm_root.len()) == Some(&b'/')
    {
        return true;
    }
    Path::new(ws).starts_with(project_root)
}

pub fn parse_transcript_sessions(
    files: &[PathBuf],
    project_root: &Path,
) -> Vec<AnalyzedSessionSummary> {
    let root_str = project_root.display().to_string();
    let norm_root = normalize_path_str(&root_str);
    let has_agy_files = files.iter().any(|p| extract_agy_uuid_from_path(p).is_some());
    let db_workspaces = if has_agy_files {
        let mut db_roots = agy_db_roots();
        for f in files {
            for anc in f.ancestors() {
                if anc.join("conversation_summaries.db").is_file() {
                    let p = anc.to_path_buf();
                    if !db_roots.contains(&p) {
                        db_roots.push(p);
                    }
                }
            }
        }
        load_agy_db_workspaces(&db_roots)
    } else {
        BTreeMap::new()
    };

    let mut sessions = Vec::new();
    let mut line_buf = Vec::with_capacity(8192);
    for path in files {
        let Ok(file) = std::fs::File::open(path) else {
            continue;
        };
        let mut reader = BufReader::with_capacity(64 * 1024, file);
        let agy_uuid = extract_agy_uuid_from_path(path);
        let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("session");
        let conv_id = agy_uuid.clone().unwrap_or_else(|| stem.to_string());
        let mut s = AnalyzedSessionSummary {
            conversation_id: conv_id,
            source: "transcript",
            workspace: String::new(),
            total_steps: 0,
            llm_turns: 0,
            tool_calls_total: 0,
            aice_subcommands: BTreeMap::new(),
            hook_routed_calls: 0,
            native_file_bypasses: BTreeMap::new(),
            errors: Vec::new(),
            read_turns: 0,
            max_consecutive_read_streak: 0,
            extra_read_turns: 0,
        };
        let mut matched_explicit = claude_encoded_dir_matches(path, &norm_root);
        let mut saw_any_explicit = matched_explicit;
        if matched_explicit {
            s.workspace = root_str.clone();
        }
        if !matched_explicit
            && let Some(db_ws) = agy_uuid.as_ref().and_then(|id| db_workspaces.get(id))
            && !db_ws.is_empty()
        {
            saw_any_explicit = true;
            for ws in db_ws {
                if workspace_matches_root(ws, &norm_root, project_root) {
                    matched_explicit = true;
                    s.workspace = ws.clone();
                    break;
                }
            }
        }
        let mut matched_candidate = false;
        let (mut cur_read_streak, mut seen_msg_ids, mut last_read_msg_id) =
            (0usize, BTreeSet::new(), None::<String>);
        let mut hydrator = LazyFullLineHydrator::new(path);
        let mut line_idx = 0usize;

        while let Ok(true) = read_bounded_line(&mut reader, &mut line_buf) {
            let cur_idx = line_idx;
            line_idx += 1;
            if line_buf.is_empty() {
                continue;
            }
            let Ok(line) = std::str::from_utf8(&line_buf) else {
                continue;
            };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let Ok(val) = parse_json(trimmed) else {
                continue;
            };
            let Some(obj) = val.as_object() else {
                continue;
            };
            let hydrated = if trimmed.contains("\"truncated_fields\"")
                && hydrator.has_sibling()
                && should_hydrate_compact_obj(obj)
            {
                hydrator.hydrate_line(cur_idx, obj.get("step_index").and_then(JsonValue::as_u64))
            } else {
                None
            };
            s.total_steps += 1;
            let ev = extract_record_events(hydrated.as_ref().unwrap_or(obj));
            if agy_uuid.is_none()
                && let Some(ref sid) = ev.session_id
                && s.conversation_id == stem
            {
                s.conversation_id = sid.clone();
            }
            for ws in &ev.explicit_workspaces {
                saw_any_explicit = true;
                if workspace_matches_root(ws, &norm_root, project_root) {
                    matched_explicit = true;
                    if normalize_path_str(ws).eq_ignore_ascii_case(&norm_root)
                        || s.workspace.is_empty()
                    {
                        s.workspace = ws.clone();
                    }
                } else if s.workspace.is_empty() {
                    s.workspace = ws.clone();
                }
            }
            for ws in &ev.workspace_candidates {
                if workspace_matches_root(ws, &norm_root, project_root) {
                    matched_candidate = true;
                }
            }
            let cid = s.conversation_id.clone();
            apply_record_events(
                ev,
                &cid,
                &mut s,
                &mut cur_read_streak,
                &mut seen_msg_ids,
                &mut last_read_msg_id,
            );
        }
        if matched_explicit || (!saw_any_explicit && matched_candidate) {
            if s.workspace.is_empty() {
                s.workspace = root_str.clone();
            }
            sessions.push(s);
        }
    }
    sessions
}
