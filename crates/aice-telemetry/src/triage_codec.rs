use std::collections::BTreeMap;
use std::path::Path;

use aice_governance::{JsonValue, escape_json_str, parse_json};

use crate::error_norm::problem_id_from_fingerprint;
use crate::problems_types::ProblemStatus;
use crate::triage_store::{ManualProblemRecord, ProblemsStateFile, STATE_FILE_VERSION, StoredProblemState};

pub(crate) fn parse_problems_state_json(raw: &str) -> Result<ProblemsStateFile, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(ProblemsStateFile::default());
    }
    let val = parse_json(trimmed).map_err(|e| format!("corrupt problems_state.json: {e}"))?;
    let obj = val
        .as_object()
        .ok_or_else(|| "corrupt problems_state.json: expected object".to_string())?;
    let mut file = ProblemsStateFile::default();
    if let Some(states_obj) = obj.get("states").and_then(JsonValue::as_object) {
        for (fp, v) in states_obj {
            let Some(m) = v.as_object() else { continue };
            let status = m
                .get("status")
                .and_then(JsonValue::as_str)
                .and_then(|s| s.parse().ok())
                .unwrap_or(ProblemStatus::Open);
            file.states.insert(
                fp.clone(),
                StoredProblemState {
                    status,
                    solved_at_ms: m.get("solvedAtMs").and_then(JsonValue::as_u64),
                    fixed_in_version: opt_str(m, "fixedInVersion"),
                    fixed_commit: opt_str(m, "fixedCommit"),
                    resolution_note: opt_str(m, "resolutionNote"),
                    regression_count: m
                        .get("regressionCount")
                        .and_then(JsonValue::as_u64)
                        .unwrap_or(0) as usize,
                    updated_at_ms: m.get("updatedAtMs").and_then(JsonValue::as_u64).unwrap_or(0),
                },
            );
        }
    }
    if let Some(arr) = obj.get("manual").and_then(JsonValue::as_array) {
        for item in arr {
            let Some(m) = item.as_object() else { continue };
            let Some(fp) = opt_str(m, "fingerprint") else { continue };
            let Some(title) = opt_str(m, "title") else { continue };
            let project_root = opt_str(m, "projectRoot").unwrap_or_default();
            let project_name = opt_str(m, "projectName").unwrap_or_else(|| project_name_of(&project_root));
            let id = opt_str(m, "id").unwrap_or_else(|| problem_id_from_fingerprint(&fp));
            file.manual.push(ManualProblemRecord {
                id,
                fingerprint: fp,
                title,
                project_root,
                project_name,
                category: opt_str(m, "category").unwrap_or_else(|| "Manual report".to_string()),
                description: opt_str(m, "description").unwrap_or_default(),
                file_path: opt_str(m, "filePath").unwrap_or_else(|| "<manual>".to_string()),
                operation: opt_str(m, "operation").unwrap_or_else(|| "manual".to_string()),
                surface: opt_str(m, "surface").unwrap_or_else(|| "manual".to_string()),
                created_at_ms: m.get("createdAtMs").and_then(JsonValue::as_u64).unwrap_or(0),
                aice_version: opt_str(m, "aiceVersion")
                    .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string()),
            });
        }
    }
    Ok(file)
}

pub(crate) fn serialize_problems_state(file: &ProblemsStateFile) -> String {
    let mut out = format!("{{\n  \"version\": {STATE_FILE_VERSION},\n  \"states\": {{");
    for (idx, (fp, st)) in file.states.iter().enumerate() {
        if idx > 0 { out.push(','); }
        out.push_str("\n    ");
        escape_json_str(fp, &mut out);
        out.push_str(": {\"status\":");
        escape_json_str(st.status.as_str(), &mut out);
        if let Some(ts) = st.solved_at_ms {
            out.push_str(&format!(",\"solvedAtMs\":{ts}"));
        }
        push_opt_json(&mut out, "fixedInVersion", st.fixed_in_version.as_deref());
        push_opt_json(&mut out, "fixedCommit", st.fixed_commit.as_deref());
        push_opt_json(&mut out, "resolutionNote", st.resolution_note.as_deref());
        out.push_str(&format!(
            ",\"regressionCount\":{},\"updatedAtMs\":{}}}",
            st.regression_count, st.updated_at_ms
        ));
    }
    if !file.states.is_empty() { out.push_str("\n  "); }
    out.push_str("},\n  \"manual\": [");
    for (idx, m) in file.manual.iter().enumerate() {
        if idx > 0 { out.push(','); }
        out.push_str("\n    {\"id\":");
        escape_json_str(&m.id, &mut out);
        out.push_str(",\"fingerprint\":");
        escape_json_str(&m.fingerprint, &mut out);
        out.push_str(",\"title\":");
        escape_json_str(&m.title, &mut out);
        out.push_str(",\"projectRoot\":");
        escape_json_str(&m.project_root, &mut out);
        out.push_str(",\"projectName\":");
        escape_json_str(&m.project_name, &mut out);
        out.push_str(",\"category\":");
        escape_json_str(&m.category, &mut out);
        out.push_str(",\"description\":");
        escape_json_str(&m.description, &mut out);
        out.push_str(",\"filePath\":");
        escape_json_str(&m.file_path, &mut out);
        out.push_str(",\"operation\":");
        escape_json_str(&m.operation, &mut out);
        out.push_str(",\"surface\":");
        escape_json_str(&m.surface, &mut out);
        out.push_str(&format!(",\"createdAtMs\":{},\"aiceVersion\":", m.created_at_ms));
        escape_json_str(&m.aice_version, &mut out);
        out.push('}');
    }
    if !file.manual.is_empty() { out.push_str("\n  "); }
    out.push_str("]\n}\n");
    out
}

pub(crate) fn opt_str(m: &BTreeMap<String, JsonValue>, key: &str) -> Option<String> {
    m.get(key)
        .and_then(JsonValue::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn push_opt_json(out: &mut String, key: &str, val: Option<&str>) {
    if let Some(v) = val {
        out.push_str(&format!(",\"{key}\":"));
        escape_json_str(v, out);
    }
}

pub(crate) fn project_name_of(root: &str) -> String {
    if root.is_empty() {
        return "global".to_string();
    }
    Path::new(root)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("root")
        .to_string()
}
